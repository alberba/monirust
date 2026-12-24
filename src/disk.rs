//! Whether something on the disk may be read without macOS asking the user for
//! access: [`project::can_read`], plus the parts of macOS on a volume of their
//! own.

use std::fs::{self, ReadDir};
use std::io::{self, ErrorKind};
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
        || in_simulator(path, &sys::mounts(), &could_be_link)
}

/// A path that [`may_read`] cleared.
#[derive(Clone, Copy)]
pub struct Readable<'a>(&'a Path);

/// `path`, to read what is there, if [`may_read`] clears it.
pub fn readable<P: AsRef<Path> + ?Sized>(path: &P) -> Option<Readable<'_>> {
    let path = path.as_ref();
    path.to_str()
        .is_some_and(may_read)
        .then_some(Readable(path))
}

#[expect(
    clippy::disallowed_methods,
    reason = "the path was cleared to make a `Readable`"
)]
impl Readable<'_> {
    pub fn exists(self) -> bool {
        self.0.exists()
    }

    pub fn is_dir(self) -> bool {
        self.0.is_dir()
    }

    pub fn is_file(self) -> bool {
        self.0.is_file()
    }

    pub fn canonicalize(self) -> io::Result<PathBuf> {
        self.0.canonicalize()
    }

    pub fn read_dir(self) -> io::Result<ReadDir> {
        self.0.read_dir()
    }
}

/// Where a bundle can keep its own folders: itself, the app for iPad that it
/// wraps, and the version of a framework in use.
pub(crate) const BUNDLE_ROOTS: [&str; 3] = ["", "WrappedBundle", "Versions/Current"];

/// Folders, in each of those, that can hold the declaration of a bundle, its
/// loose signature, its executable or its icons.
pub(crate) const BUNDLE_FOLDERS: [&str; 5] = [
    "",
    "Contents",
    "Resources",
    "Support Files",
    "Support Files/Executables",
];

/// What declares a bundle, the most specific first.
pub(crate) const DECLARATIONS: [&str; 2] = ["Info-macos.plist", "Info.plist"];

/// Whether AppKit can read what the bundle at `path` declares: it follows any
/// link inside.
pub fn may_read_declaration(path: &str) -> bool {
    declarations(path).is_some()
}

/// The folders of the bundle at `path` and the files in them that declare it.
/// `None` if any of those files leads to where the disk may not be read.
fn declarations(path: &str) -> Option<(Vec<PathBuf>, Vec<PathBuf>)> {
    // Those of `inside` that could be in `folder`.
    let reach = |folder: &Path, inside: &[&str]| -> Option<Vec<PathBuf>> {
        let paths = inside.iter().map(|name| match *name {
            "" => folder.to_owned(),
            name => folder.join(name),
        });
        let mut found = Vec::new();
        for path in paths {
            path.to_str().is_some_and(may_read).then_some(())?;
            #[expect(clippy::disallowed_methods, reason = "cleared by the line above")]
            if !matches!(path.try_exists(), Ok(false)) {
                found.push(path);
            }
        }
        Some(found)
    };
    let mut folders = Vec::new();
    for root in reach(Path::new(path), &BUNDLE_ROOTS)? {
        folders.extend(reach(&root, &BUNDLE_FOLDERS)?);
    }
    let mut files = Vec::new();
    for folder in &folders {
        files.extend(reach(folder, &DECLARATIONS)?);
    }
    Some((folders, files))
}

/// The same for the icon of the app at `path`. AppKit opens `PkgInfo` itself
/// and leaves the rest to another process of macOS, which follows links too.
/// Every link beside them counts, as the disk takes many spellings for a name.
pub fn may_read_icon(path: &str) -> bool {
    let Some((mut folders, files)) = declarations(path) else {
        return false;
    };
    let mut named = Vec::new();
    for file in files {
        // One we cannot read could name anything.
        #[expect(clippy::disallowed_methods, reason = "`declarations` cleared it")]
        let Some(info) = plist::read(&file) else {
            return false;
        };
        named.extend(declared_icons(&info));
    }
    // A name can be a path that leaves the bundle without a link.
    named.retain(|name| name.contains('/'));
    folders.extend(
        folders
            .clone()
            .iter()
            .map(|folder| folder.join("Resources")),
    );
    folders.iter().all(|folder| {
        let may_read = |path: &Path| path.to_str().is_some_and(may_read);
        may_read(folder)
            && named.iter().all(|name| may_read(&folder.join(name)))
            && may_read_links(folder)
    })
}

/// The files that `info` names as icons.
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
    names
}

/// Whether every link in `folder`, which may be read, can be followed.
#[expect(clippy::disallowed_methods, reason = "the caller cleared the folder")]
fn may_read_links(folder: &Path) -> bool {
    let mut entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        // Its files can be opened by name also when it cannot be listed.
        Err(error) => return error.kind() == ErrorKind::NotFound,
    };
    entries.all(|entry| {
        entry.is_ok_and(|entry| {
            entry.file_type().is_ok_and(|kind| !kind.is_symlink())
                || entry.path().to_str().is_some_and(may_read)
        })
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

#[expect(
    clippy::disallowed_methods,
    reason = "the folder can be read, and the link is only looked at once cleared"
)]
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

