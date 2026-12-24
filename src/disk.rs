//! Whether something on the disk may be read without macOS asking the user for
//! access: [`project::can_read`], plus the parts of macOS on a volume of their
//! own.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::launch_items::is_apple_cryptex;
use crate::sys::{self, Mount};
use crate::{plist, project};

/// Whether what is at `path` can be read, wherever its links lead. Ask before
/// any disk access that follows links, `stat` included.
pub fn may_read(path: &str) -> bool {
    is_part_of_macos(path)
        || project::can_read(path)
        || leads_to_macos(path)
        || in_known_mount(path, &sys::mounts(), &project::can_read, &|path| {
            fs::symlink_metadata(path).map_or_else(
                // What cannot be told could be one.
                |error| error.kind() != ErrorKind::NotFound,
                |metadata| metadata.is_symlink(),
            )
        })
}

/// Where a bundle can keep its declaration: an app, one without `Contents`, an
/// older one, and one for iPad.
const FOLDERS: [&str; 4] = ["Contents", ".", "Resources", "WrappedBundle"];

/// Whether AppKit can read what the bundle at `path` declares: it follows any
/// link inside.
pub fn may_read_declaration(path: &str) -> bool {
    FOLDERS
        .iter()
        .all(|folder| may_read(&format!("{path}/{folder}/Info.plist")))
}

/// The same for the icon of the app at `path`. AppKit opens `PkgInfo` itself
/// and leaves the rest to another process of macOS, which follows links too.
pub fn may_read_icon(path: &str) -> bool {
    may_read_declaration(path)
        && may_read(&format!("{path}/Icon\r"))
        && FOLDERS.iter().all(|folder| {
            let folder = format!("{path}/{folder}");
            let info = format!("{folder}/Info.plist");
            let mut names = vec!["PkgInfo".to_owned(), "Assets.car".to_owned()];
            if let Some(info) = plist::read(Path::new(&info)) {
                names.extend(declared_icons(&info));
            } else if !matches!(Path::new(&info).try_exists(), Ok(false)) {
                // It could name anything.
                return false;
            }
            [folder.clone(), format!("{folder}/Resources")]
                .iter()
                .all(|folder| may_read_named(folder, &names))
        })
}

/// The files that `info` names as icons, often without their ending.
fn declared_icons(info: &plist::Dictionary) -> Vec<String> {
    let mut names: Vec<String> = info.string("CFBundleIconFile").into_iter().collect();
    names.extend(info.string_array("CFBundleIconFiles").unwrap_or_default());
    for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
        let primary = info
            .dictionary(key)
            .and_then(|icons| icons.dictionary("CFBundlePrimaryIcon"));
        let files = primary.and_then(|icon| icon.string_array("CFBundleIconFiles"));
        names.extend(files.unwrap_or_default());
    }
    names.retain(|name| !name.is_empty());
    names
}

/// Whether every file in `folder` called like one of `names`, whatever its size
/// and ending, can be read.
fn may_read_named(folder: &str, names: &[String]) -> bool {
    // A name can be a path that leaves the bundle without a link.
    let mut paths = names
        .iter()
        .filter(|name| name.contains('/'))
        .map(|name| Path::new(folder).join(name));
    if !may_read(folder) || !paths.all(|path| path.to_str().is_some_and(may_read)) {
        return false;
    }
    let mut entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        // Its files can be opened by name also when it cannot be listed.
        Err(error) => return error.kind() == ErrorKind::NotFound,
    };
    entries.all(|entry| {
        let Ok(entry) = entry else { return false };
        let file = entry.file_name().to_string_lossy().to_lowercase();
        // The disk ignores case.
        let is_named = names
            .iter()
            .any(|name| file.starts_with(&name.to_lowercase()));
        !is_named
            || entry.file_type().is_ok_and(|kind| !kind.is_symlink())
            || entry.path().to_str().is_some_and(may_read)
    })
}

/// Whether `path` is where only Apple can put anything: a framework of macOS,
/// as some are links to another of its volumes, or one of the volumes it keeps
/// for its own apps. Not the rest of `/System/Library`: a few of its folders are
/// on the data volume. Only the exact spelling counts, as in a launch item
/// anyone can write the path.
pub(crate) fn is_part_of_macos(path: &str) -> bool {
    let frameworks = [
        "/System/Library/Frameworks/",
        "/System/Library/PrivateFrameworks/",
    ];
    (frameworks.iter().any(|folder| path.starts_with(folder)) || is_apple_cryptex(path))
        && !path.split('/').any(|name| name == "..")
}

