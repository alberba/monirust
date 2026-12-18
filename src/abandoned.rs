//! Processes left behind by apps that have quit.
//!
//! [`is_abandoned`] is the whole decision, as a pure function over plain
//! evidence ([`Check`]), so every condition can be tested on its own. The
//! system reads live in [`crate::sys`]; [`recheck`] joins them for a
//! confirmation sheet.
//!
//! The "Never mark as abandoned" choices are stored in `NSUserDefaults` as
//! arrays of `[executable path, arguments…]`, so they survive restarts.

use std::collections::HashSet;

use libc::pid_t;
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

use crate::format;
use crate::sys::{self, Identity, SignalError};

/// What one of stdin, stdout or stderr is connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorKind {
    Pipe,
    Socket,
    File,
    Terminal,
    Null,
    Missing,
    Other,
}

/// The kind of descriptor and, for pipes and sockets, whether the other end
/// has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Descriptor {
    pub kind: DescriptorKind,
    /// True when the other end of a pipe or socket is closed.
    pub peer_closed: bool,
}

impl Descriptor {
    pub const fn pipe(peer_closed: bool) -> Self {
        Descriptor {
            kind: DescriptorKind::Pipe,
            peer_closed,
        }
    }

    pub const fn socket(peer_closed: bool) -> Self {
        Descriptor {
            kind: DescriptorKind::Socket,
            peer_closed,
        }
    }

    pub const fn other(kind: DescriptorKind) -> Self {
        Descriptor {
            kind,
            peer_closed: false,
        }
    }

    /// A pipe or socket whose other end is closed.
    pub const fn is_disconnected(self) -> bool {
        matches!(self.kind, DescriptorKind::Pipe | DescriptorKind::Socket) && self.peer_closed
    }
}

/// Everything [`is_abandoned`] looks at, as plain data.
#[derive(Debug, Clone, Copy)]
pub struct Check<'a> {
    /// The process owner and the user running monirust.
    pub uid: u32,
    pub current_uid: u32,
    /// The `__CFBundleIdentifier` in its environment, if any.
    pub bundle_id: Option<&'a str>,
    pub ppid: pid_t,
    /// Whether another living process is still responsible for it.
    pub responsible_alive: bool,
    /// stdin, stdout, stderr.
    pub stdio: [Descriptor; 3],
}

/// A process is abandoned when all of these hold:
/// - it belongs to the current user;
/// - its environment names an app bundle;
/// - its parent is launchd and its responsible process is gone;
/// - stdin, stdout and stderr are all pipes or sockets whose other end is
///   closed.
pub fn is_abandoned(check: &Check<'_>) -> bool {
    check.uid == check.current_uid
        && check.bundle_id.is_some_and(|id| !id.is_empty())
        && check.ppid == 1
        && !check.responsible_alive
        && check
            .stdio
            .iter()
            .all(|descriptor| descriptor.is_disconnected())
}

/// The tooltip and sheet reason, e.g. `Started by T3 Code, which has quit;
/// nothing is connected to its input or output; running for 23 h`.
pub fn reason(app: &str, running_secs: u64) -> String {
    format!(
        "Started by {app}, which has quit; nothing is connected to its input or output; running for {}",
        format::age(running_secs)
    )
}

/// What happened to the processes ticked in the confirmation sheet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuitOutcome {
    /// Stopped after SIGTERM or, later, SIGKILL.
    pub quit: usize,
    /// Already gone when checked again.
    pub gone: usize,
    /// No longer abandoned, or the pid named another process.
    pub skipped: usize,
    /// Refused by the system or could not be signalled.
    pub failed: usize,
}

/// Sentence reported after quitting, e.g. `2 processes quit, 1 was already
/// gone, 1 was skipped.`
pub fn outcome_text(outcome: &QuitOutcome) -> String {
    let mut text = format!(
        "{} {} quit, {} {} already gone, {} {} skipped.",
        outcome.quit,
        if outcome.quit == 1 {
            "process"
        } else {
            "processes"
        },
        outcome.gone,
        if outcome.gone == 1 { "was" } else { "were" },
        outcome.skipped,
        if outcome.skipped == 1 { "was" } else { "were" },
    );
    if outcome.failed > 0 {
        text.push_str(&format!(
            " {} {} could not be stopped.",
            outcome.failed,
            if outcome.failed == 1 {
                "process"
            } else {
                "processes"
            }
        ));
    }
    text
}

