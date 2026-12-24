//! Rules for flagging unusual processes and apps for cleanup.
//!
//! A standalone process belongs neither to an app nor to macOS. An app is
//! suspicious when it is unsigned, signed ad hoc, or runs from a temporary
//! folder, a Downloads folder or a hidden directory. One whose signature could
//! not be read is listed too: that is not the same as a good one.

use libc::pid_t;

use crate::group::Kind;
use crate::lang::Text;
use crate::monitor::{Monitor, Needs, TrackedGroup};
use crate::signature::Signature;
use crate::sys::{self, Identity};
use crate::texts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The process belongs neither to an app nor to macOS.
    OutsideAppOrSystem,
    /// The app is not signed at all.
    Unsigned,
    /// The app is signed ad hoc, without an Apple-issued certificate.
    AdHoc,
    /// Its signature could not be read, so nothing is known of it.
    SignatureNotChecked,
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
            Reason::SignatureNotChecked => "signature_not_checked",
            Reason::TemporaryDirectory => "temporary_directory",
            Reason::DownloadsDirectory => "downloads_directory",
            Reason::HiddenDirectory => "hidden_directory",
        }
    }

    /// Written once for the command line, which is always in English, and
    /// the window.
    pub fn text(self) -> Text {
        match self {
            Reason::OutsideAppOrSystem => texts::UNKNOWN_OUTSIDE,
            Reason::Unsigned => texts::UNKNOWN_UNSIGNED,
            Reason::AdHoc => texts::UNKNOWN_AD_HOC,
            Reason::SignatureNotChecked => texts::UNKNOWN_NOT_CHECKED,
            Reason::TemporaryDirectory => texts::UNKNOWN_TEMPORARY,
            Reason::DownloadsDirectory => texts::UNKNOWN_DOWNLOADS,
            Reason::HiddenDirectory => texts::UNKNOWN_HIDDEN,
        }
    }

    /// The same for a person who does not know what a signature is.
    pub fn plain(self) -> Text {
        match self {
            Reason::OutsideAppOrSystem => texts::NOT_IN_AN_APP,
            Reason::Unsigned => texts::WARN_UNSIGNED,
            Reason::AdHoc => texts::WARN_AD_HOC,
            Reason::SignatureNotChecked => texts::WARN_NOT_CHECKED,
            Reason::TemporaryDirectory => texts::WARN_TEMPORARY,
            Reason::DownloadsDirectory => texts::WARN_DOWNLOADS,
            Reason::HiddenDirectory => texts::WARN_HIDDEN,
        }
    }

    pub fn description(self) -> &'static str {
        self.text().en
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
    let mut reasons = signature_reasons(signature);
    reasons.extend(location_reasons(bundle));
    reasons
}

/// The same when its signature was not read. Its location goes first, as it says
/// more. What macOS keeps on a volume of its own, such as Safari, is not
/// suspicious for being unread.
pub fn unread_reasons(path: &str) -> Vec<Reason> {
    let mut reasons = location_reasons(path);
    if !is_macos_own(path) {
        reasons.push(Reason::SignatureNotChecked);
    }
    reasons
}

/// Only the exact spelling the kernel gives: in a launch item anyone can write
/// the path, and the disk takes many others for the same place.
fn is_macos_own(path: &str) -> bool {
    path.starts_with("/System/Volumes/Preboot/Cryptexes/")
        && !path.split('/').any(|name| name == "..")
}

fn signature_reasons(signature: &Signature) -> Vec<Reason> {
    match signature {
        Signature::Unsigned => vec![Reason::Unsigned],
        Signature::AdHoc => vec![Reason::AdHoc],
        Signature::Apple | Signature::DeveloperId { .. } | Signature::AppStore { .. } => Vec::new(),
    }
}