/// Whether a link on the way to `path` leads to a part of macOS, as
/// `/Applications/Safari.app` does.
fn leads_to_macos(path: &str) -> bool {
    !path.split('/').any(|name| name == "..") && linked_to_macos(Path::new(path)).unwrap_or(false)
}

fn linked_to_macos(path: &Path) -> Option<bool> {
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
    Some(is_part_of_macos(target.join(rest.as_path()).to_str()?))
}

/// Whether `path` is in one of two places that macOS mounts by itself, neither
/// of them a disk of the user's. No link in them is followed.
///
/// - The runtime of a simulator, in a folder only the system writes to.
/// - An app downloaded and not yet moved, which runs from a mirror of its
///   bundle (App Translocation). What is read is the bundle, so that is what is
///   judged: in Downloads it is as guarded as ever.
fn in_known_mount(
    path: &str,
    mounts: &[Mount],
    can_read: &dyn Fn(&str) -> bool,
    is_link: &dyn Fn(&Path) -> bool,
) -> bool {
    let path = Path::new(path);
    if path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    let mount = mounts
        .iter()
        .filter(|mount| path.starts_with(&mount.on))
        .max_by_key(|mount| mount.on.len());
    let Some(mount) = mount.filter(|mount| mount.read_only && mount.hidden) else {
        return false;
    };
    let Ok(inside) = path.strip_prefix(&mount.on) else {
        return false;
    };
    let no_link = |root: &Path, inside: &Path| {
        let mut at = root.to_owned();
        inside.components().all(|name| {
            at.push(name);
            !is_link(&at)
        })
    };
    if mount.kind == "apfs" && mount.on.starts_with("/Library/Developer/CoreSimulator/") {
        return no_link(Path::new(&mount.on), inside);
    }
    let is_mirror = mount.kind == "nullfs"
        && mount.on.starts_with("/private/var/folders/")
        && mount.on.contains("/AppTranslocation/");
    let source = Path::new(&mount.from);
    // The mirror shows the bundle as `d/<name>`.
    let shown = source.file_name().map(|name| Path::new("d").join(name));
    let Some(inside) = shown.and_then(|shown| inside.strip_prefix(shown).ok()) else {
        return false;
    };
    is_mirror && source.join(inside).to_str().is_some_and(can_read) && no_link(source, inside)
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
    use std::os::unix::fs::{PermissionsExt, symlink};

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
        let root = Scratch::new();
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
        let root = Scratch::new();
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
        let root = Scratch::new();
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
        for (index, (key, inside)) in [
            ("<key>CFBundleIconFile</key><string>Face</string>", "Contents/Resources/Face"),
            ("<key>CFBundleIconFile</key><string>Face</string>", "Contents/Resources/face.icns"),
            ("<key>CFBundleIconFiles</key><array><string>Face</string></array>", "Contents/Resources/Face@2x.png"),
            ("<key>CFBundleIcons</key><dict><key>CFBundlePrimaryIcon</key><dict><key>CFBundleIconFiles</key><array><string>Face</string></array></dict></dict>", "Contents/Resources/Face60x60@2x.png"),
            ("<key>CFBundleIconFile</key><string>/dev/null</string>", "unused"),
            ("", "Contents/Resources/Assets.car"),
            ("", "Contents/PkgInfo"),
        ]
        .into_iter()
        .enumerate()
        {
            let app = app(&format!("icon{index}"));
            let info = format!("<plist><dict>{key}</dict></plist>");
            fs::write(format!("{app}/Contents/Info.plist"), info).unwrap();
            symlink("/dev/null", format!("{app}/{inside}")).unwrap();
            assert!(may_read_declaration(&app), "{inside}");
            assert!(!may_read_icon(&app), "{inside}");
        }
        let unclear = app("unclear");
        fs::write(format!("{unclear}/Contents/Info.plist"), "nothing").unwrap();
        assert!(!may_read_icon(&unclear), "could name anything");
        let resources = app("resources");
        fs::remove_dir_all(format!("{resources}/Contents/Resources")).unwrap();
        symlink("/dev", format!("{resources}/Contents/Resources")).unwrap();
        assert!(!may_read_icon(&resources), "the folder of the icons");
        let unlisted = app("unlisted");
        let resources = format!("{unlisted}/Contents/Resources");
        symlink("/dev/null", format!("{resources}/Assets.car")).unwrap();
        let set_mode = |mode| fs::set_permissions(&resources, fs::Permissions::from_mode(mode));
        set_mode(0o311).unwrap();
        let cleared = may_read_icon(&unlisted);
        // So that the folder can be removed.
        set_mode(0o755).unwrap();
        assert!(!cleared, "a folder that cannot be listed");
        // Another file of the app is no icon.
        symlink("/dev/null", format!("{whole}/Contents/Resources/Other")).unwrap();
        assert!(may_read_icon(&whole));
        let app = app("finder");
        symlink("/dev/null", format!("{app}/Icon\r")).unwrap();
        assert!(!may_read_icon(&app));
        assert!(may_read_icon("/Applications/Safari.app"));
    }

    #[test]
    fn frameworks_of_macos_on_another_volume_can_be_read() {
        assert!(may_read("/System/Library/Frameworks/WebKit.framework"));
        assert!(is_part_of_macos(
            "/System/Library/Frameworks/Acme.framework"
        ));
        assert!(!is_part_of_macos("/System/Library/../Volumes/Data/App.app"));
        assert!(!is_part_of_macos("/System/Library/Caches/App.app"));
        assert!(!is_part_of_macos("/System/Volumes/Data/App.app"));
    }

    #[test]
    fn what_macos_mounts_by_itself_is_told_from_a_disk() {
        let simulator = "/Library/Developer/CoreSimulator/Volumes/iOS_1";
        let mirror = "/private/var/folders/ab/cd/X/AppTranslocation/12-34";
        let mount = |on: &str, from: &str, kind: &str| Mount {
            on: on.to_owned(),
            from: from.to_owned(),
            kind: kind.to_owned(),
            read_only: true,
            hidden: true,
        };
        let known = |path: &str, mounts: &[Mount]| {
            let root = mount("/", "/dev/disk3s1", "apfs");
            let mounts = [&[root], mounts].concat();
            in_known_mount(
                path,
                &mounts,
                &|path| !path.contains("/Downloads/"),
                &|path| path.ends_with("link"),
            )
        };

        let runtime = [mount(simulator, "/dev/disk9s1", "apfs")];
        let app = format!("{simulator}/Runtime/Applications/Acme.app");
        assert!(known(&app, &runtime));
        assert!(!known(&app, &[]), "nothing is mounted there");
        assert!(!known(&format!("{app}/link/x"), &runtime));
        assert!(!known(&format!("{app}/../x"), &runtime));
        assert!(!known(
            "/Volumes/Backup/Acme.app",
            &[mount("/Volumes/Backup", "/dev/disk9s1", "apfs")]
        ));
        for change in [
            |mount: &mut Mount| mount.read_only = false,
            |mount: &mut Mount| mount.hidden = false,
            |mount: &mut Mount| mount.kind = "smbfs".to_owned(),
        ] {
            let mut mounts = runtime.clone();
            change(&mut mounts[0]);
            assert!(!known(&app, &mounts), "{mounts:?}");
        }
        let inner = mount(&format!("{simulator}/Runtime"), "/dev/disk8s1", "hfs");
        assert!(
            !known(&app, &[runtime[0].clone(), inner]),
            "another disk inside"
        );

        let app = format!("{mirror}/d/Acme.app/Contents/Info.plist");
        let of = |source: &str| [mount(mirror, source, "nullfs")];
        assert!(known(&app, &of("/Users/alice/Desk/Acme.app")));
        assert!(
            !known(&app, &of("/Users/alice/Downloads/Acme.app")),
            "judged by its source"
        );
        assert!(
            !known(&app, &of("/Users/alice/Desk/Other.app")),
            "not that app"
        );
        assert!(!known(&app, &of("/dev/disk9s1")));
        assert!(!known(
            &app,
            &[mount(mirror, "/Users/alice/Desk/Acme.app", "apfs")]
        ));
        assert!(!known(
            &format!("{mirror}/d/Acme.app/link"),
            &of("/Users/alice/Desk/Acme.app")
        ));
        let other = "/private/var/folders/ab/cd/T/12-34";
        let mounts = [mount(other, "/Users/alice/Desk/Acme.app", "nullfs")];
        assert!(!known(&format!("{other}/d/Acme.app"), &mounts));
        assert!(!known(
            "/mnt/d/Acme.app",
            &[mount("/mnt", "/Users/alice/Desk/Acme.app", "nullfs")]
        ));
    }

    #[test]
    fn a_link_is_resolved_only_when_its_text_is_enough() {
        let resolve = |target: &str| resolve(Path::new("/a/b"), Path::new(target));
        assert_eq!(resolve("../c/./d"), Some("/a/c/d".into()));
        assert_eq!(resolve("/c"), Some("/c".into()));
        assert_eq!(resolve("c/../d"), None);
    }
}
