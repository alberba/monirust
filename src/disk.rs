//! Whether something on the disk may be read without macOS asking the user for
//! access: [`project::can_read`], plus the parts of macOS on a volume of their
//! own.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::launch_items::is_apple_cryptex;
use crate::project;

/// Whether what is at `path` can be read, wherever its links lead. Ask before
/// any disk access that follows links, `stat` included.
pub fn may_read(path: &str) -> bool {
    project::can_read(path) || leads_to_cryptex(path)
}

/// Whether `path` is in one of the volumes macOS keeps for its own apps, or
/// goes there through a link, as `/Applications/Safari.app` does. Only Apple
/// can put anything there.
fn leads_to_cryptex(path: &str) -> bool {
    if path.split('/').any(|name| name == "..") {
        return false;
    }
    is_apple_cryptex(path) || linked_to_cryptex(Path::new(path)).unwrap_or(false)
}

fn linked_to_cryptex(path: &Path) -> Option<bool> {
    // What follows the last folder that can be read is what was refused.
    let folder = path
        .ancestors()
        .skip(1)
        .find(|folder| folder.to_str().is_some_and(project::can_read))?;
    let mut rest = path.strip_prefix(folder).ok()?.components();
    let folder = folder.canonicalize().ok()?;
    let link = folder.join(rest.next()?);
    if !project::can_look_at(link.to_str()?) {
        return Some(false);
    }
    let target = resolve(&folder, &fs::read_link(link).ok()?)?;
    Some(is_apple_cryptex(target.join(rest.as_path()).to_str()?))
}

/// Where a link in `folder`, a path without links, leads. `None` when its text
/// does not tell: a `..` after a name depends on what that name is.
pub(crate) fn resolve(folder: &Path, target: &Path) -> Option<PathBuf> {
    let mut path = folder.to_owned();
    let mut named = false;
    for component in target.components() {
        match component {
            Component::ParentDir if named => return None,
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(name) => {
                named = true;
                path.push(name);
            }
            Component::RootDir => path = PathBuf::from("/"),
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::test_support::{REFUSED_APP, Scratch};

    #[test]
    fn apps_of_macos_on_their_own_volume_can_be_read() {
        let app = "/System/Cryptexes/App/System/Applications/Safari.app";
        assert!(may_read(app));
        assert!(may_read(&format!("{app}/Contents/Info.plist")));
        assert!(may_read(
            "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app"
        ));
        let root = Scratch::new("cryptex");
        symlink(app, root.path("Browser.app")).unwrap();
        assert!(may_read(&root.path("Browser.app")));
        assert!(may_read(&root.path("Browser.app/Contents/Info.plist")));
        // As macOS installs it.
        assert!(may_read("/Applications/Safari.app"));
    }

    #[test]
    fn nothing_else_outside_the_startup_disk_can() {
        assert!(Path::new(REFUSED_APP).is_dir(), "what the tests rely on");
        assert!(!may_read(REFUSED_APP));
        let root = Scratch::new("refused");
        for (link, target) in [
            ("detour", REFUSED_APP),
            ("device", "/dev/null"),
            ("guarded", "/Users/nobody-here/Documents/X.app"),
            ("volume", "/Volumes/Nowhere/X.app"),
            ("other", "/System/Volumes/Preboot/X.app"),
        ] {
            symlink(target, root.path(link)).unwrap();
            assert!(!may_read(&root.path(link)), "{link}");
            assert!(!may_read(&root.path(&format!("{link}/in"))), "{link}/in");
        }
        assert!(!may_read("/Users/nobody-here/Documents/X.app"));
        assert!(!may_read("relative/X.app"));
        assert!(may_read(&root.path("not-there")));
    }

    #[test]
    fn a_link_is_resolved_only_when_its_text_is_enough() {
        let resolve = |target: &str| resolve(Path::new("/a/b"), Path::new(target));
        assert_eq!(resolve("../c/./d"), Some("/a/c/d".into()));
        assert_eq!(resolve("/c"), Some("/c".into()));
        assert_eq!(resolve("c/../d"), None);
    }
}
