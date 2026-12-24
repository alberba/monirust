//! Folders for the files of tests, also of those in `tests/`.
//!
//! A test that ends, passed or failed, removes its folder. A test that is
//! killed cannot, so the first folder of each run removes the ones that killed
//! runs left. It must never remove one in use, as several checkouts run their
//! tests at the same time, nor anything the tests did not make. Hence:
//!
//! - whoever makes a folder holds a lock on it (`flock`) while it is in use,
//!   which macOS lets go when that process ends in any way;
//! - it then marks it with an extended attribute, so that nothing is seen
//!   inside. A folder without the mark, such as one that is being made, stays.

#![cfg(test)]

use std::ffi::CStr;
use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind};
use std::ops::Deref;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Short: the path of a socket inside has at most 103 bytes.
const PREFIX: &str = "monirust-tmp-";
const MARK: &CStr = c"io.github.alberba.monirust.test-folder";

/// An empty folder in the temporary directory, removed when dropped.
#[derive(Debug)]
pub struct TestFolder {
    path: PathBuf,
    _lock: File,
}

impl TestFolder {
    pub fn new() -> Self {
        static LEFTOVERS: Once = Once::new();
        let parent = std::env::temp_dir();
        LEFTOVERS.call_once(|| remove_leftovers(&parent));
        let (path, _lock) = make(&parent);
        TestFolder { path, _lock }
    }
}

impl Deref for TestFolder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        // The lock is let go after this.
        if let Err(error) = remove(&self.path) {
            let message = format!("{} was left behind: {error}", self.path.display());
            if std::thread::panicking() {
                eprintln!("{message}");
            } else {
                panic!("{message}");
            }
        }
    }
}

/// Makes a folder in `parent`, in use until the file returned is closed.
pub fn make(parent: &Path) -> (PathBuf, File) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = loop {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{PREFIX}{}-{number}", std::process::id()));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break path,
            // Of a killed run that had the same process number.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => panic!("{}: {error}", path.display()),
        }
    };
    let folder = claim(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    (path, folder)
}

/// Locks and marks a new folder. One that cannot be is removed: without the
/// mark, no later run would.
pub fn claim(path: &Path) -> io::Result<File> {
    let claimed = open(path).and_then(|folder| {
        // Another run can hold it for a moment, to see that it has no mark.
        lock(&folder, 0)?;
        let (file, name) = (folder.as_raw_fd(), MARK.as_ptr());
        // SAFETY: an open descriptor, a C string and an empty value.
        match unsafe { libc::fsetxattr(file, name, std::ptr::null(), 0, 0, 0) } {
            0 => Ok(folder),
            _ => Err(io::Error::last_os_error()),
        }
    });
    if claimed.is_err() {
        let _ = fs::remove_dir(path);
    }
    claimed
}

/// Removes the folders of tests in `parent` that nobody uses any more.
pub fn remove_leftovers(parent: &Path) {
    for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
        if entry.file_name().as_encoded_bytes().starts_with(PREFIX.as_bytes())
            // Whatever cannot be opened or removed stays for its owner to see.
            && let Ok(folder) = open(&entry.path())
            && is_leftover(&entry.path(), &folder)
        {
            let _ = remove(&entry.path());
        }
    }
}

/// Whether `folder`, which was opened at `path`, is of a test that ended. The
/// lock this takes keeps other runs away from it until `folder` is closed.
pub fn is_leftover(path: &Path, folder: &File) -> bool {
    if lock(folder, libc::LOCK_NB).is_err() {
        return false;
    }
    // SAFETY: an open descriptor and a C string; without room it only looks.
    let mark = unsafe {
        libc::fgetxattr(
            folder.as_raw_fd(),
            MARK.as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    // Its test can have removed it since it was opened.
    let (Ok(here), Ok(opened)) = (fs::symlink_metadata(path), folder.metadata()) else {
        return false;
    };
    // SAFETY: it only returns a number.
    let own = opened.uid() == unsafe { libc::geteuid() };
    mark >= 0 && own && (here.dev(), here.ino()) == (opened.dev(), opened.ino())
}

/// Opens a folder, never through a link. Programs started later do not get it.
pub fn open(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn lock(folder: &File, how: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: an open descriptor.
        if unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX | how) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Removes a folder with all it has. Another process can still be adding a
/// file, as macOS does when it stores preferences, so it insists for a while.
fn remove(path: &Path) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::remove_dir_all(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                give_access(path);
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => return Ok(()),
        }
    }
}

/// Opens the folders that a test had closed to itself. Follows no link.
fn give_access(folder: &Path) {
    let _ = fs::set_permissions(folder, Permissions::from_mode(0o700));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            give_access(&entry.path());
        }
    }
}