/// Result of checking again, just before signalling, that a process is still
/// the abandoned process the sheet listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// Still the same process and still abandoned: safe to signal.
    Abandoned,
    /// The process no longer exists.
    Gone,
    /// The pid names another process, or it no longer meets the conditions.
    Skipped,
}

/// Classifies a second identity read and a fresh abandonment decision.
pub fn classify(expected: Identity, current: Option<Identity>, still_abandoned: bool) -> Recheck {
    match current {
        None => Recheck::Gone,
        Some(identity) if identity != expected => Recheck::Skipped,
        Some(_) if !still_abandoned => Recheck::Skipped,
        Some(_) => Recheck::Abandoned,
    }
}

/// Reads the evidence for `pid` again and classifies it against `expected`.
pub fn recheck(pid: pid_t, expected: Identity, current_uid: u32) -> Recheck {
    match sys::identity(pid) {
        None => return Recheck::Gone,
        Some(identity) if identity != expected => return Recheck::Skipped,
        Some(_) => {}
    }
    let Some(info) = sys::short_info(pid) else {
        return if sys::identity(pid).is_none() {
            Recheck::Gone
        } else {
            Recheck::Skipped
        };
    };
    let strings = sys::process_strings(pid);
    let bundle_id = strings
        .as_ref()
        .and_then(|strings| strings.bundle_id.as_deref())
        .filter(|id| !id.is_empty());
    let responsible_alive = sys::responsible_alive(pid);
    let basic = Check {
        uid: info.uid,
        current_uid,
        bundle_id,
        ppid: info.ppid,
        responsible_alive,
        stdio: [Descriptor::other(DescriptorKind::Other); 3],
    };
    let stdio = if basic.uid == current_uid
        && basic.bundle_id.is_some()
        && basic.ppid == 1
        && !basic.responsible_alive
    {
        sys::standard_descriptors(pid)
    } else {
        [Descriptor::other(DescriptorKind::Other); 3]
    };
    if is_abandoned(&Check { stdio, ..basic }) {
        Recheck::Abandoned
    } else {
        Recheck::Skipped
    }
}

/// Processes that received SIGTERM, plus the counts known so far.
#[derive(Debug, Clone, Default)]
pub struct Stopping {
    pub outcome: QuitOutcome,
    /// Still alive when SIGTERM was sent; SIGKILL is due after a grace period.
    pub terms: Vec<(pid_t, Identity)>,
}

impl Stopping {
    pub fn has_terms(&self) -> bool {
        !self.terms.is_empty()
    }
}

/// Rechecks each ticked process and sends SIGTERM to those still abandoned.
/// Processes whose pid now names another process, or that no longer meet
/// the conditions, are skipped; those already gone are counted as gone.
pub fn terminate_abandoned(targets: &[(pid_t, Identity)], current_uid: u32) -> Stopping {
    let mut stopping = Stopping::default();
    for &(pid, identity) in targets {
        match recheck(pid, identity, current_uid) {
            Recheck::Gone => stopping.outcome.gone += 1,
            Recheck::Skipped => stopping.outcome.skipped += 1,
            Recheck::Abandoned => match sys::signal(pid, identity, libc::SIGTERM) {
                Ok(()) => stopping.terms.push((pid, identity)),
                Err(SignalError::Gone) => stopping.outcome.gone += 1,
                Err(_) => stopping.outcome.failed += 1,
            },
        }
    }
    stopping
}

/// Sends SIGKILL to the processes still alive after the grace period, never
/// touching a pid that now names another process, and finishes the counts.
pub fn force_abandoned(terms: &[(pid_t, Identity)], mut outcome: QuitOutcome) -> QuitOutcome {
    for &(pid, identity) in terms {
        match sys::identity(pid) {
            None => outcome.quit += 1,
            // The original process exited; never touch a reused pid.
            Some(now) if now != identity => outcome.quit += 1,
            Some(_) => match sys::signal(pid, identity, libc::SIGKILL) {
                Ok(()) | Err(SignalError::Gone) => outcome.quit += 1,
                Err(_) => outcome.failed += 1,
            },
        }
    }
    outcome
}

