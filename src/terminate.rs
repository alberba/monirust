//! Quitting processes: what may be quit, and asking a regular app the way its
//! Quit menu item does.
//!
//! Both the window and the command line use these rules, so a polite quit lets
//! an app run its own Quit path (asking to save documents) instead of dying
//! on a raw signal.

use std::collections::HashSet;

use libc::pid_t;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};

use crate::group::Kind;
use crate::reopen::same_bundle;
use crate::sys::{self, Identity, ShortInfo, SignalError};

fn regular_app(pid: pid_t, identity: Identity) -> Option<Retained<NSRunningApplication>> {
    if sys::identity(pid) != Some(identity) {
        return None;
    }
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
}

/// Whether `pid` is still the process `identity` names and is a regular app.
pub fn is_regular_app(pid: pid_t, identity: Identity) -> bool {
    regular_app(pid, identity).is_some()
}

/// Whether `pid` is the main process of the app in `bundle`, as macOS sees it.
pub fn is_main_process(pid: pid_t, bundle: &str) -> bool {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .is_some_and(|app| is_from(&app, bundle))
}

fn is_from(app: &NSRunningApplication, bundle: &str) -> bool {
    app.bundleURL()
        .and_then(|url| url.path())
        .is_some_and(|path| same_bundle(&path.to_string(), bundle))
}

/// The unique ids of the processes the app in `bundle` is open in.
pub fn open_copies(bundle: &str) -> Vec<u64> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| is_from(app, bundle))
        .filter_map(|app| sys::identity(app.processIdentifier()))
        .map(|identity| identity.unique_id)
        .collect()
}

/// Sends a regular app the same quit request as its Quit menu item, so it
/// can ask to save documents. `false` if the process is not such an app.
pub fn ask_app_to_quit(pid: pid_t, identity: Identity) -> bool {
    regular_app(pid, identity).is_some_and(|app| app.terminate())
}

/// Why a process may not be quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    OtherUser,
    Denied,
    MacOsGroup,
    SelfProcess,
    Ancestor,
    BarePidWithoutDryRun,
}

impl Refusal {
    pub fn id(self) -> &'static str {
        match self {
            Refusal::OtherUser => "other_user",
            Refusal::Denied => "denied",
            Refusal::MacOsGroup => "macos_group",
            Refusal::SelfProcess => "self_process",
            Refusal::Ancestor => "ancestor",
            Refusal::BarePidWithoutDryRun => "bare_pid_requires_dry_run",
        }
    }

    /// Exit code of the command line.
    pub fn exit_code(self) -> i32 {
        match self {
            Refusal::OtherUser => 4,
            Refusal::Denied => 1,
            Refusal::MacOsGroup => 5,
            Refusal::SelfProcess => 6,
            Refusal::Ancestor => 7,
            Refusal::BarePidWithoutDryRun => 3,
        }
    }

    /// What the command line prints.
    pub fn message(self, pid: pid_t) -> String {
        match self {
            Refusal::OtherUser => {
                format!("PID {pid} belongs to another user")
            }
            Refusal::Denied => {
                format!("the system denied permission to signal PID {pid}")
            }
            Refusal::MacOsGroup => {
                format!("PID {pid} belongs to the macOS group")
            }
            Refusal::SelfProcess => {
                format!("PID {pid} is monirust-cli itself")
            }
            Refusal::Ancestor => {
                format!("PID {pid} is an ancestor of monirust-cli")
            }
            Refusal::BarePidWithoutDryRun => format!(
                "bare PID {pid} is accepted only with --dry-run; use the token from --json output"
            ),
        }
    }
}

/// The facts about a process that the refusal rules need.
pub struct Subject {
    pub pid: pid_t,
    pub uid: u32,
    pub group_kind: Kind,
}

/// Who is asking: this program itself, its user and its ancestors.
pub struct Safety {
    pub uid: u32,
    pub pid: pid_t,
    pub ancestors: HashSet<pid_t>,
}

impl Safety {
    pub fn current() -> Self {
        let pid = std::process::id() as pid_t;
        let mut ancestors = HashSet::new();
        let mut next = sys::short_info(pid).map_or(0, |info| info.ppid);
        while next > 1 && ancestors.insert(next) {
            next = sys::short_info(next).map_or(0, |info| info.ppid);
        }
        Safety {
            uid: sys::current_uid(),
            pid,
            ancestors,
        }
    }
}

/// Returns why `subject` may not be signalled, in precedence order.
pub fn refusal(subject: &Subject, safety: &Safety) -> Option<Refusal> {
    if subject.pid == safety.pid {
        Some(Refusal::SelfProcess)
    } else if safety.ancestors.contains(&subject.pid) {
        Some(Refusal::Ancestor)
    } else if subject.pid <= 1 || subject.group_kind == Kind::System {
        Some(Refusal::MacOsGroup)
    } else if subject.uid != safety.uid {
        Some(Refusal::OtherUser)
    } else {
        None
    }
}

/// Why a whole group with these `members` may not be quit.
pub fn group_refusal(members: &[pid_t], safety: &Safety) -> Option<Refusal> {
    if members.contains(&safety.pid) {
        Some(Refusal::SelfProcess)
    } else if members.iter().any(|pid| safety.ancestors.contains(pid)) {
        Some(Refusal::Ancestor)
    } else {
        None
    }
}

/// Why a process cannot be quit now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// It is no longer the process `expected` names.
    Changed,
    Refused(Refusal),
    /// It has exited already; only its parent can clear it.
    Zombie,
}

