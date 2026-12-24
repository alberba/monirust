//! Update checks and replacing the installed app in place.
//!
//! This module holds the pure parts: checking whether a published release is
//! newer than the running version, verifying a download against its SHA-256
//! checksum, finding the `.app` bundle around the running executable and
//! swapping a freshly unpacked bundle over it. The window, network requests
//! and sheets live in `app/updater.rs`.

use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::disk;
use crate::texts;

/// Command shown in the sheet when the app cannot replace itself.
pub const MANUAL_COMMAND: &str =
    "curl -fsSL https://raw.githubusercontent.com/alberba/monirust/main/install.sh | sh";

/// Seconds between automatic checks at launch.
pub const CHECK_INTERVAL: f64 = 24.0 * 60.0 * 60.0;

/// The repository whose releases are checked.
pub const REPO: &str = "alberba/monirust";

/// A stable release newer than the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Version without the tag's leading `v`, for display.
    pub version: String,
    /// Release notes, as published in the GitHub release body.
    pub notes: String,
    pub zip_url: String,
    pub checksum_url: String,
}

unsafe extern "C" {
    fn CC_SHA256(data: *const c_void, len: u32, md: *mut u8) -> *mut u8;
    fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
}

/// Whether the automatic check at launch should run now. `last_checked` and
/// `now` are Unix seconds. A last check in the future (the clock was set
/// back) counts as due, so checks never stop until the clock catches up.
pub fn should_check_automatically(enabled: bool, last_checked: Option<f64>, now: f64) -> bool {
    enabled && last_checked.is_none_or(|last| now < last || now - last >= CHECK_INTERVAL)
}

/// Removes staging folders (`.<bundle name>.update-*`) that an update
/// interrupted by a quit or a crash left next to `bundle`. Call at launch,
/// before any update of this run starts.
pub fn remove_stale_staging(bundle: &Path) {
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let prefix = format!(".{name}.update-");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(&prefix))
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Builds the update notice for a GitHub release, or `None` if the release
/// is a draft, a pre-release, or not newer than the running version.
pub fn select_update(
    running: &str,
    tag: &str,
    notes: &str,
    draft: bool,
    prerelease: bool,
) -> Option<UpdateInfo> {
    if draft || prerelease || !is_newer_release(running, tag) {
        return None;
    }
    let version = tag.strip_prefix('v').unwrap_or(tag).to_string();
    let base = format!("https://github.com/{REPO}/releases/download/{tag}");
    Some(UpdateInfo {
        version,
        notes: notes.to_string(),
        zip_url: format!("{base}/monirust.zip"),
        checksum_url: format!("{base}/monirust.zip.sha256"),
    })
}

/// Whether `tag` names a stable release newer than `running`, comparing the
/// dotted numbers rather than the strings. A pre-release tag never triggers.
pub fn is_newer_release(running: &str, tag: &str) -> bool {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    if tag.contains('-') {
        return false;
    }
    let Some(latest) = parse_core(tag.split('+').next().unwrap_or(tag)) else {
        return false;
    };
    let running = running.strip_prefix('v').unwrap_or(running);
    let core = running.split(['-', '+']).next().unwrap_or(running);
    let Some(current) = parse_core(core) else {
        return false;
    };
    latest > current
}

fn parse_core(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some([major, minor, patch])
}

/// Extracts the first field of a `shasum -a 256` checksum file as lowercase
/// hex, if it is a valid SHA-256 digest.
pub fn parse_checksum(text: &str) -> Option<String> {
    let field = text.split_whitespace().next()?;
    if field.len() != 64 || !field.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(field.to_ascii_lowercase())
}

/// Checks `data` against the contents of a `monirust.zip.sha256` file.
pub fn verify_checksum(data: &[u8], checksum_file: &str) -> Result<(), String> {
    let expected = parse_checksum(checksum_file)
        .ok_or_else(|| "The release's SHA-256 checksum file is not valid.".to_string())?;
    if sha256_hex(data) == expected {
        Ok(())
    } else {
        Err(texts::CHECKSUM_MISMATCH.to_string())
    }
}