/// What identifies an ignored program: its executable path and arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IgnoreKey {
    pub path: String,
    pub args: Vec<String>,
}

impl IgnoreKey {
    pub fn new(path: impl Into<String>, args: impl IntoIterator<Item = String>) -> Self {
        IgnoreKey {
            path: path.into(),
            args: args.into_iter().collect(),
        }
    }
}

/// `NSUserDefaults` key for the "Never mark as abandoned" choices.
pub const IGNORED_DEFAULTS_KEY: &str = "NeverMarkAbandoned";

/// Reads the ignored programs from `defaults`.
pub fn load_ignored(defaults: &NSUserDefaults) -> Vec<IgnoreKey> {
    let Some(array) = defaults.arrayForKey(&NSString::from_str(IGNORED_DEFAULTS_KEY)) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for value in array.iter() {
        let Ok(entry) = value.downcast::<NSArray>() else {
            continue;
        };
        let mut parts = Vec::new();
        for item in entry.iter() {
            let Ok(text) = item.downcast::<NSString>() else {
                continue;
            };
            parts.push(text.to_string());
        }
        let mut parts = parts.into_iter();
        let Some(path) = parts.next() else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        keys.push(IgnoreKey {
            path,
            args: parts.collect(),
        });
    }
    keys
}

/// Writes the ignored programs to `defaults` as property-list arrays.
pub fn save_ignored(defaults: &NSUserDefaults, keys: &[IgnoreKey]) {
    let mut entries: Vec<_> = Vec::with_capacity(keys.len());
    for key in keys {
        let mut parts: Vec<_> = Vec::with_capacity(key.args.len() + 1);
        parts.push(NSString::from_str(&key.path));
        for arg in &key.args {
            parts.push(NSString::from_str(arg));
        }
        entries.push(NSArray::from_retained_slice(&parts));
    }
    let array = NSArray::from_retained_slice(&entries);
    // SAFETY: nested arrays of strings are valid property-list values.
    unsafe {
        defaults.setObject_forKey(Some(&array), &NSString::from_str(IGNORED_DEFAULTS_KEY));
    }
}

/// Keeps a set of keys in a stable order for saving.
pub fn sorted_keys(keys: impl IntoIterator<Item = IgnoreKey>) -> Vec<IgnoreKey> {
    let mut keys: Vec<_> = keys.into_iter().collect();
    keys.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.args.cmp(&b.args)));
    keys.dedup();
    keys
}

/// A set of ignored programs for the monitor.
#[derive(Debug, Default, Clone)]
pub struct Ignored {
    keys: HashSet<IgnoreKey>,
}

impl Ignored {
    pub fn from_keys(keys: impl IntoIterator<Item = IgnoreKey>) -> Self {
        Ignored {
            keys: keys.into_iter().collect(),
        }
    }

    pub fn contains(&self, key: &IgnoreKey) -> bool {
        self.keys.contains(key)
    }

    /// Adds or removes `key`; returns its new state.
    pub fn toggle(&mut self, key: IgnoreKey) -> bool {
        if self.keys.remove(&key) {
            false
        } else {
            self.keys.insert(key);
            true
        }
    }

