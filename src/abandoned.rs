//! Processes left behind by apps that have quit.
//!
//! [`is_abandoned`] is the whole decision, as a pure function over plain
//! evidence ([`Check`]), so every condition can be tested on its own. The
//! system reads live in [`crate::sys`]; [`evaluate`] joins them into one
//! public decision used by the monitor, the confirmation sheet and the CLI,
//! and [`recheck`] classifies a second read before signalling.
//!
//! The "Never mark as abandoned" choices are a plain [`Ignored`] set here;
//! the app loads and saves it through `NSUserDefaults`.

use std::collections::HashSet;

use libc::pid_t;

use crate::bundle;
use crate::format;
use crate::group;
use crate::sys::{self, Identity, SignalError};
use crate::texts;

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
    texts::abandoned_reason(app, format::age(running_secs))
}

/// What [`evaluate`] found when a process meets every abandoned condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    /// Identifies the process so a later recheck can tell it was not reused.
    pub identity: Identity,
    /// `__CFBundleIdentifier` from the process environment.
    pub bundle_id: String,
    /// Bundle path of the installed, user-facing app it resolves to.
    pub app: Option<String>,
    /// Command-line arguments after `argv[0]`.
    pub args: Vec<String>,
    /// Start time on the [`sys::now_ns`] clock.
    pub started_ns: u64,
    /// Age in seconds when the evidence was read.
    pub running_secs: u64,
    /// stdin, stdout and stderr as read.
    pub stdio: [Descriptor; 3],
}

impl Evidence {
    /// The app name shown in the reason: the resolved bundle name, or the
    /// bundle identifier when no installed app matches it.
    pub fn app_name(&self) -> &str {
        self.app
            .as_deref()
            .map(group::bundle_name)
            .unwrap_or(&self.bundle_id)
    }

    /// Tooltip and sheet reason as of the evaluation.
    pub fn reason(&self) -> String {
        reason(self.app_name(), self.running_secs)
    }
}

