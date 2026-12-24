//! Real orphan processes for tests.
//!
//! Each process is started under a disclaimed intermediate shell (so the
//! shell, then its background child, has no app responsible for it) and the
//! shell exits, leaving the child adopted by launchd. [`Orphan`] kills the
//! child, closes its terminal and removes its folder when dropped, even when
//! the test panics.

#![cfg(test)]

use std::ffi::{CString, c_char, c_void};
use std::os::fd::{IntoRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::process::{Child, Command};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use libc::{c_int, pid_t};

use crate::sys::{self, Identity};
use crate::test_folder::TestFolder;

/// Tells the process of an [`Orphan`] which folder is its own.
const FOLDER: &str = "MONIRUST_TEST_FOLDER";

/// Serializes spawning with the short window where pipes do not yet have
/// close-on-exec set, so a parallel test's spawn cannot inherit another
/// test's pipe ends: the inherited end keeps open a pipe that the other
/// test expects to close. Most tests take it through [`spawn`].
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

pub fn spawn_lock() -> MutexGuard<'static, ()> {
    SPAWN_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts `command` without inheriting the pipes of a parallel test.
#[expect(clippy::disallowed_methods, reason = "takes the lock")]
pub fn spawn(command: &mut Command) -> Child {
    let _guard = spawn_lock();
    command.spawn().expect("spawn child")
}

/// A process held between its `fork` and its `exec`: it still runs the program
/// of the test. Dropping it lets it go on.
pub struct Held {
    pub pid: pid_t,
    gate: std::io::PipeWriter,
    child: std::thread::JoinHandle<Child>,
}

impl Held {
    /// Lets it run its program and returns once macOS gives that program's
    /// path and arguments, which can be a moment after its `exec` closes the
    /// pipe that `Command` waits for.
    pub fn release(self) -> Child {
        let arguments = |pid| sys::process_strings(pid).map(|strings| strings.args);
        let own = std::process::id() as pid_t;
        let (own_path, own_arguments) = (sys::path(own), arguments(own));
        drop(self.gate);
        let child = self.child.join().expect("start the held program");
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline
            && (sys::path(self.pid) == own_path
                || arguments(self.pid).is_none_or(|now| Some(now) == own_arguments))
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        child
    }
}

/// Starts `command` and holds it before its `exec`. No other test can start a
/// process meanwhile.
pub fn spawn_held(mut command: Command) -> Held {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let ((mut wait, gate), (mut told, mut tell)) = {
        let _guard = spawn_lock();
        (
            std::io::pipe().expect("pipe"),
            std::io::pipe().expect("pipe"),
        )
    };
    let gate_fd = gate.as_raw_fd();
    // SAFETY: the closure only calls `close`, `write`, `read` and `getpid`,
    // all allowed after a `fork`. `gate_fd` is open: `Held` keeps it until
    // the process has its own copy.
    unsafe {
        command.pre_exec(move || {
            // Its own copy would keep the pipe open.
            libc::close(gate_fd);
            tell.write_all(&libc::getpid().to_ne_bytes())?;
            // Nothing is written: it ends when the gate closes.
            wait.read(&mut [0]).map(|_| ())
        });
    }
    let child = std::thread::spawn(move || spawn(&mut command));
    let mut pid = [0; size_of::<pid_t>()];
    told.read_exact(&mut pid).expect("the process started");
    Held {
        pid: pid_t::from_ne_bytes(pid),
        gate,
        child,
    }
}

unsafe extern "C" {
    /// Private libSystem call: make the next spawn its own responsible
    /// process instead of inheriting our app's responsibility.
    fn responsibility_spawnattrs_setdisclaim(
        attrs: *mut libc::posix_spawnattr_t,
        disclaim: c_int,
    ) -> c_int;
}

#[test]
fn a_folder_goes_with_its_test_also_when_it_fails() {
    let mut paths = Vec::new();
    for fails in [false, true] {
        let (send, path) = std::sync::mpsc::channel();
        let test = std::thread::spawn(move || {
            let folder = TestFolder::new();
            std::fs::create_dir(folder.join("inside")).unwrap();
            std::fs::write(folder.join("inside/file"), "x").unwrap();
            send.send(folder.to_path_buf()).unwrap();
            assert!(!fails, "a failure made on purpose");
        });
        assert_eq!(test.join().is_err(), fails);
        paths.push(path.recv().unwrap());
    }
    assert_ne!(paths[0], paths[1]);
    assert!(!paths.iter().any(|path| path.exists()));
}

#[test]
fn a_new_folder_that_cannot_be_used_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    let parent = TestFolder::new();
    let closed = parent.join("closed");
    std::fs::create_dir(&closed).unwrap();
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(crate::test_folder::claim(&closed).is_err());
    assert!(!closed.exists());
}

