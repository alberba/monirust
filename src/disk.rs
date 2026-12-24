//! Whether something on the disk may be read without macOS asking the user for
//! access: [`project::can_read`], plus the parts of macOS on a volume of their
//! own.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::launch_items::is_apple_cryptex;
use crate::{known, project};

/// Whether what is at `path` can be read, wherever its links lead. Ask before
/// any disk access that follows links, `stat` included.
pub fn may_read(path: &str) -> bool {
    project::can_read(path) || leads_to_cryptex(path)
}

/// Whether AppKit can read what the bundle at `path` declares: it follows any
/// link inside. The file is in one of these places; the last one is that of an
/// app for iPad.
pub fn may_read_declaration(path: &str) -> bool {
    ["Contents", ".", "Resources", "WrappedBundle"]
        .iter()
        .all(|folder| may_read(&format!("{path}/{folder}/Info.plist")))
}

/// The same for the icon of the app at `path`: the one it declares, the one in
/// its catalogue, or one that someone gave it in Finder.
pub fn may_read_icon(path: &str) -> bool {
    if !may_read_declaration(path) {
        return false;
    }
    let contents = Path::new(path).join("Contents");
    let declared = known::declaration(&contents).and_then(|info| info.string("CFBundleIconFile"));
    let resources = format!("{path}/Contents/Resources");
    let named = declared.is_none_or(|name| {
        // The extension can be left out.
        may_read(&format!("{resources}/{name}")) && may_read(&format!("{resources}/{name}.icns"))
    });
    named && may_read(&format!("{resources}/Assets.car")) && may_read(&format!("{path}/Icon\r"))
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
    fn links_inside_an_app_count() {
        let root = Scratch::new("inside");
        let app = |name: &str| {
            let app = root.path(&format!("{name}.app"));
            fs::create_dir_all(format!("{app}/Contents/Resources")).unwrap();
            let info =
                "<plist><dict><key>CFBundleIconFile</key><string>Face</string></dict></plist>";
            fs::write(format!("{app}/Contents/Info.plist"), info).unwrap();
            app
        };
        let whole = app("whole");
        assert!(may_read_declaration(&whole) && may_read_icon(&whole));
        for (index, inside) in [
            "Contents",
            "Contents/Info.plist",
            "Info.plist",
            "Resources",
            "WrappedBundle",
        ]
        .iter()
        .enumerate()
        {
            let app = app(&format!("declares{index}"));
            let link = format!("{app}/{inside}");
            let _ = fs::rename(&link, root.path(&format!("old{index}")));
            symlink("/dev", &link).unwrap();
            assert!(!may_read_declaration(&app), "{inside}");
            assert!(!may_read_icon(&app), "{inside}");
        }
        for (index, inside) in ["Face", "Face.icns", "Assets.car"].iter().enumerate() {
            let app = app(&format!("icon{index}"));
            symlink("/dev/null", format!("{app}/Contents/Resources/{inside}")).unwrap();
            assert!(may_read_declaration(&app), "{inside}");
            assert!(!may_read_icon(&app), "{inside}");
        }
        let app = app("finder");
        symlink("/dev/null", format!("{app}/Icon\r")).unwrap();
        assert!(!may_read_icon(&app));
        assert!(may_read_icon("/Applications/Safari.app"));
    }

    #[test]
    fn a_link_is_resolved_only_when_its_text_is_enough() {
        let resolve = |target: &str| resolve(Path::new("/a/b"), Path::new(target));
        assert_eq!(resolve("../c/./d"), Some("/a/c/d".into()));
        assert_eq!(resolve("/c"), Some("/c".into()));
        assert_eq!(resolve("c/../d"), None);
    }
}