/// Reads every piece of evidence for `pid` and returns it when the process
/// is abandoned.
///
/// Checks the user, launchd parenting, the environment's bundle identifier,
/// the "never mark" list, the responsible process and the standard
/// descriptors, then resolves the app and reads the process start time.
pub fn evaluate(pid: pid_t, current_uid: u32, ignored: &Ignored) -> Option<Evidence> {
    let info = sys::short_info(pid)?;
    if info.uid != current_uid || info.ppid != 1 {
        return None;
    }
    let strings = sys::process_strings(pid)?;
    let bundle_id = strings.bundle_id.filter(|id| !id.is_empty())?;
    if !ignored.is_empty()
        && let Some(path) = sys::path(pid)
    {
        let key = IgnoreKey::new(path, strings.args.clone());
        if ignored.contains(&key) {
            return None;
        }
    }
    let stdio = sys::standard_descriptors(pid);
    let responsible_alive = sys::responsible_app_alive(pid);
    let check = Check {
        uid: info.uid,
        current_uid,
        bundle_id: Some(&bundle_id),
        ppid: info.ppid,
        responsible_alive,
        stdio,
    };
    if !is_abandoned(&check) {
        return None;
    }
    let identity = sys::identity(pid)?;
    let app = bundle::resolve(&bundle_id);
    let now = sys::now_ns();
    let started_ns = sys::usage(pid, false, false).map_or(now, |usage| usage.start_ns);
    let running_secs = now.saturating_sub(started_ns) / 1_000_000_000;
    Some(Evidence {
        identity,
        bundle_id,
        app,
        args: strings.args,
        started_ns,
        running_secs,
        stdio,
    })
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
        "{}, {}, {}.",
        texts::outcome_quit(outcome.quit),
        texts::outcome_gone(outcome.gone),
        texts::outcome_skipped(outcome.skipped),
    );
    if outcome.failed > 0 {
        text.push(' ');
        text.push_str(&texts::outcome_failed(outcome.failed));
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
pub fn recheck(pid: pid_t, expected: Identity, current_uid: u32, ignored: &Ignored) -> Recheck {
    match sys::identity(pid) {
        None => return Recheck::Gone,
        Some(identity) if identity != expected => return Recheck::Skipped,
        Some(_) => {}
    }
    match evaluate(pid, current_uid, ignored) {
        Some(_) => Recheck::Abandoned,
        None if sys::identity(pid).is_none() => Recheck::Gone,
        None => Recheck::Skipped,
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
pub fn terminate_abandoned(
    targets: &[(pid_t, Identity)],
    current_uid: u32,
    ignored: &Ignored,
) -> Stopping {
    let mut stopping = Stopping::default();
    for &(pid, identity) in targets {
        match recheck(pid, identity, current_uid, ignored) {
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

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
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
        let stopping = terminate_abandoned(&targets, uid, &Ignored::default());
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
        let stopping =
            terminate_abandoned(&[(pid, identity)], sys::current_uid(), &Ignored::default());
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
    fn reasons_and_outcomes_in_spanish() {
        use crate::lang::{Lang, with};
        with(Lang::Es, || {
            assert_eq!(
                reason("Editor", 3 * 60),
                "Iniciado por Editor, que ya se ha cerrado; no hay nada conectado a su entrada ni a su salida; en ejecución desde hace 3 min"
            );
            let outcome = |quit, gone, skipped, failed| {
                outcome_text(&QuitOutcome {
                    quit,
                    gone,
                    skipped,
                    failed,
                })
            };
            assert_eq!(
                outcome(1, 1, 1, 0),
                "Se ha salido de 1 proceso, 1 ya había terminado, 1 se ha omitido."
            );
            assert_eq!(
                outcome(2, 0, 3, 2),
                "Se ha salido de 2 procesos, 0 ya habían terminado, 3 se han omitido. No se han podido detener 2 procesos."
            );
        });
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
    fn evaluate_returns_evidence_and_respects_the_ignored_list() {
        use crate::test_support::{self, Stdio};

        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let uid = sys::current_uid();
        let evidence = evaluate(orphan.pid, uid, &Ignored::default()).expect("abandoned");
        assert_eq!(evidence.identity, orphan.identity);
        assert_eq!(evidence.bundle_id, "com.apple.finder");
        assert!(
            evidence
                .app
                .as_deref()
                .is_some_and(|app| app.ends_with("/Finder.app")),
            "{:?}",
            evidence.app
        );
        assert_eq!(evidence.app_name(), "Finder");
        assert!(evidence.reason().starts_with(
            "Started by Finder, which has quit; nothing is connected to its input or output; running for "
        ));

        let key = IgnoreKey::new(
            std::env::current_exe()
                .expect("test executable")
                .to_string_lossy(),
            evidence.args,
        );
        let ignored = Ignored::from_keys([key]);
        assert!(evaluate(orphan.pid, uid, &ignored).is_none());
    }

    #[test]
    fn recheck_reads_real_orphan_evidence() {
        use crate::test_support::{self, Stdio};

        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let uid = sys::current_uid();
        let ignored = Ignored::default();
        assert_eq!(
            recheck(orphan.pid, orphan.identity, uid, &ignored),
            Recheck::Abandoned
        );
        let stale = Identity {
            unique_id: orphan.identity.unique_id.wrapping_add(1),
            ..orphan.identity
        };
        assert_eq!(recheck(orphan.pid, stale, uid, &ignored), Recheck::Skipped);

        let file = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::FileStdout);
        assert_eq!(
            recheck(file.pid, file.identity, uid, &ignored),
            Recheck::Skipped
        );

        assert_eq!(
            sys::signal(orphan.pid, orphan.identity, libc::SIGKILL),
            Ok(())
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && sys::identity(orphan.pid).is_some() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            recheck(orphan.pid, orphan.identity, uid, &ignored),
            Recheck::Gone
        );
    }
}