#[test]
fn only_folders_of_tests_that_ended_are_leftovers() {
    use crate::test_folder::{is_leftover, make, open, remove_leftovers};
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    // A process being started holds what is open here until its `exec`.
    let _guard = spawn_lock();
    let parent = TestFolder::new();
    let (used, lock) = make(&parent);
    let (left, ended) = make(&parent);
    // macOS closes it in the same way for a process that is killed.
    drop(ended);
    let closed = left.join("closed");
    fs::create_dir(&closed).unwrap();
    fs::write(closed.join("file"), "x").unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    // Like those of the tests, but nothing says that they made them.
    let folder = parent.join("monirust-tmp-1-0");
    let file = parent.join("monirust-tmp-1-1");
    let link = parent.join("monirust-tmp-1-2");
    fs::create_dir(&folder).unwrap();
    fs::write(&file, "x").unwrap();
    // One that has the mark, by another name and by a link to it.
    let (marked, ended) = make(&parent);
    drop(ended);
    let renamed = parent.join("lamps");
    let opened = open(&marked).unwrap();
    assert!(is_leftover(&marked, &opened));
    fs::rename(&marked, &renamed).unwrap();
    fs::create_dir(&marked).unwrap();
    assert!(!is_leftover(&marked, &opened), "another folder by now");
    drop(opened);
    symlink(&renamed, &link).unwrap();
    assert!(open(&link).is_err());

    remove_leftovers(&parent);
    assert!(!left.exists());
    for path in [&used, &folder, &file, &link, &marked, &renamed] {
        assert!(path.exists(), "{}", path.display());
    }
    drop(lock);
    remove_leftovers(&parent);
    assert!(!used.exists());
}

/// An app that starts its own executable again and stays until that one ends.
#[test]
#[ignore = "helper process for the helper test"]
fn starts_itself() {
    let mut second = spawn(
        Command::new(std::env::current_exe().expect("own path")).args([
            "--exact",
            "test_support::waits_for_input_to_close",
            "--ignored",
        ]),
    );
    let _ = second.wait();
}

/// Stays until its input, inherited from the test, closes.
#[test]
#[ignore = "helper process for the helper test"]
fn waits_for_input_to_close() {
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
}

/// Seconds a helper stays when its test does not stop it, if not the usual.
const LIMIT: &str = "MONIRUST_TEST_LIMIT";

/// Makes macOS end this helper after a while, as nobody else does once the
/// test program is killed. It holds too after running another program.
fn end_alone() {
    let limit = std::env::var(LIMIT).ok().and_then(|text| text.parse().ok());
    // SAFETY: it only sets a timer, whose signal nothing here handles.
    unsafe { libc::alarm(limit.unwrap_or(300)) };
}