/// SHA-256 of `data` as lowercase hex, through the system's CommonCrypto.
pub fn sha256_hex(data: &[u8]) -> String {
    let len = u32::try_from(data.len()).expect("SHA-256 input fits in 32 bits");
    let mut digest = [0u8; 32];
    // SAFETY: `data` and `digest` are valid for their lengths.
    unsafe {
        CC_SHA256(data.as_ptr().cast(), len, digest.as_mut_ptr());
    }
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The nearest `.app` bundle around `executable`.
pub fn enclosing_app(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .skip(1)
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .map(Path::to_path_buf)
}

/// Whether `bundle` and its parent folder can both be written to, which is
/// what replacing it requires.
pub fn can_replace_bundle(bundle: &Path) -> bool {
    if !is_app_bundle(bundle) {
        return false;
    }
    let Some(parent) = bundle.parent() else {
        return false;
    };
    [bundle, parent].iter().all(|path| {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `path` is a valid NUL-terminated path.
        unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
    })
}

/// The writable `.app` bundle around `executable`, if there is one.
pub fn replaceable_bundle(executable: &Path) -> Option<PathBuf> {
    replaceable_where(executable, disk::may_read)
}

/// Replacing a bundle reads and writes the folder it is in, so `may_read` is
/// asked first.
fn replaceable_where(executable: &Path, may_read: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let bundle = enclosing_app(executable)?;
    let may_read = bundle.to_str().is_some_and(may_read);
    (may_read && can_replace_bundle(&bundle)).then_some(bundle)
}

/// The writable `.app` bundle containing the running executable. `None` when
/// running from a build directory, for example under `cargo run`.
pub fn current_replaceable_bundle() -> Option<PathBuf> {
    replaceable_bundle(&std::env::current_exe().ok()?)
}

/// Whether `path` looks like the unpacked monirust app bundle.
pub fn is_app_bundle(path: &Path) -> bool {
    path.join("Contents/MacOS/monirust").is_file() && path.join("Contents/Info.plist").is_file()
}

/// Replaces `destination` with `new_app`, leaving `destination` untouched if
/// the swap fails. Both paths must be on the same volume. On success the old
/// bundle is left at `new_app` for the caller to remove.
pub fn swap_bundle(new_app: &Path, destination: &Path) -> Result<(), String> {
    if !new_app.exists() {
        return Err(texts::UNPACKED_MISSING.to_string());
    }
    if destination.exists() {
        swap_existing(new_app, destination)
            .map_err(|error| texts::not_replaced(destination.display(), error))
    } else {
        std::fs::rename(new_app, destination)
            .map_err(|error| texts::not_moved(destination.display(), error))
    }
}

fn swap_existing(first: &Path, second: &Path) -> std::io::Result<()> {
    let invalid = || std::io::Error::from_raw_os_error(libc::EINVAL);
    let first = CString::new(first.as_os_str().as_bytes()).map_err(|_| invalid())?;
    let second = CString::new(second.as_os_str().as_bytes()).map_err(|_| invalid())?;
    // From <stdio.h>: atomically exchange the two paths.
    const RENAME_SWAP: c_uint = 0x0000_0002;
    // SAFETY: both paths are valid NUL-terminated strings.
    let result = unsafe { renamex_np(first.as_ptr(), second.as_ptr(), RENAME_SWAP) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[test]
    fn selects_a_newer_stable_release() {
        let update = select_update("0.1.0", "v0.2.0", "- **Hello:** World.", false, false)
            .expect("newer release is selected");
        assert_eq!(update.version, "0.2.0");
        assert_eq!(update.notes, "- **Hello:** World.");
        assert_eq!(
            update.zip_url,
            "https://github.com/alberba/monirust/releases/download/v0.2.0/monirust.zip"
        );
        assert_eq!(
            update.checksum_url,
            "https://github.com/alberba/monirust/releases/download/v0.2.0/monirust.zip.sha256"
        );
    }

    #[test]
    fn ignores_drafts_prereleases_and_older_tags() {
        assert!(select_update("0.1.0", "v0.2.0", "", true, false).is_none());
        assert!(select_update("0.1.0", "v0.2.0", "", false, true).is_none());
        assert!(select_update("0.1.0", "v0.1.0", "", false, false).is_none());
        assert!(select_update("0.1.0", "v0.0.9", "", false, false).is_none());
        assert!(select_update("0.1.0", "v0.2.0-beta.1", "", false, false).is_none());
        assert!(
            select_update("0.1.0", "v0.2.0-rc.1", "", false, true).is_none(),
            "a pre-release tag never triggers even when the flag is false"
        );
    }

    #[test]
    fn versions_compare_by_number_not_by_string() {
        assert!(is_newer_release("0.1.0", "v0.2.0"));
        assert!(is_newer_release("0.9.0", "v0.10.0"));
        assert!(is_newer_release("1.9.9", "v2.0.0"));
        assert!(is_newer_release("0.1", "v0.1.1"));
        assert!(!is_newer_release("0.10.0", "v0.9.0"));
        assert!(!is_newer_release("0.2.0", "v0.2.0"));
        assert!(!is_newer_release("0.1.0", "v0.2.0-beta.1"));
        assert!(!is_newer_release("0.1.0", "not a version"));
        assert!(!is_newer_release("0.1.0", "v0.1.0.1"));
    }

    #[test]
    fn a_running_prerelease_is_compared_by_its_numbers() {
        assert!(is_newer_release("0.2.0-beta.1", "v0.3.0"));
        assert!(!is_newer_release("0.2.0-beta.1", "v0.2.0"));
    }

    #[test]
    fn a_clock_set_back_does_not_stop_automatic_checks() {
        assert!(should_check_automatically(
            true,
            Some(2_000_000.0),
            1_000_000.0
        ));
    }

    #[test]
    fn stale_staging_folders_are_removed_and_nothing_else() {
        let root =
            std::env::temp_dir().join(format!("monirust-staging-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bundle = root.join("monirust.app");
        let stale = root.join(".monirust.app.update-123-1");
        let other = root.join(".other.app.update-123-1");
        for dir in [&bundle, &stale, &other] {
            std::fs::create_dir_all(dir.join("extract")).unwrap();
        }
        remove_stale_staging(&bundle);
        let result = (bundle.is_dir(), stale.exists(), other.is_dir());
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result, (true, false, true));
    }

    #[test]
    fn automatic_checks_run_at_most_daily_and_can_be_disabled() {
        let last = 1_000_000.0;
        assert!(!should_check_automatically(false, None, last));
        assert!(should_check_automatically(true, None, last));
        assert!(!should_check_automatically(
            true,
            Some(last),
            last + CHECK_INTERVAL - 1.0
        ));
        assert!(should_check_automatically(
            true,
            Some(last),
            last + CHECK_INTERVAL
        ));
        assert!(should_check_automatically(
            true,
            Some(last),
            last + CHECK_INTERVAL + 60.0
        ));
    }

    #[test]
    fn hashes_and_verifies_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let checksum =
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  monirust.zip\n";
        assert_eq!(
            parse_checksum(checksum).as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(verify_checksum(b"abc", checksum).is_ok());
        assert!(verify_checksum(b"abcd", checksum).is_err());
        assert!(verify_checksum(b"abc", "not a checksum").is_err());
        assert!(parse_checksum("abc").is_none());
        assert!(parse_checksum(&"z".repeat(64)).is_none());
    }

    #[test]
    fn finds_the_enclosing_app_bundle() {
        let executable = Path::new("/Applications/monirust.app/Contents/MacOS/monirust");
        assert_eq!(
            enclosing_app(executable).as_deref(),
            Some(Path::new("/Applications/monirust.app"))
        );
        assert_eq!(enclosing_app(Path::new("/tmp/debug/monirust")), None);
    }

    #[test]
    fn a_writable_bundle_can_be_replaced() {
        let dir = test_dir("bundle");
        let bundle = dir.join("Test.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::write(bundle.join("Contents/MacOS/monirust"), b"exe").unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), b"plist").unwrap();
        assert!(can_replace_bundle(&bundle));
        assert_eq!(
            replaceable_bundle(&bundle.join("Contents/MacOS/monirust")),
            Some(bundle.clone())
        );
        assert_eq!(
            replaceable_where(&bundle.join("Contents/MacOS/monirust"), |_| false),
            None,
            "where macOS could ask for access"
        );
        assert_eq!(
            replaceable_bundle(&dir.join("monirust")),
            None,
            "a binary outside an .app bundle cannot replace itself"
        );
        assert!(!can_replace_bundle(&dir.join("Missing.app")));
        remove_dir(&dir);
    }

    #[test]
    fn swapping_replaces_the_bundle_and_keeps_the_old_one_aside() {
        let dir = test_dir("swap");
        let destination = dir.join("monirust.app");
        std::fs::create_dir_all(destination.join("Contents")).unwrap();
        std::fs::write(destination.join("Contents/version"), b"old").unwrap();
        let new_app = dir.join("new.app");
        std::fs::create_dir_all(new_app.join("Contents")).unwrap();
        std::fs::write(new_app.join("Contents/version"), b"new").unwrap();

        swap_bundle(&new_app, &destination).unwrap();
        assert_eq!(
            std::fs::read(destination.join("Contents/version")).unwrap(),
            b"new"
        );
        assert_eq!(
            std::fs::read(new_app.join("Contents/version")).unwrap(),
            b"old"
        );
        remove_dir(&dir);
    }

    #[test]
    fn a_failed_swap_leaves_the_installed_bundle_working() {
        let dir = test_dir("swap-fail");
        let destination = dir.join("monirust.app");
        std::fs::create_dir_all(destination.join("Contents")).unwrap();
        std::fs::write(destination.join("Contents/version"), b"old").unwrap();
        let missing = dir.join("missing.app");

        assert!(swap_bundle(&missing, &destination).is_err());
        assert_eq!(
            std::fs::read(destination.join("Contents/version")).unwrap(),
            b"old"
        );
        remove_dir(&dir);
    }

    #[test]
    fn swapping_into_a_missing_destination_moves_the_bundle() {
        let dir = test_dir("swap-new");
        let destination = dir.join("monirust.app");
        let new_app = dir.join("new.app");
        std::fs::create_dir_all(new_app.join("Contents")).unwrap();
        std::fs::write(new_app.join("Contents/version"), b"new").unwrap();

        swap_bundle(&new_app, &destination).unwrap();
        assert_eq!(
            std::fs::read(destination.join("Contents/version")).unwrap(),
            b"new"
        );
        assert!(!new_app.exists());
        remove_dir(&dir);
    }

    #[test]
    fn recognizes_a_monirust_app_bundle() {
        let dir = test_dir("is-bundle");
        let app = dir.join("monirust.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        assert!(!is_app_bundle(&app));
        std::fs::write(app.join("Contents/MacOS/monirust"), b"exe").unwrap();
        std::fs::write(app.join("Contents/Info.plist"), b"plist").unwrap();
        assert!(is_app_bundle(&app));
        remove_dir(&dir);
    }

    fn test_dir(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "monirust-update-test-{}-{name}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn remove_dir(path: &Path) {
        let _ = std::fs::remove_dir_all(path);
    }
}