    pub fn keys(&self) -> Vec<IgnoreKey> {
        sorted_keys(self.keys.iter().cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::AnyThread;

    const ME: u32 = 501;

    fn abandoned_check() -> Check<'static> {
        Check {
            uid: ME,
            current_uid: ME,
            bundle_id: Some("com.t3tools.t3code"),
            ppid: 1,
            responsible_alive: false,
            stdio: [
                Descriptor::pipe(true),
                Descriptor::socket(true),
                Descriptor::pipe(true),
            ],
        }
    }

    #[test]
    fn all_conditions_together_are_abandoned() {
        assert!(is_abandoned(&abandoned_check()));
    }

    #[test]
    fn another_user_is_never_abandoned() {
        let check = Check {
            uid: 0,
            ..abandoned_check()
        };
        assert!(!is_abandoned(&check));
    }

    #[test]
    fn a_process_without_an_app_bundle_is_not_abandoned() {
        assert!(!is_abandoned(&Check {
            bundle_id: None,
            ..abandoned_check()
        }));
        assert!(!is_abandoned(&Check {
            bundle_id: Some(""),
            ..abandoned_check()
        }));
    }

    #[test]
    fn a_process_whose_parent_is_not_launchd_is_not_abandoned() {
        for ppid in [0, 2, ME as pid_t] {
            assert!(!is_abandoned(&Check {
                ppid,
                ..abandoned_check()
            }));
        }
    }

    #[test]
    fn a_live_responsible_process_rules_abandonment_out() {
        assert!(!is_abandoned(&Check {
            responsible_alive: true,
            ..abandoned_check()
        }));
    }

    #[test]
    fn each_descriptor_must_be_a_disconnected_pipe_or_socket() {
        let bad = [
            Descriptor::pipe(false),
            Descriptor::socket(false),
            Descriptor::other(DescriptorKind::File),
            Descriptor::other(DescriptorKind::Terminal),
            Descriptor::other(DescriptorKind::Null),
            Descriptor::other(DescriptorKind::Missing),
            Descriptor::other(DescriptorKind::Other),
        ];
        for index in 0..3 {
            for descriptor in bad {
                let mut check = abandoned_check();
                check.stdio[index] = descriptor;
                assert!(
                    !is_abandoned(&check),
                    "descriptor {index} as {descriptor:?} should rule it out"
                );
            }
        }
    }

    #[test]
    fn reason_matches_the_example() {
        assert_eq!(
            reason("T3 Code", 23 * 60 * 60),
            "Started by T3 Code, which has quit; nothing is connected to its input or output; running for 23 h"
        );
    }

    #[test]
    fn recheck_classifies_gone_reused_and_changed() {
        let expected = Identity {
            unique_id: 7,
            version: 1,
        };
        let other = Identity {
            unique_id: 8,
            version: 1,
        };
        assert_eq!(classify(expected, None, true), Recheck::Gone);
        assert_eq!(classify(expected, Some(other), true), Recheck::Skipped);
        assert_eq!(classify(expected, Some(expected), false), Recheck::Skipped);
        assert_eq!(classify(expected, Some(expected), true), Recheck::Abandoned);
    }

    #[test]
    fn terminate_and_force_stop_orphans_and_skip_stale_targets() {
        use crate::test_support::{self, Stdio};

        let uid = sys::current_uid();
        let gentle = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let stubborn = test_support::spawn_orphan_with(
            Some("com.apple.finder"),
            Stdio::ClosedPipes,
            "test_support::stubborn_sleeper",
        );
        let file = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::FileStdout);
        let stale = Identity {
            unique_id: gentle.identity.unique_id.wrapping_add(1),
            ..gentle.identity
        };
        let targets = [
            (gentle.pid, stale),
            (gentle.pid, gentle.identity),
            (stubborn.pid, stubborn.identity),
            (file.pid, file.identity),
        ];
        let stopping = terminate_abandoned(&targets, uid);
        assert_eq!(stopping.terms.len(), 2);
        assert_eq!(stopping.outcome.gone, 0);
        assert_eq!(stopping.outcome.skipped, 2, "file and reused pid");
        assert_eq!(stopping.outcome.failed, 0);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && sys::identity(gentle.pid).is_some() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            sys::identity(gentle.pid).is_none(),
            "SIGTERM stops the gentle orphan"
        );
        assert!(
            sys::identity(stubborn.pid).is_some(),
            "stubborn orphan ignores SIGTERM"
        );

