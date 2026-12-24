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
use std::path::Path;

use crate::lang::Text;
use crate::plist;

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
    /// By path, kept until monirust quits, also for a bundle that could not be
    /// read. Only files macOS protects get here, so there are few.
    extensions: HashMap<String, Option<&'static Known>>,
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
        let contents = extension_contents(path)?;
        if let Some(&known) = self.extensions.get(path) {
            return known;
        }
        let known = declared(contents).and_then(|point| {
            extensions::KNOWN
                .iter()
                .find(|known| known.name == point.as_str())
        });
        self.extensions.insert(path.to_owned(), known);
        known
    }
}

/// `X.appex/Contents`, if the executable at `path` is that of an extension.
pub(crate) fn extension_contents(path: &str) -> Option<&Path> {
    let folder = Path::new(path).parent()?;
    let contents = folder.parent()?;
    (folder.ends_with("Contents/MacOS") && contents.parent()?.extension()? == "appex")
        .then_some(contents)
}

/// The extension point that the bundle with these `contents` says it extends.
pub(crate) fn declared_point(contents: &Path) -> Option<String> {
    let info = plist::parse(&std::fs::read(contents.join("Info.plist")).ok()?)?;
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
        // The rest of the disk is also reachable from under `/System/`.
        Some(path) => {
            crate::group::is_system_path(path) && !path.starts_with("/System/Volumes/Data/")
        }
        None => (pid, name) == KERNEL,
    }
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