#[test]
fn helpers_end_when_nobody_stops_them() {
    use std::os::unix::process::ExitStatusExt;
    let helpers = ["", "stubborn_", "changing_", "stdout_to_file_"].map(|kind| {
        let name = format!("test_support::{kind}sleeper");
        let mut command = Command::new(own_executable());
        command.args(["--exact", &name, "--ignored"]);
        command.env(LIMIT, "1").stdin(std::process::Stdio::null());
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        (name, spawn(&mut command))
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let ended = helpers.map(|(name, mut child)| {
        while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        (name, child.wait().unwrap().signal())
    });
    for (name, signal) in ended {
        assert_eq!(signal, Some(libc::SIGALRM), "{name}");
    }
}

/// The process [`spawn_orphan`] starts in the background. Ignored so a
/// normal test run never reaches it; it only exists to be spawned as a
/// non-system executable (the kernel hides the environment of system
/// binaries from `KERN_PROCARGS2`).
#[test]
#[ignore = "helper process for orphan tests"]
fn sleeper() {
    end_alone();
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Like [`sleeper`], but ignores SIGTERM so force-kill can be tested.
#[test]
#[ignore = "helper process for orphan tests"]
fn stubborn_sleeper() {
    end_alone();
    // SAFETY: installing SIG_IGN needs no handler state.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

static CHANGE_PROGRAM: AtomicBool = AtomicBool::new(false);

extern "C" fn request_program_change(_signal: libc::c_int) {
    CHANGE_PROGRAM.store(true, Ordering::Relaxed);
}

/// Like [`sleeper`], but runs another program when sent `SIGTERM`.
#[test]
#[ignore = "helper process for orphan tests"]
fn changing_sleeper() {
    use std::os::unix::process::CommandExt;
    end_alone();
    // SAFETY: the handler only sets an atomic flag.
    unsafe {
        libc::signal(
            libc::SIGTERM,
            request_program_change as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
    while !CHANGE_PROGRAM.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let error = std::process::Command::new("/bin/sleep").arg("300").exec();
    panic!("exec failed: {error}");
}

static SWITCH_STDOUT: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stdout_switch(_signal: libc::c_int) {
    SWITCH_STDOUT.store(true, Ordering::Relaxed);
}

/// Like [`sleeper`], but switches its stdout to a file when sent `SIGUSR1`.
#[test]
#[ignore = "helper process for orphan tests"]
fn stdout_to_file_sleeper() {
    end_alone();
    // SAFETY: the handler only sets an atomic flag.
    unsafe {
        libc::signal(
            libc::SIGUSR1,
            request_stdout_switch as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
    loop {
        if SWITCH_STDOUT.swap(false, Ordering::Relaxed) {
            let folder = std::env::var_os(FOLDER).expect("folder of the orphan");
            let path = std::path::Path::new(&folder).join("switched-stdout");
            if let Ok(path) = CString::new(path.as_os_str().as_bytes()) {
                // SAFETY: valid C path and plain descriptor calls.
                unsafe {
                    let fd = libc::open(
                        path.as_ptr(),
                        libc::O_CREAT | libc::O_WRONLY | libc::O_TRUNC,
                        0o600,
                    );
                    if fd >= 0 {
                        libc::dup2(fd, 1);
                        if fd != 1 {
                            libc::close(fd);
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the orphan's standard descriptors are connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdio {
    /// stdin, stdout and stderr are pipes whose peer ends we close.
    ClosedPipes,
    /// Like [`Stdio::ClosedPipes`], but the parent keeps its ends of the
    /// pipes open until [`Orphan::close_peers`] is called.
    OpenPipes,
    /// Like [`Stdio::ClosedPipes`], but stdout goes to a temporary file.
    FileStdout,
    /// Like [`Stdio::ClosedPipes`], but stdout and stderr are a terminal.
    Terminal,
}

pub struct Orphan {
    pub pid: pid_t,
    pub identity: Identity,
    pty_master: Option<RawFd>,
    /// Parent ends of the pipes held open by [`Stdio::OpenPipes`].
    peers: Vec<RawFd>,
    /// Goes once the process has ended.
    _folder: TestFolder,
}

impl Orphan {
    /// Closes the parent's ends of the standard pipes, so the child's pipe
    /// descriptors now have their other end closed.
    pub fn close_peers(&mut self) {
        for fd in self.peers.drain(..) {
            // SAFETY: we own these descriptors.
            unsafe { libc::close(fd) };
        }
    }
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
        self.close_peers();
        if let Some(master) = self.pty_master.take() {
            // SAFETY: we own this descriptor.
            unsafe { libc::close(master) };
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

/// The path of this program as macOS gives it for the process of an
/// [`Orphan`]: a checkout can be under a link, as `/tmp` is.
pub fn own_executable() -> String {
    let path = std::env::current_exe().and_then(|path| path.canonicalize());
    let path = path.expect("current test executable");
    path.to_str().expect("utf-8 path").to_owned()
}

/// Starts a real orphaned process with `bundle_id` in its environment (or
/// with no `__CFBundleIdentifier` at all when `None`).
pub fn spawn_orphan(bundle_id: Option<&str>, stdio: Stdio) -> Orphan {
    spawn_orphan_with(bundle_id, stdio, "test_support::sleeper")
}

/// Like [`spawn_orphan`], running the ignored test `helper` in the child.
#[expect(clippy::disallowed_methods, reason = "takes the lock")]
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
    let keep_peers = matches!(stdio, Stdio::OpenPipes);
    let mut peers: Vec<RawFd> = Vec::new();

    let folder = TestFolder::new();
    let mut pty_master = None;
    let (child_stdout, child_stderr, parent_stdout, parent_stderr) = match stdio {
        Stdio::ClosedPipes | Stdio::OpenPipes => {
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
            let file = std::fs::File::create(folder.join("stdout")).expect("temporary file");
            let child_out = dup_high(file.into_raw_fd());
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

    let exe_text = own_executable();
    let program = CString::new("/bin/sh").unwrap();
    let script = CString::new(format!(
        "\"$1\" --exact {helper} --ignored --nocapture --test-threads=1 <&0 >&1 2>&2 & echo $! >&3"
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
            if name == b"__CFBundleIdentifier" || name == FOLDER.as_bytes() {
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
    let mut own_folder = format!("{FOLDER}=").into_bytes();
    own_folder.extend_from_slice(folder.as_os_str().as_bytes());
    env_storage.push(CString::new(own_folder).unwrap());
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
        if keep_peers {
            peers.push(parent_stdin_write);
        } else {
            // Close the parent's write end of stdin (the child reads EOF).
            libc::close(parent_stdin_write);
        }
    }
    if status != 0 {
        // SAFETY: close the remaining parent descriptors and report.
        unsafe {
            for fd in peers.drain(..) {
                libc::close(fd);
            }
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
            && !sys::responsible_app_alive(pid)
        {
            break;
        }
        if Instant::now() >= deadline {
            // SAFETY: clean up the orphan we failed to prepare.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                for fd in peers.drain(..) {
                    libc::close(fd);
                }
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
    // The test harness prints its startup lines before running the helper's
    // looping test. Drain past them before closing the parent's read ends so
    // the helper never dies writing into a closed pipe.
    if let Some(fd) = parent_stdout {
        wait_for_test_started(fd, helper);
    }
    // Closing the parent's read ends leaves the child's stdout/stderr pipes
    // with their other end closed. With OpenPipes the parent keeps them open
    // until the test calls `close_peers`.
    // SAFETY: these descriptors are ours.
    unsafe {
        if keep_peers {
            if let Some(fd) = parent_stdout.take() {
                peers.push(fd);
            }
            if let Some(fd) = parent_stderr.take() {
                peers.push(fd);
            }
        } else {
            if let Some(fd) = parent_stdout.take() {
                libc::close(fd);
            }
            if let Some(fd) = parent_stderr.take() {
                libc::close(fd);
            }
        }
    }
    let identity = sys::identity(pid).expect("orphan identity");
    Orphan {
        pid,
        identity,
        pty_master,
        peers,
        _folder: folder,
    }
}

/// Reads `fd` until the child test harness prints its test-started line, which
/// it only does before the end of the test with `--test-threads=1`. Whether it
/// did: a pipe closed before then ends the child when it writes that line.
pub fn wait_for_test_started(fd: RawFd, helper: &str) -> bool {
    let needle = format!("test {helper} ... ");
    let needle = needle.as_bytes();
    let mut seen: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut buf = [0u8; 256];
    while Instant::now() < deadline {
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut pollfd, 1, 50) };
        if ready < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
        if ready == 0 {
            continue;
        }
        // SAFETY: reading into a writable buffer.
        let read = unsafe { libc::read(fd, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
        if read <= 0 {
            break;
        }
        seen.extend_from_slice(&buf[..read as usize]);
        if seen.windows(needle.len()).any(|window| window == needle) {
            return true;
        }
        if seen.len() > 4096 {
            let keep = seen.len() - needle.len();
            seen.drain(..keep);
        }
    }
    false
}

/// An app that is there and that `disk::may_read` refuses, although reading it
/// asks the user for nothing: Safari, on a volume that is not the startup disk,
/// written with a `..` so that it does not pass for a part of macOS.
pub const REFUSED_APP: &str = "/System/Cryptexes/App/../App/System/Applications/Safari.app";

/// The launch agents beside [`REFUSED_APP`].
pub const REFUSED_AGENTS: &str = "/System/Cryptexes/App/../App/System/Library/LaunchAgents";

/// A folder for the files of a test, by its real path: `can_read` follows the
/// links on the way.
pub struct Scratch {
    folder: std::path::PathBuf,
    _files: crate::test_folder::TestFolder,
}

impl Scratch {
    pub fn new() -> Self {
        let files = crate::test_folder::TestFolder::new();
        Scratch {
            folder: files.canonicalize().unwrap(),
            _files: files,
        }
    }

    pub fn path(&self, name: &str) -> String {
        self.folder.join(name).to_str().unwrap().to_owned()
    }
}
