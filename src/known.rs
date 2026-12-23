//! What macOS's own processes are for: the area each belongs to and a
//! sentence that explains it.
//!
//! Only processes that run a file macOS protects are explained, so another
//! program with a system name gets nothing. An unknown one belongs to
//! [`Area::Other`]: its area is never worked out from its name.

mod entries;

use crate::lang::Text;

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
    /// Everything without an entry.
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

/// What is known about one macOS process.
#[derive(Debug)]
pub struct Known {
    /// File name of its executable.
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
        for known in entries::KNOWN {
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
}
