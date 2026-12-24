//! What macOS's own processes are for: the area each belongs to and a
//! sentence that explains it.
//!
//! Only processes that run a file macOS protects are explained, so another
//! program with a system name gets nothing. One without an entry gets what
//! the kind of extension its own bundle declares says, if it is one. Any other
//! belongs to [`Area::Other`]: its area is never worked out from its name.

mod entries;
mod extensions;

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::lang::Text;
use crate::{disk, plist};

/// Longest declaration of a bundle read, in bytes. Real ones take a few
/// thousand.
const MAX_DECLARATION: u64 = 1 << 20;

/// What a macOS process works on. Each area is a row in the macOS group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    Spotlight,
    Siri,
    Photos,
    ICloud,
    People,
    Network,
    Security,
    Desktop,
    Files,
    Devices,
    Location,
    Diagnostics,
    System,
    /// Everything nothing is known about. The remainder, so always last.
    Other,
}

impl Area {
    pub const ALL: [Area; 14] = [
        Area::Spotlight,
        Area::Siri,
        Area::Photos,
        Area::ICloud,
        Area::People,
        Area::Network,
        Area::Security,
        Area::Desktop,
        Area::Files,
        Area::Devices,
        Area::Location,
        Area::Diagnostics,
        Area::System,
        Area::Other,
    ];

    pub fn name(self) -> Text {
        let (en, es) = match self {
            Area::Spotlight => ("Search", "Búsqueda"),
            Area::Siri => ("Siri and Apple Intelligence", "Siri y Apple Intelligence"),
            Area::Photos => ("Photos, Sound and Media", "Fotos, sonido y multimedia"),
            Area::ICloud => ("iCloud and Apple Account", "iCloud y cuenta de Apple"),
            Area::People => (
                "Contacts, Calls and Calendar",
                "Contactos, llamadas y calendario",
            ),
            Area::Network => ("Network", "Red"),
            Area::Security => ("Security and Privacy", "Seguridad y privacidad"),
            Area::Desktop => ("Desktop and Windows", "Escritorio y ventanas"),
            Area::Files => ("Files and Disks", "Archivos y discos"),
            Area::Devices => ("Devices", "Dispositivos"),
            Area::Location => ("Location and Find My", "Ubicación y Buscar"),
            Area::Diagnostics => ("Diagnostics", "Diagnóstico"),
            Area::System => ("System", "Sistema"),
            Area::Other => ("Other", "Otros"),
        };
        Text { en, es }
    }
}

/// What is known about one macOS process, or about a kind of extension.
#[derive(Debug)]
pub struct Known {
    /// File name of its executable, or the extension point.
    pub name: &'static str,
    pub area: Area,
    /// What it does, in one sentence.
    pub text: Text,
    /// Where that was read: pages of the system manual or public addresses.
    pub source: &'static str,
}

/// The kernel has a pid of its own and no file.
const KERNEL: (libc::pid_t, &str) = (0, "kernel_task");

/// The entry of the process `name` that runs the file at `path`.
pub fn find(pid: libc::pid_t, name: &str, path: Option<&str>) -> Option<&'static Known> {
    if !is_apples(pid, name, path) {
        return None;
    }
    entries::KNOWN.iter().find(|known| known.name == name)
}

/// Finds what each process does. Remembers what the bundles of extensions
/// declare, so each file is read once, however many processes run it.
#[derive(Default)]
pub struct Finder {
    /// The extension point by path, kept until monirust quits, also for a
    /// bundle that could not be read. Only extensions of macOS and those with
    /// a generic name get here, so there are few.
    points: HashMap<String, Option<String>>,
}