/// Whether `path` is in the runtime of a simulator: a volume that macOS mounts
/// by itself, in a folder only the system writes to. No link in it is followed.
fn in_simulator(path: &str, mounts: &[Mount], could_be_link: &dyn Fn(&Path) -> bool) -> bool {
    let path = Path::new(path);
    if path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    // The disk ignores case, so another volume inside counts in any.
    let lower = path.to_string_lossy().to_lowercase();
    let mount = mounts
        .iter()
        .filter(|mount| Path::new(&lower).starts_with(mount.on.to_lowercase()))
        .max_by_key(|mount| mount.on.len());
    let Some(mount) = mount.filter(|mount| {
        mount.on.starts_with("/Library/Developer/CoreSimulator/")
            && mount.kind == "apfs"
            && mount.read_only
            && mount.hidden
    }) else {
        return false;
    };
    let mut at = PathBuf::from(&mount.on);
    path.strip_prefix(&mount.on).is_ok_and(|inside| {
        inside.components().all(|name| {
            at.push(name);
            !could_be_link(&at)
        })
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "only for a volume of a simulator, one step at a time"
)]
fn could_be_link(path: &Path) -> bool {
    fs::symlink_metadata(path).map_or_else(
        |error| error.kind() != ErrorKind::NotFound,
        |metadata| metadata.is_symlink(),
    )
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
            "Contents/Info-macos.plist",
            "Info.plist",
            "Info-macos.plist",
            "Resources",
            "Resources/Info-macos.plist",
            "Support Files",
            "Support Files/Info.plist",
            "Support Files/Info-macos.plist",
            "Versions/Current",
            "WrappedBundle",
            "WrappedBundle/Info.plist",
        ]
        .iter()
        .enumerate()
        {
            let app = app(&format!("declares{index}"));
            let link = format!("{app}/{inside}");
            let _ = fs::rename(&link, root.path(&format!("old{index}")));
            fs::create_dir_all(Path::new(&link).parent().unwrap()).unwrap();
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
        let specific = app("specific");
        let info =
            "<plist><dict><key>CFBundleIconFile</key><string>/dev/null</string></dict></plist>";
        fs::write(format!("{specific}/Contents/Info-macos.plist"), info).unwrap();
        assert!(!may_read_icon(&specific), "named in the other declaration");
        // The disk finds one spelling of an accent by the other.
        let accent = app("accent");
        let info =
            "<plist><dict><key>CFBundleIconFile</key><string>Caf\u{e9}</string></dict></plist>";
        fs::write(format!("{accent}/Contents/Info.plist"), info).unwrap();
        symlink(
            "/dev/null",
            format!("{accent}/Contents/Resources/Cafe\u{301}"),
        )
        .unwrap();
        assert!(!may_read_icon(&accent));
        // A link that stays inside the app is no reason to refuse.
        symlink("Info.plist", format!("{whole}/Contents/Same")).unwrap();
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
    fn the_runtime_of_a_simulator_is_told_from_a_disk() {
        let volume = "/Library/Developer/CoreSimulator/Volumes/iOS_1";
        let mount = |on: &str, kind: &str| Mount {
            on: on.to_owned(),
            kind: kind.to_owned(),
            read_only: true,
            hidden: true,
        };
        let known = |path: &str, mounts: &[Mount]| {
            let mounts = [&[mount("/", "apfs")], mounts].concat();
            in_simulator(path, &mounts, &|path| path.ends_with("link"))
        };
        let runtime = [mount(volume, "apfs")];
        let app = format!("{volume}/Runtime/Applications/Acme.app");
        assert!(known(&app, &runtime));
        assert!(!known(&app, &[]), "nothing is mounted there");
        assert!(!known(&format!("{app}/link/x"), &runtime));
        assert!(!known(&format!("{app}/../x"), &runtime));
        let disk = [mount("/Volumes/Backup", "apfs")];
        assert!(!known("/Volumes/Backup/Acme.app", &disk));
        for change in [
            |mount: &mut Mount| mount.read_only = false,
            |mount: &mut Mount| mount.hidden = false,
            |mount: &mut Mount| mount.kind = "smbfs".to_owned(),
        ] {
            let mut mounts = runtime.clone();
            change(&mut mounts[0]);
            assert!(!known(&app, &mounts), "{mounts:?}");
        }
        for inner in ["Runtime", "runtime"] {
            let inner = mount(&format!("{volume}/{inner}"), "hfs");
            let mounts = [runtime[0].clone(), inner];
            assert!(!known(&app, &mounts), "another disk inside");
        }
    }

    #[test]
    fn a_link_is_resolved_only_when_its_text_is_enough() {
        let resolve = |target: &str| resolve(Path::new("/a/b"), Path::new(target));
        assert_eq!(resolve("../c/./d"), Some("/a/c/d".into()));
        assert_eq!(resolve("/c"), Some("/c".into()));
        assert_eq!(resolve("c/../d"), None);
    }
}
