//! Real orphan processes for tests.
//!
//! Each process is started under a disclaimed intermediate shell (so the
//! shell, then its background child, has no app responsible for it) and the
//! shell exits, leaving the child adopted by launchd. [`Orphan`] kills the
//! child, closes its terminal and removes its file when dropped, even when
//! the test panics.

#![cfg(test)]

use std::ffi::{CString, c_char, c_void};
use std::os::fd::{IntoRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use libc::{c_int, pid_t};

use crate::sys::{self, Identity};

/// Serializes spawning with the short window where pipes do not yet have
/// close-on-exec set, so a parallel test's spawn cannot inherit another
/// test's pipe ends.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

pub fn spawn_lock() -> MutexGuard<'static, ()> {
    SPAWN_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

unsafe extern "C" {
    /// Private libSystem call: make the next spawn its own responsible
    /// process instead of inheriting our app's responsibility.
    fn responsibility_spawnattrs_setdisclaim(
        attrs: *mut libc::posix_spawnattr_t,
        disclaim: c_int,
    ) -> c_int;
}

/// The process [`spawn_orphan`] starts in the background. Ignored so a
/// normal test run never reaches it; it only exists to be spawned as a
/// non-system executable (the kernel hides the environment of system
/// binaries from `KERN_PROCARGS2`).
#[test]
#[ignore = "helper process for orphan tests"]
fn sleeper() {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Like [`sleeper`], but ignores SIGTERM so force-kill can be tested.
#[test]
#[ignore = "helper process for orphan tests"]
fn stubborn_sleeper() {
    // SAFETY: installing SIG_IGN needs no handler state.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// What the orphan's standard descriptors are connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdio {
    /// stdin, stdout and stderr are pipes whose peer ends we close.
    ClosedPipes,
    /// Like [`Stdio::ClosedPipes`], but stdout goes to a temporary file.
    FileStdout,
    /// Like [`Stdio::ClosedPipes`], but stdout and stderr are a terminal.
    Terminal,
}

pub struct Orphan {
    pub pid: pid_t,
    pub identity: Identity,
    file: Option<PathBuf>,
    pty_master: Option<RawFd>,
}

impl Drop for Orphan {
    fn drop(&mut self) {
        // The child may have called exec after we read its identity; the
        // unique id still identifies the same process, while version changes
        // on exec.
        let same_process = |identity: Option<Identity>| {
            identity.is_some_and(|id| id.unique_id == self.identity.unique_id)
        };
        if same_process(sys::identity(self.pid)) {
            // SAFETY: plain signal to the test process we started.
            unsafe {
                libc::kill(self.pid, libc::SIGKILL);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline && same_process(sys::identity(self.pid)) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if let Some(master) = self.pty_master.take() {
            // SAFETY: we own this descriptor.
            unsafe { libc::close(master) };
        }
        if let Some(file) = self.file.take() {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn dup_high(fd: RawFd) -> RawFd {
    // SAFETY: F_DUPFD_CLOEXEC duplicates `fd` into a new descriptor >= 10.
    let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    assert!(high >= 10, "dup {fd} failed");
    // SAFETY: the original is still ours.
    unsafe { libc::close(fd) };
    high
}

fn temp_file() -> (RawFd, PathBuf) {
    let unique = format!(
        "monirust-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_nanos())
    );
    let path = std::env::temp_dir().join(unique);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("temporary file");
    (file.into_raw_fd(), path)
}

/// Starts a real orphaned process with `bundle_id` in its environment (or
/// with no `__CFBundleIdentifier` at all when `None`).
pub fn spawn_orphan(bundle_id: Option<&str>, stdio: Stdio) -> Orphan {
    spawn_orphan_with(bundle_id, stdio, "test_support::sleeper")
}

/// Like [`spawn_orphan`], running the ignored test `helper` in the child.
pub fn spawn_orphan_with(bundle_id: Option<&str>, stdio: Stdio, helper: &str) -> Orphan {
    let _spawn_guard = spawn_lock();
    // Input pipe: child reads fd 0, parent closes the write end.
    let mut stdin = [0 as RawFd; 2];
    // SAFETY: `stdin` is valid writable storage for two fds.
    assert_eq!(unsafe { libc::pipe(stdin.as_mut_ptr()) }, 0);
    // Child-side descriptors.
    let child_stdin = dup_high(stdin[0]);
    // Close the parent's read end of the child's stdin after the spawn.
    let parent_stdin_write = dup_high(stdin[1]);

    let mut file = None;
    let mut pty_master = None;
    let (child_stdout, child_stderr, parent_stdout, parent_stderr) = match stdio {
        Stdio::ClosedPipes => {
            let mut out = [0 as RawFd; 2];
            // SAFETY: valid array of two fds.
            assert_eq!(unsafe { libc::pipe(out.as_mut_ptr()) }, 0);
            let child_out = dup_high(out[1]);
            let parent_out = dup_high(out[0]);
            let mut err = [0 as RawFd; 2];
            assert_eq!(unsafe { libc::pipe(err.as_mut_ptr()) }, 0);
            let child_err = dup_high(err[1]);
            let parent_err = dup_high(err[0]);
            (child_out, child_err, Some(parent_out), Some(parent_err))
        }
        Stdio::FileStdout => {
            let (fd, path) = temp_file();
            file = Some(path);
            let child_out = dup_high(fd);
            let mut err = [0 as RawFd; 2];
            assert_eq!(unsafe { libc::pipe(err.as_mut_ptr()) }, 0);
            let child_err = dup_high(err[1]);
            let parent_err = dup_high(err[0]);
            (child_out, child_err, None, Some(parent_err))
        }
        Stdio::Terminal => {
            let mut master = 0;
            let mut slave = 0;
            // SAFETY: valid out-pointers for openpty.
            let status = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert_eq!(status, 0, "openpty failed");
            pty_master = Some(master);
            let child_out = dup_high(slave);
            // SAFETY: duplicate the same slave end again before it closes
            // on exec.
            let child_err = unsafe { libc::fcntl(child_out, libc::F_DUPFD_CLOEXEC, 10) };
            assert!(child_err >= 10, "dup pty slave failed");
            (child_out, child_err, None, None)
        }
    };

    // A pipe for the shell to tell us the background child's pid.
    let mut pid_pipe = [0 as RawFd; 2];
    // SAFETY: valid array of two fds.
    assert_eq!(unsafe { libc::pipe(pid_pipe.as_mut_ptr()) }, 0);
    let child_pid_pipe = dup_high(pid_pipe[1]);
    // SAFETY: read end is used by the parent only; keep it out of the child.
    let _ = unsafe { libc::fcntl(pid_pipe[0], libc::F_SETFD, libc::FD_CLOEXEC) };

    let mut attrs: libc::posix_spawnattr_t = ptr::null_mut();
    let mut actions: libc::posix_spawn_file_actions_t = ptr::null_mut();
    // SAFETY: initialized exactly once and destroyed below.
    unsafe {
        assert_eq!(libc::posix_spawnattr_init(&mut attrs), 0);
        assert_eq!(libc::posix_spawn_file_actions_init(&mut actions), 0);
        assert_eq!(responsibility_spawnattrs_setdisclaim(&mut attrs, 1), 0);
        assert_eq!(
            libc::posix_spawn_file_actions_adddup2(&mut actions, child_stdin, 0),
            0
        );
        assert_eq!(
            libc::posix_spawn_file_actions_adddup2(&mut actions, child_stdout, 1),
            0
        );
        assert_eq!(
            libc::posix_spawn_file_actions_adddup2(&mut actions, child_stderr, 2),
            0
        );
        assert_eq!(
            libc::posix_spawn_file_actions_adddup2(&mut actions, child_pid_pipe, 3),
            0
        );
    }

    let exe = std::env::current_exe().expect("current test executable");
    let exe_text = exe.to_string_lossy().into_owned();
    let program = CString::new("/bin/sh").unwrap();
    let script = CString::new(format!(
        "\"$1\" --exact {helper} --ignored --nocapture <&0 >&1 2>&2 & echo $! >&3"
    ))
    .unwrap();
    let argv_storage = [
        CString::new("sh").unwrap(),
        CString::new("-c").unwrap(),
        script,
        CString::new("sh").unwrap(),
        CString::new(exe_text.clone()).unwrap(),
    ];
    let mut argv: Vec<*mut c_char> = argv_storage
        .iter()
        .map(|arg| arg.as_ptr().cast_mut())
        .collect();
    argv.push(ptr::null_mut());

    let mut env_storage: Vec<CString> = std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.as_bytes();
            if name == b"__CFBundleIdentifier" {
                return None;
            }
            let mut entry = name.to_vec();
            entry.push(b'=');
            entry.extend_from_slice(value.as_bytes());
            CString::new(entry).ok()
        })
        .collect();
    if let Some(bundle_id) = bundle_id {
        env_storage.push(CString::new(format!("__CFBundleIdentifier={bundle_id}")).unwrap());
    }
    let mut envp: Vec<*mut c_char> = env_storage
        .iter()
        .map(|entry| entry.as_ptr().cast_mut())
        .collect();
    envp.push(ptr::null_mut());

    let mut parent_stdout = parent_stdout;
    let mut parent_stderr = parent_stderr;
    let mut shell: pid_t = 0;
    // SAFETY: all pointers are valid for the duration of the call.
    let status = unsafe {
        libc::posix_spawn(
            &mut shell,
            program.as_ptr(),
            &actions,
            &attrs,
            argv.as_mut_ptr(),
            envp.as_mut_ptr(),
        )
    };
    // SAFETY: both structures were initialized above.
    unsafe {
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attrs);
        libc::close(child_stdin);
        libc::close(child_stdout);
        libc::close(child_stderr);
        libc::close(child_pid_pipe);
        // Close the parent's write end of stdin (the child keeps reading).
        libc::close(parent_stdin_write);
    }
    if status != 0 {
        // SAFETY: close the remaining parent descriptors and report.
        unsafe {
            if let Some(fd) = parent_stdout {
                libc::close(fd);
            }
            if let Some(fd) = parent_stderr {
                libc::close(fd);
            }
        }
        panic!("posix_spawn failed: {status}");
    }

    // Read the child's pid, then reap the intermediate shell.
    let mut raw = [0u8; 32];
    let mut used = 0;
    loop {
        // SAFETY: reading into spare bytes of `raw`.
        let read = unsafe {
            libc::read(
                pid_pipe[0],
                raw[used..].as_mut_ptr().cast::<c_void>(),
                raw.len() - used,
            )
        };
        if read <= 0 {
            break;
        }
        used += read as usize;
        if raw[..used].contains(&b'\n') || used == raw.len() {
            break;
        }
    }
    // SAFETY: closing descriptors we still own.
    unsafe {
        libc::close(pid_pipe[0]);
    }
    // SAFETY: `shell` is our child.
    let mut wait_status = 0;
    loop {
        let waited = unsafe { libc::waitpid(shell, &mut wait_status, 0) };
        if waited != -1 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw[..used]);
    let pid: pid_t = text.trim().parse().expect("child pid from shell");

    // Wait until the child has been adopted by launchd and is no longer
    // dependent on the shell we just reaped.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(info) = sys::short_info(pid)
            && info.ppid == 1
            && sys::path(pid).as_deref() == Some(exe_text.as_str())
            && !sys::responsible_alive(pid)
        {
            break;
        }
        if Instant::now() >= deadline {
            // SAFETY: clean up the orphan we failed to prepare.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                if let Some(fd) = parent_stdout.take() {
                    libc::close(fd);
                }
                if let Some(fd) = parent_stderr.take() {
                    libc::close(fd);
                }
            }
            panic!("orphan never reached launchd");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Once the helper is running, closing the parent's read ends leaves the
    // child's stdout/stderr pipes with their other end closed, without
    // killing the helper while its test harness prints its startup lines.
    // SAFETY: these descriptors are ours.
    unsafe {
        if let Some(fd) = parent_stdout.take() {
            libc::close(fd);
        }
        if let Some(fd) = parent_stderr.take() {
            libc::close(fd);
        }
    }
    let identity = sys::identity(pid).expect("orphan identity");
    Orphan {
        pid,
        identity,
        file,
        pty_master,
    }
}
