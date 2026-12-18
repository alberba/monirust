//! Rules for flagging unusual processes and apps for cleanup.
//!
//! A standalone process belongs neither to an app nor to macOS. An app is
//! suspicious when it is unsigned, signed ad hoc, or runs from a temporary
//! folder, a Downloads folder or a hidden directory.

use crate::group::Kind;
use crate::signature::Signature;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The process belongs neither to an app nor to macOS.
    OutsideAppOrSystem,
    /// The app is not signed at all.
    Unsigned,
    /// The app is signed ad hoc, without an Apple-issued certificate.
    AdHoc,
    /// The app runs from a temporary directory.
    TemporaryDirectory,
    /// The app runs from a Downloads directory.
    DownloadsDirectory,
    /// The app runs from a hidden directory.
    HiddenDirectory,
}

impl Reason {
    /// Stable identifier used by the command line's JSON output.
    pub fn id(self) -> &'static str {
        match self {
            Reason::OutsideAppOrSystem => "not_in_app_or_macos",
            Reason::Unsigned => "unsigned",
            Reason::AdHoc => "ad_hoc",
            Reason::TemporaryDirectory => "temporary_directory",
            Reason::DownloadsDirectory => "downloads_directory",
            Reason::HiddenDirectory => "hidden_directory",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Reason::OutsideAppOrSystem => "belongs neither to an app nor to macOS",
            Reason::Unsigned => "app is not code signed",
            Reason::AdHoc => "app is signed ad hoc",
            Reason::TemporaryDirectory => "runs from a temporary directory",
            Reason::DownloadsDirectory => "runs from a Downloads directory",
            Reason::HiddenDirectory => "runs from a hidden directory",
        }
    }
}

/// Reasons a process in a group of `kind` is unknown.
pub fn process_reasons(kind: Kind) -> Vec<Reason> {
    match kind {
        Kind::Other => vec![Reason::OutsideAppOrSystem],
        Kind::App | Kind::System => Vec::new(),
    }
}

/// Reasons an application bundle is flagged as unknown.
pub fn app_reasons(bundle: &str, signature: &Signature) -> Vec<Reason> {
    let mut reasons = Vec::new();
    match signature {
        Signature::Unsigned => reasons.push(Reason::Unsigned),
        Signature::AdHoc => reasons.push(Reason::AdHoc),
        Signature::Apple | Signature::DeveloperId { .. } | Signature::AppStore { .. } => {}
    }
    if is_temporary(bundle) {
        reasons.push(Reason::TemporaryDirectory);
    }
    if is_downloads(bundle) {
        reasons.push(Reason::DownloadsDirectory);
    }
    if is_hidden(bundle) {
        reasons.push(Reason::HiddenDirectory);
    }
    reasons
}

const TEMPORARY_PREFIXES: [&str; 6] = [
    "/tmp/",
    "/private/tmp/",
    "/var/tmp/",
    "/private/var/tmp/",
    "/var/folders/",
    "/private/var/folders/",
];

fn is_temporary(path: &str) -> bool {
    TEMPORARY_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

fn is_downloads(path: &str) -> bool {
    path.split('/').any(|part| part == "Downloads")
}

fn is_hidden(path: &str) -> bool {
    path.split('/')
        .any(|part| part.len() > 1 && part.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn developer_id() -> Signature {
        Signature::DeveloperId {
            name: "Example Developer".to_owned(),
            team: "ABCDE12345".to_owned(),
        }
    }

    #[test]
    fn ordinary_apps_are_not_flagged() {
        assert!(app_reasons("/Applications/Brave Browser.app", &developer_id()).is_empty());
        assert!(
            app_reasons(
                "/Applications/Notes.app",
                &Signature::AppStore {
                    name: Some("Apple".to_owned()),
                    team: "K36BKF7T3D".to_owned(),
                }
            )
            .is_empty()
        );
        assert!(app_reasons("/System/Applications/Calculator.app", &Signature::Apple).is_empty());
    }

    #[test]
    fn signature_rules_flag_only_unsigned_and_ad_hoc() {
        assert_eq!(
            app_reasons("/Applications/Local.app", &Signature::Unsigned),
            [Reason::Unsigned]
        );
        assert_eq!(
            app_reasons("/Applications/Built.app", &Signature::AdHoc),
            [Reason::AdHoc]
        );
        assert!(app_reasons("/Applications/Dev.app", &developer_id()).is_empty());
        assert!(app_reasons("/Applications/Apple.app", &Signature::Apple).is_empty());
    }

    #[test]
    fn unusual_locations_are_flagged() {
        for path in [
            "/tmp/Scratch.app",
            "/private/tmp/Scratch.app",
            "/private/var/folders/ab/cd/T/Scratch.app",
            "/var/folders/ab/cd/T/Scratch.app",
        ] {
            assert!(
                app_reasons(path, &developer_id()).contains(&Reason::TemporaryDirectory),
                "{path} should be temporary"
            );
        }
        for path in [
            "/Users/alice/Downloads/Test.app",
            "/Volumes/Backup/Downloads/Test.app",
        ] {
            assert!(
                app_reasons(path, &developer_id()).contains(&Reason::DownloadsDirectory),
                "{path} should be in Downloads"
            );
        }
        for path in [
            "/Users/alice/.local/Test.app",
            "/Applications/.hidden/Test.app",
            "/Users/alice/.trash/Test.app",
        ] {
            assert!(
                app_reasons(path, &developer_id()).contains(&Reason::HiddenDirectory),
                "{path} should be hidden"
            );
        }
        assert!(app_reasons("/Users/alice/Downloads/app.app", &developer_id()).len() == 1);
        assert!(
            app_reasons("/Applications/Downloads/not-system.app", &developer_id())
                .contains(&Reason::DownloadsDirectory)
        );
    }

    #[test]
    fn reasons_combine_without_duplicates() {
        let reasons = app_reasons(
            "/Users/alice/Downloads/.build/Test.app",
            &Signature::Unsigned,
        );
        assert_eq!(
            reasons,
            [
                Reason::Unsigned,
                Reason::DownloadsDirectory,
                Reason::HiddenDirectory
            ]
        );
        let reasons = app_reasons("/tmp/Test.app", &Signature::AdHoc);
        assert_eq!(reasons, [Reason::AdHoc, Reason::TemporaryDirectory]);
    }

    #[test]
    fn only_standalone_processes_are_flagged() {
        assert_eq!(process_reasons(Kind::Other), [Reason::OutsideAppOrSystem]);
        assert!(process_reasons(Kind::App).is_empty());
        assert!(process_reasons(Kind::System).is_empty());
    }

    #[test]
    fn reason_ids_are_stable() {
        assert_eq!(Reason::OutsideAppOrSystem.id(), "not_in_app_or_macos");
        assert_eq!(Reason::Unsigned.id(), "unsigned");
        assert_eq!(Reason::AdHoc.id(), "ad_hoc");
        assert_eq!(Reason::TemporaryDirectory.id(), "temporary_directory");
        assert_eq!(Reason::DownloadsDirectory.id(), "downloads_directory");
        assert_eq!(Reason::HiddenDirectory.id(), "hidden_directory");
        assert!(!Reason::Unsigned.description().is_empty());
    }
}