/// The reasons that need only the path.
pub fn location_reasons(bundle: &str) -> Vec<Reason> {
    let mut reasons = Vec::new();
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

/// One process of a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub pid: pid_t,
    pub identity: Identity,
    /// File name of the executable.
    pub name: String,
    /// What the window calls it.
    pub display_name: String,
    /// Unix nanoseconds.
    pub start_ns: Option<u64>,
    pub memory: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessFinding {
    pub process: Member,
    pub path: Option<String>,
    pub group: String,
    pub reasons: Vec<Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppFinding {
    pub name: String,
    pub bundle: String,
    /// `None` when it was not read.
    pub signature: Option<Signature>,
    pub memory: Option<u64>,
    pub reasons: Vec<Reason>,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    Process(ProcessFinding),
    App(AppFinding),
}

/// The figures [`find`] needs sampled.
pub const NEEDS: Needs = Needs {
    memory: true,
    ..Needs::NONE
};

/// Every unknown process, by pid, and then every suspicious app, by name.
/// `signature` reads an app's; an app whose signature it does not give is
/// listed as not checked.
pub fn find(
    monitor: &Monitor,
    mut signature: impl FnMut(&str, &TrackedGroup) -> Option<Signature>,
) -> Vec<Finding> {
    let member = |pid: pid_t| {
        let process = monitor.process(pid)?;
        Some(Member {
            pid,
            identity: process.identity,
            name: process.name.clone(),
            display_name: process.display_name().to_owned(),
            start_ns: sys::short_info(pid).and_then(|info| info.start_ns),
            memory: process.memory,
        })
    };
    let mut processes = Vec::new();
    let mut apps = Vec::new();
    for group in monitor.groups() {
        let Some(bundle) = group.key.bundle().filter(|_| group.kind() == Kind::App) else {
            let reasons = process_reasons(group.kind());
            if !reasons.is_empty() {
                processes.extend(group.members.iter().filter_map(|&pid| {
                    Some(ProcessFinding {
                        process: member(pid)?,
                        path: monitor.process(pid)?.path.clone(),
                        group: group.name.to_string(),
                        reasons: reasons.clone(),
                    })
                }));
            }
            continue;
        };
        let signature = signature(bundle, group);
        let reasons = match &signature {
            Some(signature) => app_reasons(bundle, signature),
            None => unread_reasons(bundle),
        };
        if reasons.is_empty() {
            continue;
        }
        let mut pids = group.members.clone();
        pids.sort_unstable();
        apps.push(AppFinding {
            name: group.name.to_string(),
            bundle: bundle.to_owned(),
            signature,
            memory: group.readable_memory(),
            reasons,
            members: pids.into_iter().filter_map(member).collect(),
        });
    }
    processes.sort_by_key(|finding| finding.process.pid);
    apps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.bundle.cmp(&b.bundle)));
    let processes = processes.into_iter().map(Finding::Process);
    processes
        .chain(apps.into_iter().map(Finding::App))
        .collect()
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
    fn an_unread_signature_is_a_reason_except_for_what_is_macos_own() {
        assert_eq!(
            unread_reasons("/Applications/Sealed.app"),
            [Reason::SignatureNotChecked]
        );
        assert_eq!(
            unread_reasons("/Users/alice/Downloads/Sealed.app"),
            [Reason::DownloadsDirectory, Reason::SignatureNotChecked]
        );
        let own = "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Browser.app";
        assert!(unread_reasons(own).is_empty());
        for path in [
            "/System/Volumes/Data/opt/tool",
            "/System/volumes/data/opt/tool",
            "/System//Volumes/Data/opt/tool",
            "/System/./Volumes/Data/opt/tool",
            "/System/Volume\u{17f}/Data/opt/tool",
            "/System/Volumes/Preboot/Cryptexes/../../Data/opt/tool",
            "/System/Volumes/Preboot/other/tool",
            "/System/Library/../../opt/tool",
        ] {
            assert!(
                unread_reasons(path).contains(&Reason::SignatureNotChecked),
                "{path}"
            );
        }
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
        assert_eq!(Reason::SignatureNotChecked.id(), "signature_not_checked");
        assert_eq!(Reason::TemporaryDirectory.id(), "temporary_directory");
        assert_eq!(Reason::DownloadsDirectory.id(), "downloads_directory");
        assert_eq!(Reason::HiddenDirectory.id(), "hidden_directory");
        assert!(!Reason::Unsigned.description().is_empty());
    }
}