impl Finder {
    /// The entry of the process `name` that runs the file at `path` or,
    /// failing that, that of the kind of extension it is.
    pub fn find(
        &mut self,
        pid: libc::pid_t,
        name: &str,
        path: Option<&str>,
    ) -> Option<&'static Known> {
        self.find_with(pid, name, path, declared_point)
    }

    /// The extension point of the extension whose executable is at `path`.
    pub fn point(&mut self, path: &str) -> Option<&str> {
        self.point_with(path, |contents| {
            // Another program's can lead anywhere, also through a link.
            let info = contents.join("Info.plist");
            (is_protected(path) || disk::may_read(info.to_str()?))
                .then(|| declared_point(contents))
                .flatten()
        })
    }

    fn point_with(
        &mut self,
        path: &str,
        declared: impl FnOnce(&Path) -> Option<String>,
    ) -> Option<&str> {
        let contents = extension_contents(path)?;
        if !self.points.contains_key(path) {
            self.points.insert(path.to_owned(), declared(contents));
        }
        self.points.get(path)?.as_deref()
    }

    fn find_with(
        &mut self,
        pid: libc::pid_t,
        name: &str,
        path: Option<&str>,
        declared: impl FnOnce(&Path) -> Option<String>,
    ) -> Option<&'static Known> {
        if let Some(known) = find(pid, name, path) {
            return Some(known);
        }
        let path = path.filter(|path| is_apples(pid, name, Some(path)))?;
        let point = self.point_with(path, declared)?;
        extensions::KNOWN.iter().find(|known| known.name == point)
    }
}

/// `X.appex/Contents`, if the executable at `path` is that of an extension.
fn extension_contents(path: &str) -> Option<&Path> {
    let folder = Path::new(path).parent()?;
    let contents = folder.parent()?;
    (folder.ends_with("Contents/MacOS") && contents.parent()?.extension()? == "appex")
        .then_some(contents)
}

/// What the `Info.plist` in `folder` says.
pub(crate) fn declaration(folder: &Path) -> Option<plist::Dictionary> {
    // Anyone can put anything there: a pipe would wait for a writer, and a huge
    // file would fill the memory.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(folder.join("Info.plist"))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_DECLARATION {
        return None;
    }
    let mut data = Vec::new();
    // It can grow after its length was read.
    file.take(MAX_DECLARATION).read_to_end(&mut data).ok()?;
    plist::parse(&data)
}

/// The extension point that the bundle with these `contents` says it extends.
pub(crate) fn declared_point(contents: &Path) -> Option<String> {
    let info = declaration(contents)?;
    [
        ("NSExtension", "NSExtensionPointIdentifier"),
        ("EXAppExtensionAttributes", "EXExtensionPointIdentifier"),
    ]
    .iter()
    .find_map(|(dictionary, key)| info.dictionary(dictionary)?.string(key))
}

/// Whether macOS protects the file at `path`, so that `name` can only be
/// Apple's. A process whose path is not known could be anyone's.
pub fn is_apples(pid: libc::pid_t, name: &str, path: Option<&str>) -> bool {
    match path {
        Some(path) => is_protected(path),
        None => (pid, name) == KERNEL,
    }
}