        let outcome = force_abandoned(&stopping.terms, stopping.outcome);
        assert_eq!(
            outcome,
            QuitOutcome {
                quit: 2,
                gone: 0,
                skipped: 2,
                failed: 0,
            }
        );
        assert_eq!(
            outcome_text(&outcome),
            "2 processes quit, 0 were already gone, 2 were skipped."
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && sys::identity(stubborn.pid).is_some() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            sys::identity(stubborn.pid).is_none(),
            "SIGKILL stops the stubborn orphan"
        );
    }

    #[test]
    fn terminate_reports_processes_already_gone() {
        use crate::test_support::{self, Stdio};

        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let identity = orphan.identity;
        let pid = orphan.pid;
        drop(orphan);
        let stopping = terminate_abandoned(&[(pid, identity)], sys::current_uid());
        assert!(stopping.terms.is_empty());
        assert_eq!(
            stopping.outcome,
            QuitOutcome {
                quit: 0,
                gone: 1,
                skipped: 0,
                failed: 0,
            }
        );
        assert_eq!(
            outcome_text(&stopping.outcome),
            "0 processes quit, 1 was already gone, 0 were skipped."
        );
    }

    #[test]
    fn ignored_keys_toggle_by_path_and_arguments() {
        let mut ignored = Ignored::default();
        let key = IgnoreKey::new("/opt/homebrew/bin/node", ["agent", "1"].map(str::to_owned));
        let other = IgnoreKey::new("/opt/homebrew/bin/node", ["agent", "2"].map(str::to_owned));
        assert!(ignored.toggle(key.clone()));
        assert!(ignored.contains(&key));
        assert!(!ignored.contains(&other));
        assert!(!ignored.toggle(key.clone()));
        assert!(!ignored.contains(&key));
    }

    #[test]
    fn outcome_text_reports_all_three_counts() {
        assert_eq!(
            outcome_text(&QuitOutcome {
                quit: 2,
                gone: 1,
                skipped: 1,
                failed: 0,
            }),
            "2 processes quit, 1 was already gone, 1 was skipped."
        );
        assert_eq!(
            outcome_text(&QuitOutcome {
                quit: 1,
                gone: 0,
                skipped: 0,
                failed: 0,
            }),
            "1 process quit, 0 were already gone, 0 were skipped."
        );
        assert!(
            outcome_text(&QuitOutcome {
                failed: 1,
                ..QuitOutcome::default()
            })
            .contains("1 process could not be stopped.")
        );
    }

    #[test]
    fn recheck_reads_real_orphan_evidence() {
        use crate::test_support::{self, Stdio};

        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let uid = sys::current_uid();
        assert_eq!(
            recheck(orphan.pid, orphan.identity, uid),
            Recheck::Abandoned
        );
        let stale = Identity {
            unique_id: orphan.identity.unique_id.wrapping_add(1),
            ..orphan.identity
        };
        assert_eq!(recheck(orphan.pid, stale, uid), Recheck::Skipped);

        let file = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::FileStdout);
        assert_eq!(recheck(file.pid, file.identity, uid), Recheck::Skipped);

        assert_eq!(
            sys::signal(orphan.pid, orphan.identity, libc::SIGKILL),
            Ok(())
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && sys::identity(orphan.pid).is_some() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(recheck(orphan.pid, orphan.identity, uid), Recheck::Gone);
    }

    #[test]
    fn ignored_keys_round_trip_through_user_defaults() {
        let suite = "io.github.alberba.monirust.test-ignored".to_owned();
        let name = NSString::from_str(&suite);
        let Some(defaults) =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))
        else {
            panic!("suite defaults");
        };
        struct Cleanup {
            defaults: objc2::rc::Retained<NSUserDefaults>,
            name: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                self.defaults
                    .removePersistentDomainForName(&NSString::from_str(&self.name));
            }
        }
        let _cleanup = Cleanup {
            defaults: defaults.clone(),
            name: suite,
        };
        let keys = vec![
            IgnoreKey::new("/usr/bin/node", ["--profile", "acp"].map(str::to_owned)),
            IgnoreKey::new("/bin/sleep", Vec::new()),
        ];
        save_ignored(&defaults, &keys);
        // A fresh instance reads what was persisted.
        let Some(reopened) =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))
        else {
            panic!("reopened defaults");
        };
        assert_eq!(load_ignored(&reopened), keys);
    }
}