/// Every rule a process must pass right before it is quit.
pub fn check(
    pid: pid_t,
    expected: Identity,
    info: &ShortInfo,
    group_kind: Kind,
    safety: &Safety,
) -> Result<(), Blocked> {
    if sys::identity(pid) != Some(expected) {
        return Err(Blocked::Changed);
    }
    let subject = Subject {
        pid,
        uid: info.uid,
        group_kind,
    };
    if let Some(refusal) = refusal(&subject, safety) {
        return Err(Blocked::Refused(refusal));
    }
    if info.zombie {
        return Err(Blocked::Zombie);
    }
    Ok(())
}

/// How a process was told to quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// Asked as an app; it can refuse or ask about unsaved changes.
    Asked,
    /// Left alone, to follow the app beside it that was asked.
    Follows,
    Signalled(Result<(), SignalError>),
}

/// Quits processes that passed [`check`] and belong together, with one answer
/// for each. Regular apps are asked first; if one takes it, its helpers follow
/// and none gets a raw signal.
pub fn quit_together(targets: &[(pid_t, Identity)], force: bool) -> Vec<Sent> {
    let asked: Vec<bool> = targets
        .iter()
        .map(|&(pid, identity)| !force && ask_app_to_quit(pid, identity))
        .collect();
    let any_asked = asked.contains(&true);
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    targets
        .iter()
        .zip(asked)
        .map(|(&(pid, identity), asked)| match (asked, any_asked) {
            (true, _) => Sent::Asked,
            (false, true) => Sent::Follows,
            (false, false) => Sent::Signalled(sys::signal(pid, identity, signal)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn safety() -> Safety {
        Safety {
            uid: 501,
            pid: 100,
            ancestors: HashSet::from([200, 300]),
        }
    }

    fn subject(pid: pid_t, uid: u32, group_kind: Kind) -> Subject {
        Subject {
            pid,
            uid,
            group_kind,
        }
    }

    #[test]
    fn refuses_every_forbidden_target() {
        let safety = safety();
        assert_eq!(
            refusal(&subject(100, 501, Kind::Other), &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(
            refusal(&subject(200, 501, Kind::Other), &safety),
            Some(Refusal::Ancestor)
        );
        assert_eq!(
            refusal(&subject(300, 501, Kind::App), &safety),
            Some(Refusal::Ancestor)
        );
        assert_eq!(
            refusal(&subject(400, 501, Kind::System), &safety),
            Some(Refusal::MacOsGroup)
        );
        assert_eq!(
            refusal(&subject(1, 0, Kind::Other), &safety),
            Some(Refusal::MacOsGroup)
        );
        assert_eq!(
            refusal(&subject(500, 0, Kind::Other), &safety),
            Some(Refusal::OtherUser)
        );
        // A root process in the macOS group is refused as the macOS group.
        assert_eq!(
            refusal(&subject(406, 0, Kind::System), &safety),
            Some(Refusal::MacOsGroup)
        );
        // This user's ordinary app and standalone processes are allowed.
        assert_eq!(refusal(&subject(600, 501, Kind::App), &safety), None);
        assert_eq!(refusal(&subject(601, 501, Kind::Other), &safety), None);
    }

    #[test]
    fn refusal_exit_codes_are_distinct() {
        let codes = [
            Refusal::BarePidWithoutDryRun.exit_code(),
            Refusal::OtherUser.exit_code(),
            Refusal::MacOsGroup.exit_code(),
            Refusal::SelfProcess.exit_code(),
            Refusal::Ancestor.exit_code(),
            Refusal::Denied.exit_code(),
        ];
        assert_eq!(codes, [3, 4, 5, 6, 7, 1]);
        let unique: HashSet<_> = codes.into_iter().collect();
        assert_eq!(unique.len(), codes.len());
        for refusal in [
            Refusal::BarePidWithoutDryRun,
            Refusal::OtherUser,
            Refusal::MacOsGroup,
            Refusal::SelfProcess,
            Refusal::Ancestor,
            Refusal::Denied,
        ] {
            assert!(!refusal.id().is_empty());
            assert!(refusal.message(42).contains("42"));
        }
    }

    #[test]
    fn groups_containing_self_or_ancestors_are_refused() {
        let safety = safety();
        assert_eq!(
            group_refusal(&[10, 100], &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(group_refusal(&[10, 200], &safety), Some(Refusal::Ancestor));
        assert_eq!(
            group_refusal(&[200, 100], &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(group_refusal(&[10, 11], &safety), None);
    }

    #[test]
    fn a_process_that_is_not_the_one_listed_is_not_quit() {
        let pid = sys::short_info(std::process::id() as pid_t)
            .map(|info| info.ppid)
            .expect("has a parent");
        let identity = sys::identity(pid).expect("the parent is running");
        let info = sys::short_info(pid).expect("the parent is running");
        let nobody = Safety {
            uid: info.uid,
            pid: 0,
            ancestors: HashSet::new(),
        };
        let check = |identity| check(pid, identity, &info, Kind::Other, &nobody);
        assert_eq!(check(identity), Ok(()));
        let later = Identity {
            version: identity.version.wrapping_add(1),
            ..identity
        };
        assert_eq!(check(later), Err(Blocked::Changed));
        let other = Identity {
            unique_id: identity.unique_id.wrapping_add(1),
            ..identity
        };
        assert_eq!(check(other), Err(Blocked::Changed));
    }
}