fn is_protected(path: &str) -> bool {
    // The rest of the disk is also reachable from under `/System/`.
    crate::group::is_system_path(path) && !path.starts_with("/System/Volumes/Data/")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Characters that fit in a tooltip without reading as a paragraph.
    const LONGEST: usize = 110;

    fn is_manual_page(source: &str) -> bool {
        source
            .strip_suffix(')')
            .and_then(|page| page.rsplit_once('('))
            .is_some_and(|(name, section)| !name.is_empty() && matches!(section, "1" | "8"))
    }

    #[test]
    fn every_entry_is_complete() {
        let mut names = HashSet::new();
        for known in entries::KNOWN.iter().chain(extensions::KNOWN) {
            let name = known.name;
            assert!(!name.is_empty() && !name.contains('/'), "{name}");
            assert!(names.insert(name), "{name} is there twice");
            assert_ne!(known.area, Area::Other, "{name} has no area");
            assert_ne!(known.text.en, known.text.es, "{name}");
            for text in [known.text.en, known.text.es] {
                let length = text.chars().count();
                assert!((10..=LONGEST).contains(&length), "{name}: {length}");
                assert!(text.ends_with('.'), "{name}: {text}");
                assert!(!text.contains(". "), "{name} has two sentences: {text}");
                assert!(text.starts_with(char::is_uppercase), "{name}: {text}");
                assert_eq!(text, text.trim(), "{name}");
                assert!(!text.contains("  "), "{name}: {text}");
            }
            assert!(!known.source.is_empty(), "{name} has no source");
            for source in known.source.split(", ") {
                assert!(
                    is_manual_page(source) || source.starts_with("https://"),
                    "{name}: {source}"
                );
            }
        }
    }

    #[test]
    fn areas_have_different_names_and_all_have_entries() {
        for lang in [|text: Text| text.en, |text: Text| text.es] {
            let names: HashSet<_> = Area::ALL.iter().map(|area| lang(area.name())).collect();
            assert_eq!(names.len(), Area::ALL.len());
        }
        for area in Area::ALL {
            let used = entries::KNOWN.iter().any(|known| known.area == area);
            assert_eq!(used, area != Area::Other, "{area:?}");
        }
    }

    #[test]
    fn only_apples_own_files_are_explained() {
        let at = |path| find(50, "securityd", Some(path)).map(|known| known.name);
        assert_eq!(at("/usr/sbin/securityd"), Some("securityd"));
        for path in [
            "/usr/local/bin/securityd",
            "/Users/me/securityd",
            "/Library/PrivilegedHelperTools/securityd",
            "/System/Volumes/Data/Users/me/securityd",
        ] {
            assert_eq!(at(path), None, "{path}");
        }
        // Names are compared whole.
        assert!(find(50, "securityd2", Some("/usr/sbin/securityd2")).is_none());
        // Without a path the name proves nothing, except for the kernel.
        assert!(find(50, "securityd", None).is_none());
        assert!(find(50, "kernel_task", None).is_none());
        assert!(find(0, "kernel_task", None).is_some());
    }

    const PANEL: &str = "/System/Library/ExtensionKit/Extensions/Lamps.appex/Contents/MacOS/Lamps";

    #[test]
    fn an_extension_without_an_entry_gets_what_its_kind_does() {
        let of = |point: &str| {
            Finder::default()
                .find_with(50, "Lamps", Some(PANEL), |contents| {
                    assert!(contents.ends_with("Lamps.appex/Contents"));
                    Some(point.to_owned())
                })
                .map(|known| known.area)
        };
        assert_eq!(of("com.apple.Settings.extension.ui"), Some(Area::System));
        assert_eq!(of("com.apple.widgetkit-extension"), Some(Area::Desktop));
        // Points are compared whole too.
        assert_eq!(of("com.apple.widgetkit-extension.lamps"), None);
        assert_eq!(of("com.apple.lamps"), None);
    }

    #[test]
    fn the_bundle_of_an_extension_is_read_once() {
        for point in [Some("com.apple.wallpaper"), Some("com.apple.lamps"), None] {
            let mut finder = Finder::default();
            let mut reads = 0;
            for pid in 50..53 {
                finder.find_with(pid, "Lamps", Some(PANEL), |_| {
                    reads += 1;
                    point.map(str::to_owned)
                });
            }
            assert_eq!(reads, 1, "{point:?}");
        }
    }

    #[test]
    fn a_name_and_an_explanation_share_one_read() {
        let mut finder = Finder::default();
        let declared = |_: &Path| Some("com.apple.wallpaper".to_owned());
        assert_eq!(
            finder.point_with(PANEL, declared),
            Some("com.apple.wallpaper")
        );
        let known = finder.find_with(50, "Lamps", Some(PANEL), |_| panic!("read twice"));
        assert_eq!(known.map(|known| known.area), Some(Area::Desktop));
    }

    const SHARE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
        <key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key>
        <string>com.apple.share-services</string></dict></dict></plist>"#;

    /// An invented extension of another program, removed when dropped.
    struct Bundle(std::path::PathBuf);

    impl Bundle {
        fn new(name: &str) -> Self {
            let folder = format!("monirust-{name}-{}", std::process::id());
            let bundle = Self(std::env::temp_dir().join(folder));
            std::fs::create_dir_all(bundle.contents()).unwrap();
            bundle
        }

        fn contents(&self) -> std::path::PathBuf {
            self.0.join("A.appex/Contents")
        }

        fn declaration(&self) -> std::path::PathBuf {
            self.contents().join("Info.plist")
        }

        fn point(&self) -> Option<String> {
            let path = self.contents().join("MacOS/Extension");
            let mut finder = Finder::default();
            finder.point(path.to_str().unwrap()).map(str::to_owned)
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// What the bundle declares is a link out of the startup disk, to a file
    /// that can be read there without asking anyone: this program's own.
    #[test]
    fn an_extension_that_leads_out_of_the_startup_disk_is_not_read() {
        use std::os::fd::AsRawFd;
        let bundle = Bundle::new("link");
        std::fs::write(bundle.declaration(), SHARE).unwrap();
        assert_eq!(bundle.point().as_deref(), Some("com.apple.share-services"));
        let open = std::fs::File::open(bundle.declaration()).unwrap();
        std::fs::remove_file(bundle.declaration()).unwrap();
        let elsewhere = format!("/dev/fd/{}", open.as_raw_fd());
        std::os::unix::fs::symlink(elsewhere, bundle.declaration()).unwrap();
        assert_eq!(bundle.point(), None);
    }

    #[test]
    fn a_pipe_in_place_of_a_declaration_does_not_block() {
        let bundle = Bundle::new("pipe");
        let path = bundle.declaration();
        let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a C string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, answer) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| send.send(bundle.point()));
            let answer = answer.recv_timeout(std::time::Duration::from_secs(10));
            // A blocked reader goes on once someone opens the other end.
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path);
            assert_eq!(answer, Ok(None));
        });
    }

    #[test]
    fn a_huge_declaration_is_not_read() {
        let bundle = Bundle::new("huge");
        let room = MAX_DECLARATION as usize - SHARE.len();
        std::fs::write(bundle.declaration(), SHARE.to_owned() + &" ".repeat(room)).unwrap();
        assert!(bundle.point().is_some());
        std::fs::write(
            bundle.declaration(),
            SHARE.to_owned() + &" ".repeat(room + 1),
        )
        .unwrap();
        assert_eq!(bundle.point(), None);
    }

    #[test]
    fn only_apples_own_extensions_without_an_entry_are_read() {
        for (name, path) in [
            // Another program's.
            (
                "Lamps",
                "/Applications/Lamps.app/Contents/PlugIns/Lamps.appex/Contents/MacOS/Lamps",
            ),
            (
                "Lamps",
                "/System/Volumes/Data/Lamps.appex/Contents/MacOS/Lamps",
            ),
            // Not an extension.
            (
                "Lamps",
                "/System/Library/CoreServices/Lamps.app/Contents/MacOS/Lamps",
            ),
            ("lampd", "/usr/libexec/lampd"),
            // An entry says more than the kind.
            (
                "chronod",
                "/System/Library/Chrono.appex/Contents/MacOS/chronod",
            ),
        ] {
            Finder::default().find_with(50, name, Some(path), |_| panic!("{path} was read"));
        }
        Finder::default().find_with(50, "Lamps", None, |_| panic!("no path"));
    }

    #[test]
    fn the_extensions_of_this_mac_can_be_read() {
        let panels = std::fs::read_dir("/System/Library/ExtensionKit/Extensions")
            .unwrap()
            .flatten()
            .filter(|bundle| {
                declared_point(&bundle.path().join("Contents")).as_deref()
                    == Some("com.apple.Settings.extension.ui")
            })
            .count();
        assert!(panels > 0);
    }
}
