//! What the clean-up sheet lists and what it does when it quits.
//!
//! The lists are those of `monirust-cli candidates` and `unknown`, read by the
//! same functions, plus the abandoned processes. Nothing here has a rule of its
//! own: what may be quit is decided by [`terminate`], and what is still
//! abandoned by [`abandoned`].

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use libc::pid_t;

use crate::abandoned::{self, Ignored, Recheck};
use crate::app_names;
use crate::candidates::{self, Reason, Thresholds};
use crate::group::Kind;
use crate::lang::Text;
use crate::monitor::{Monitor, Needs, TrackedGroup, TrackedProcess};
use crate::project;
use crate::signature::{Signature, SignatureCache};
use crate::sys::{self, Identity, SignalError};
use crate::terminate::{self, Blocked, Refusal, Safety, Sent};
use crate::texts;
use crate::unknown::{self, Finding};

/// How long an abandoned process has to close before it is stopped by force,
/// and any other before it is reported as still running.
const GRACE: Duration = Duration::from_secs(3);

/// A process as listed, to tell it from a later one with its pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: pid_t,
    pub identity: Identity,
    pub name: String,
}

/// What a row stands for, the same in every section that lists it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Process(pid_t, Identity),
    /// The path of the bundle.
    App(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// `abandoned` ones are stopped by force if they do not close.
    Process { process: Process, abandoned: bool },
    App {
        name: String,
        bundle: String,
        members: Vec<Process>,
    },
}

/// A row of Leftovers or Unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub subject: Subject,
    /// The app or program it belongs to, when that is not itself.
    pub owner: Option<String>,
    pub memory: Option<u64>,
    /// Why it is listed, in plain words.
    pub why: String,
    /// Every reason, as the command line has them.
    pub reasons: String,
    /// The path of its program or bundle.
    pub path: Option<String>,
    /// Who signed it, when it was looked at.
    pub signature: Option<String>,
    /// Why it cannot be quit.
    pub blocked: Option<Blocked>,
}

impl Item {
    pub fn key(&self) -> Key {
        match &self.subject {
            Subject::Process { process, .. } => Key::Process(process.pid, process.identity),
            Subject::App { bundle, .. } => Key::App(bundle.clone()),
        }
    }

    /// Only what is abandoned: anything else listed may well be in use.
    pub fn starts_ticked(&self) -> bool {
        self.blocked.is_none()
            && matches!(
                self.subject,
                Subject::Process {
                    abandoned: true,
                    ..
                }
            )
    }

    /// Whether it is stopped by force if it does not close.
    pub fn may_be_forced(&self) -> bool {
        self.starts_ticked()
    }

    /// Whether quitting it quits this process.
    pub fn includes(&self, pid: pid_t, identity: Identity) -> bool {
        let same = |process: &Process| (process.pid, process.identity) == (pid, identity);
        match &self.subject {
            Subject::Process { process, .. } => same(process),
            Subject::App { members, .. } => members.iter().any(same),
        }
    }
}

/// Several reasons as one line, a capital first.
pub fn sentence(reasons: impl IntoIterator<Item = String>) -> String {
    let text = reasons.into_iter().collect::<Vec<_>>().join("; ");
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn blocked(process: &TrackedProcess, kind: Kind, safety: &Safety) -> Option<Blocked> {
    match sys::short_info(process.pid) {
        None => Some(Blocked::Changed),
        Some(info) => terminate::check(process.pid, process.identity, &info, kind, safety).err(),
    }
}

fn process_item(
    monitor: &Monitor,
    process: &TrackedProcess,
    abandoned: bool,
    why: String,
    reasons: String,
    safety: &Safety,
) -> Item {
    let group = monitor.group(process.group);
    let name = process.display_name().to_owned();
    Item {
        owner: group
            .map(|group| group.shown_name.to_string())
            .filter(|group| *group != name),
        memory: process.memory,
        why,
        reasons,
        path: process.path.clone(),
        signature: None,
        blocked: blocked(
            process,
            group.map_or(Kind::Other, TrackedGroup::kind),
            safety,
        ),
        subject: Subject::Process {
            process: Process {
                pid: process.pid,
                identity: process.identity,
                name,
            },
            abandoned,
        },
    }
}

/// The abandoned processes among `processes`, by app and name.
pub fn abandoned<'a>(
    monitor: &Monitor,
    processes: impl Iterator<Item = &'a TrackedProcess>,
) -> Vec<Item> {
    let now = sys::now_ns();
    let safety = Safety::current();
    let mut items: Vec<Item> = processes
        .filter_map(|process| {
            let reason = process.abandoned_reason(now)?;
            let why = process.starter_app.as_deref().map_or_else(
                || texts::LEFT_RUNNING.to_string(),
                |app| texts::left_by(app_names::shown(app)),
            );
            let mut item = process_item(monitor, process, true, why, reason, &safety);
            // The app that started it, which the reason names too.
            if let Some(app) = &process.starter_app {
                item.owner = Some(app_names::shown(app).into_owned());
            }
            // Views without a Memory column do not read it; the sheet does.
            item.memory = item
                .memory
                .or_else(|| sys::usage(process.pid, false, false).map(|usage| usage.footprint));
            Some(item)
        })
        .collect();
    items.sort_by_cached_key(|item| match &item.subject {
        Subject::Process { process, .. } => (
            item.owner.as_deref().unwrap_or_default().to_lowercase(),
            process.name.to_lowercase(),
            process.pid,
        ),
        Subject::App { name, .. } => (name.to_lowercase(), String::new(), 0),
    });
    items
}

/// What `monirust-cli candidates` finds, one row for each process: a group of
/// identical ones is a reason in the rows of its members, so that what is
/// ticked is always what is quit. Takes about a second.
pub fn read_candidates() -> Vec<Item> {
    let mut monitor = Monitor::new();
    candidates::sample(&mut monitor);
    let found = candidates::find(&monitor, Thresholds::default());
    candidate_items(&monitor, &found)
}

fn candidate_items(monitor: &Monitor, found: &[candidates::Candidate]) -> Vec<Item> {
    let mut identical = HashMap::new();
    for candidate in found {
        if let candidates::Target::Group { members, .. } = &candidate.target {
            identical.extend(members.iter().map(|(pid, _, _)| (*pid, members.len())));
        }
    }
    let safety = Safety::current();
    found
        .iter()
        .filter_map(|candidate| {
            let candidates::Target::Process { pid, .. } = &candidate.target else {
                return None;
            };
            let reasons = candidate
                .reasons
                .iter()
                .filter(|&&reason| reason != Reason::IdenticalGroup)
                .map(|reason| reason.text().to_string())
                .chain(
                    identical
                        .get(pid)
                        .map(|&count| texts::identical_processes(count)),
                );
            let process = monitor.process(*pid)?;
            let has = |reason| candidate.reasons.contains(&reason);
            let why = match identical.get(pid) {
                _ if has(Reason::Zombie) => texts::BLOCKED_ZOMBIE.to_string(),
                _ if has(Reason::HighMemoryIdle) => texts::LEFT_USING_MEMORY.to_string(),
                Some(&count) => texts::left_identical(count),
                None => texts::LEFT_RUNNING.to_string(),
            };
            Some(process_item(
                monitor,
                process,
                false,
                why,
                sentence(reasons),
                &safety,
            ))
        })
        .collect()
}

/// The abandoned processes, then the candidates that are not among them.
pub fn leftovers(abandoned: Vec<Item>, candidates: Vec<Item>) -> Vec<Item> {
    let listed: HashSet<Key> = abandoned.iter().map(Item::key).collect();
    let rest = candidates
        .into_iter()
        .filter(|item| !listed.contains(&item.key()));
    abandoned.into_iter().chain(rest).collect()
}

/// The rows of Unknown: what is also abandoned is told as such there too, as
/// its tick is the same in both sections and quitting it may use force. It
/// keeps why it is unknown: in its row, and before the rest in its details.
pub fn unknown_rows(unknown: Vec<Item>, abandoned: &[Item]) -> Vec<Item> {
    let as_abandoned = |item: Item| {
        let same = abandoned.iter().find(|other| other.key() == item.key());
        match same {
            Some(same) => Item {
                why: item.why,
                reasons: format!("{}. {}", item.reasons, same.reasons),
                ..same.clone()
            },
            None => item,
        }
    };
    unknown.into_iter().map(as_abandoned).collect()
}

/// What quitting from a section quits: those of its rows that are ticked, and
/// nothing of the other sections.
pub fn ticked(rows: &[Item], ticks: &HashSet<Key>) -> Vec<Item> {
    rows.iter()
        .filter(|item| item.blocked.is_none() && ticks.contains(&item.key()))
        .cloned()
        .collect()
}

/// What `monirust-cli unknown` finds.
pub fn read_unknown() -> Vec<Item> {
    let mut monitor = Monitor::new();
    monitor.refresh(unknown::NEEDS);
    let mut cache = SignatureCache::default();
    let found = unknown::find(&monitor, |bundle, _| {
        project::can_look_at(bundle)
            .then(|| cache.get(bundle).cloned())
            .flatten()
    });
    let safety = Safety::current();
    found
        .into_iter()
        .filter_map(|finding| match finding {
            Finding::Process(found) => {
                let process = monitor.process(found.process.pid)?;
                Some(process_item(
                    &monitor,
                    process,
                    false,
                    plain(&found.reasons),
                    sentence(found.reasons.iter().map(|reason| reason.text().to_string())),
                    &safety,
                ))
            }
            Finding::App(app) => {
                let pids: Vec<pid_t> = app.members.iter().map(|member| member.pid).collect();
                let refusal = terminate::group_refusal(&pids, &safety).map(Blocked::Refused);
                let members = pids.iter().filter_map(|&pid| monitor.process(pid));
                // All of them blocked: say why the first one is.
                let blocked: Vec<_> = members
                    .map(|process| blocked(process, Kind::App, &safety))
                    .collect();
                let blocked = blocked
                    .iter()
                    .all(Option::is_some)
                    .then(|| blocked.first().copied().flatten())
                    .flatten();
                Some(Item {
                    owner: None,
                    memory: app.memory,
                    why: plain(&app.reasons),
                    reasons: sentence(app.reasons.iter().map(|reason| reason.text().to_string())),
                    path: Some(app.bundle.clone()),
                    signature: app.signature.as_ref().map(Signature::describe),
                    blocked: refusal.or(blocked),
                    subject: Subject::App {
                        name: app.name,
                        bundle: app.bundle,
                        members: app
                            .members
                            .into_iter()
                            .map(|member| Process {
                                pid: member.pid,
                                identity: member.identity,
                                name: member.display_name,
                            })
                            .collect(),
                    },
                })
            }
        })
        .collect()
}

/// The first reason, which is the one that matters most.
fn plain(reasons: &[unknown::Reason]) -> String {
    reasons
        .first()
        .map_or_else(String::new, |reason| reason.plain().to_string())
}

/// What happened to one process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Quit,
    /// It had exited before it was told to.
    Gone,
    /// No longer the process listed, or no longer abandoned.
    Skipped,
    /// Told to quit, and not forced.
    StillRunning,
    Refused(Refusal),
    Failed,
}

impl Outcome {
    pub fn text(self) -> Text {
        match self {
            Outcome::Quit => texts::OUTCOME_QUIT,
            Outcome::Gone => texts::OUTCOME_GONE,
            Outcome::Skipped => texts::OUTCOME_SKIPPED,
            Outcome::StillRunning => texts::OUTCOME_STILL_RUNNING,
            Outcome::Refused(Refusal::Denied) => texts::OUTCOME_DENIED,
            Outcome::Refused(refusal) => blocked_text(Blocked::Refused(refusal)),
            Outcome::Failed => texts::OUTCOME_FAILED,
        }
    }
}

/// Why something listed cannot be quit.
pub fn blocked_text(blocked: Blocked) -> Text {
    match blocked {
        Blocked::Changed => texts::BLOCKED_GONE,
        Blocked::Zombie => texts::BLOCKED_ZOMBIE,
        Blocked::Refused(refusal) => match refusal {
            Refusal::OtherUser => texts::BLOCKED_OTHER_USER,
            Refusal::SelfProcess => texts::BLOCKED_SELF,
            Refusal::Ancestor => texts::BLOCKED_ANCESTOR,
            Refusal::MacOsGroup => texts::BLOCKED_MACOS,
            Refusal::Denied | Refusal::BarePidWithoutDryRun => texts::OUTCOME_DENIED,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub process: Process,
    pub outcome: Outcome,
}

/// A process that was told to quit and may still be running.
struct Waiting {
    report: usize,
    /// Stopped by force after [`GRACE`].
    force: bool,
}

/// Quits what was ticked and says what happened to each process. Every rule is
/// checked again on a fresh look at the Mac. Takes up to [`GRACE`], or less
/// once everything has closed; not for the main thread.
pub fn quit(items: &[Item], ignored: &Ignored) -> Vec<Report> {
    quit_as(items, ignored, &Safety::current())
}

fn quit_as(items: &[Item], ignored: &Ignored, safety: &Safety) -> Vec<Report> {
    let mut monitor = Monitor::new();
    monitor.refresh(Needs::NONE);
    let uid = sys::current_uid();
    let mut reports: Vec<Report> = Vec::new();
    let mut waiting = Vec::new();
    let mut seen = HashSet::new();
    let check = |process: &Process| {
        let info = sys::short_info(process.pid).ok_or(Outcome::Gone)?;
        let kind = monitor
            .process(process.pid)
            .and_then(|tracked| monitor.group(tracked.group))
            .map(TrackedGroup::kind);
        // Started after the fresh look: not what was listed.
        let kind = kind.ok_or(Outcome::Skipped)?;
        terminate::check(process.pid, process.identity, &info, kind, safety).map_err(|blocked| {
            match blocked {
                Blocked::Refused(refusal) => Outcome::Refused(refusal),
                Blocked::Zombie => Outcome::Gone,
                Blocked::Changed => Outcome::Skipped,
            }
        })
    };

    // Abandoned ones first: they also count as part of an app that is ticked.
    let (abandoned, others): (Vec<&Item>, Vec<&Item>) =
        items.iter().partition(|item| item.may_be_forced());
    for item in abandoned.into_iter().chain(others) {
        let (processes, by_force, refusal): (&[Process], bool, _) = match &item.subject {
            Subject::Process { process, abandoned } => {
                (std::slice::from_ref(process), *abandoned, None)
            }
            Subject::App {
                bundle, members, ..
            } => {
                // As it is now, in case what may not be quit has joined it.
                let refusal = monitor
                    .groups()
                    .find(|group| group.key.bundle() == Some(bundle))
                    .and_then(|group| terminate::group_refusal(&group.members, safety));
                (members, false, refusal)
            }
        };
        let mut ready = Vec::new();
        for process in processes {
            if !seen.insert((process.pid, process.identity)) {
                continue;
            }
            let outcome = match refusal {
                Some(refusal) => Err(Outcome::Refused(refusal)),
                None => check(process).and_then(|()| {
                    if !by_force {
                        return Ok(());
                    }
                    match abandoned::recheck(process.pid, process.identity, uid, ignored) {
                        Recheck::Abandoned => Ok(()),
                        Recheck::Gone => Err(Outcome::Gone),
                        Recheck::Skipped => Err(Outcome::Skipped),
                    }
                }),
            };
            if outcome.is_ok() {
                ready.push((reports.len(), (process.pid, process.identity)));
            }
            reports.push(Report {
                process: process.clone(),
                outcome: outcome.err().unwrap_or(Outcome::StillRunning),
            });
        }
        let targets: Vec<_> = ready.iter().map(|&(_, target)| target).collect();
        for ((report, _), sent) in ready
            .into_iter()
            .zip(terminate::quit_together(&targets, false))
        {
            match sent {
                Sent::Asked | Sent::Follows | Sent::Signalled(Ok(())) => waiting.push(Waiting {
                    report,
                    force: by_force,
                }),
                Sent::Signalled(Err(error)) => reports[report].outcome = failure(error),
            }
        }
    }

    let deadline = Instant::now() + GRACE;
    loop {
        waiting.retain(|wait| {
            let report = &mut reports[wait.report];
            let running = is_running(&report.process);
            if !running {
                report.outcome = Outcome::Quit;
            }
            running
        });
        if waiting.is_empty() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for wait in waiting.iter().filter(|wait| wait.force) {
        let report = &mut reports[wait.report];
        let Process { pid, identity, .. } = report.process;
        // Never a pid that now names another process: `signal` looks again.
        report.outcome = match sys::signal(pid, identity, libc::SIGKILL) {
            Ok(()) => Outcome::Quit,
            // It runs another program now, which was not listed.
            Err(SignalError::Gone) if is_running(&report.process) => Outcome::Skipped,
            Err(SignalError::Gone) => Outcome::Quit,
            Err(error) => failure(error),
        };
    }
    reports
}

fn failure(error: SignalError) -> Outcome {
    match error {
        SignalError::Gone => Outcome::Gone,
        SignalError::Denied => Outcome::Refused(Refusal::Denied),
        SignalError::Other(_) => Outcome::Failed,
    }
}

/// Whether the very process is still there. One that runs another program is
/// still the same process; a zombie is not running.
fn is_running(process: &Process) -> bool {
    sys::identity(process.pid).is_some_and(|now| now.unique_id == process.identity.unique_id)
        && sys::short_info(process.pid).is_some_and(|info| !info.zombie)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, with};
    use crate::test_support::{self, Orphan, Stdio};

    /// Runs an invented app whose signature is not read, as its broken
    /// declaration could name any other file.
    #[test]
    fn an_app_with_an_unread_signature_is_listed_and_not_ticked() {
        let root = crate::test_folder::TestFolder::new();
        let programs = root.join("Sealed.app/Contents/MacOS");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::write(root.join("Sealed.app/Contents/Info.plist"), "broken").unwrap();
        let program = programs.join("Sealed");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut child = test_support::spawn(
            std::process::Command::new(&program)
                .args([
                    "--exact",
                    "test_support::waits_for_input_to_close",
                    "--ignored",
                ])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null()),
        );
        // As the kernel gives it, so that it is not that of another run.
        let own = root.join("Sealed.app").canonicalize().unwrap();
        let found = read_unknown().into_iter().find(
            |item| matches!(&item.subject, Subject::App { bundle, .. } if own == std::path::Path::new(bundle)),
        );
        drop(child.stdin.take());
        let _ = child.wait();
        let found = found.expect("listed");
        assert_eq!(found.signature, None);
        assert_eq!(found.why, texts::WARN_TEMPORARY.to_string());
        let unread = texts::UNKNOWN_NOT_CHECKED.to_string();
        assert!(found.reasons.contains(&unread), "{}", found.reasons);
        assert!(!found.starts_ticked() && !found.may_be_forced());
    }

    fn item(orphan: &Orphan, abandoned: bool) -> Item {
        Item {
            subject: Subject::Process {
                process: Process {
                    pid: orphan.pid,
                    identity: orphan.identity,
                    name: "orphan".to_owned(),
                },
                abandoned,
            },
            owner: None,
            memory: None,
            reasons: String::new(),
            why: String::new(),
            path: None,
            signature: None,
            blocked: None,
        }
    }

    fn outcomes(items: &[Item]) -> Vec<Outcome> {
        quit(items, &Ignored::default())
            .into_iter()
            .map(|report| report.outcome)
            .collect()
    }

    #[test]
    fn only_the_abandoned_are_forced_and_only_the_ticked_are_quit() {
        let finder = Some("com.apple.finder");
        let gentle = test_support::spawn_orphan(finder, Stdio::ClosedPipes);
        let stubborn = |stdio| {
            test_support::spawn_orphan_with(finder, stdio, "test_support::stubborn_sleeper")
        };
        let forced = stubborn(Stdio::ClosedPipes);
        let asked = stubborn(Stdio::FileStdout);
        let changed = test_support::spawn_orphan(finder, Stdio::FileStdout);
        let left = test_support::spawn_orphan(finder, Stdio::ClosedPipes);
        let mut stale = item(&left, true);
        if let Subject::Process { process, .. } = &mut stale.subject {
            process.identity.unique_id = process.identity.unique_id.wrapping_add(1);
        }

        let items = [
            item(&gentle, true),
            item(&forced, true),
            item(&changed, true),
            stale,
            item(&asked, false),
            // Listed in two sections: told once.
            item(&gentle, false),
        ];
        assert_eq!(
            outcomes(&items),
            [
                Outcome::Quit,
                Outcome::Quit,
                Outcome::Skipped,
                Outcome::Skipped,
                Outcome::StillRunning,
            ]
        );
        let running = |orphan: &Orphan| sys::identity(orphan.pid) == Some(orphan.identity);
        let deadline = Instant::now() + Duration::from_secs(2);
        while running(&forced) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!running(&gentle));
        assert!(!running(&forced));
        assert!(running(&asked), "never forced");
        assert!(running(&changed), "no longer abandoned");
        assert!(running(&left), "not the process listed");
    }

    #[test]
    fn what_runs_another_program_by_then_is_left_alone() {
        let orphan = test_support::spawn_orphan_with(
            Some("com.apple.finder"),
            Stdio::ClosedPipes,
            "test_support::changing_sleeper",
        );
        assert_eq!(outcomes(&[item(&orphan, true)]), [Outcome::Skipped]);
        let now = sys::identity(orphan.pid).expect("still running");
        assert_eq!(now.unique_id, orphan.identity.unique_id);
        assert_ne!(now.version, orphan.identity.version);
    }

    #[test]
    fn what_has_exited_is_reported_as_gone() {
        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let item = item(&orphan, true);
        drop(orphan);
        assert_eq!(outcomes(&[item]), [Outcome::Gone]);
    }

    #[test]
    fn this_program_is_refused_even_if_ticked() {
        let pid = std::process::id() as pid_t;
        let process = Process {
            pid,
            identity: sys::identity(pid).expect("own identity"),
            name: "me".to_owned(),
        };
        let own = Item {
            subject: Subject::Process {
                process,
                abandoned: false,
            },
            owner: None,
            memory: None,
            reasons: String::new(),
            why: String::new(),
            path: None,
            signature: None,
            blocked: None,
        };
        assert_eq!(outcomes(&[own]), [Outcome::Refused(Refusal::SelfProcess)]);
    }

    #[test]
    fn leftovers_are_listed_once_and_only_the_abandoned_start_ticked() {
        let make = |pid, abandoned, blocked| Item {
            subject: Subject::Process {
                process: Process {
                    pid,
                    identity: Identity {
                        unique_id: pid as u64,
                        version: 1,
                    },
                    name: "tool".to_owned(),
                },
                abandoned,
            },
            owner: None,
            memory: None,
            reasons: String::new(),
            why: String::new(),
            path: None,
            signature: None,
            blocked,
        };
        let items = leftovers(
            vec![make(10, true, None), make(11, true, Some(Blocked::Zombie))],
            vec![make(10, false, None), make(12, false, None)],
        );
        let ticked: Vec<_> = items.iter().map(Item::starts_ticked).collect();
        assert_eq!(ticked, [true, false, false]);
        assert_eq!(items[2].key(), make(12, false, None).key());
    }

    #[test]
    fn a_group_of_identical_candidates_is_told_in_its_members() {
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        let pid = std::process::id() as pid_t;
        let candidate = |target, reason| candidates::Candidate {
            target,
            reasons: vec![reason],
            memory_bytes: None,
        };
        let found = [
            candidate(
                candidates::Target::Group {
                    name: "tool".to_owned(),
                    members: vec![(pid, 1, "tool".to_owned()), (2, 1, "tool".to_owned())],
                },
                Reason::IdenticalGroup,
            ),
            candidate(
                candidates::Target::Process {
                    pid,
                    start_ns: 1,
                    name: "tool".to_owned(),
                    group_name: "tool".to_owned(),
                },
                Reason::ParentExited,
            ),
        ];
        let items = candidate_items(&monitor, &found);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].reasons,
            "Parent app or terminal exited and its responsible process is gone; \
             one of 2 identical leftover processes"
        );
        assert!(!items[0].starts_ticked());
        // The test itself is never offered.
        assert_eq!(
            items[0].blocked,
            Some(Blocked::Refused(Refusal::SelfProcess))
        );
        with(Lang::Es, || {
            let items = candidate_items(&monitor, &found);
            assert!(items[0].reasons.starts_with("La app o el terminal"));
        });
    }

    #[test]
    fn a_leftover_names_its_app_as_the_table_does() {
        let orphan = test_support::spawn_orphan(Some("com.apple.Chess"), Stdio::ClosedPipes);
        app_names::with(
            |_| "Ajedrez".to_owned(),
            || {
                let mut monitor = Monitor::new();
                candidates::sample(&mut monitor);
                let process = monitor.process(orphan.pid).expect("orphan tracked");
                let items = abandoned(&monitor, std::iter::once(process));
                assert_eq!(items[0].owner.as_deref(), Some("Ajedrez"));
                assert_eq!(items[0].why, texts::left_by("Ajedrez"));
                assert!(items[0].reasons.contains("Ajedrez"));
                let safety = Safety::current();
                let (why, reasons) = (String::new(), String::new());
                let item = process_item(&monitor, process, false, why, reasons, &safety);
                assert_eq!(item.owner.as_deref(), Some("Ajedrez"));
            },
        );
    }

    #[test]
    fn a_section_quits_only_its_own_ticks() {
        let make = |pid: pid_t, abandoned, blocked| Item {
            subject: Subject::Process {
                process: Process {
                    pid,
                    identity: Identity {
                        unique_id: pid as u64,
                        version: 1,
                    },
                    name: "tool".to_owned(),
                },
                abandoned,
            },
            owner: None,
            memory: None,
            reasons: format!("All {pid} {abandoned}"),
            why: format!("why {pid} {abandoned}"),
            path: None,
            signature: None,
            blocked,
        };
        let abandoned = [make(10, true, None), make(11, true, None)];
        let unknown = unknown_rows(
            vec![
                make(11, false, None),
                make(20, false, None),
                make(21, false, Some(Blocked::Zombie)),
            ],
            &abandoned,
        );
        assert_eq!(unknown[0].why, "why 11 false");
        assert_eq!(unknown[0].reasons, "All 11 false. All 11 true");
        // In both sections: the same tick, and both rows warn of the force.
        assert!(unknown[0].may_be_forced());
        assert!(!unknown[1].may_be_forced());

        let ticks: HashSet<Key> = abandoned.iter().chain(&unknown).map(Item::key).collect();
        let pids = |items: Vec<Item>| -> Vec<pid_t> {
            let process = |item: Item| match item.subject {
                Subject::Process { process, .. } => process.pid,
                Subject::App { .. } => 0,
            };
            items.into_iter().map(process).collect()
        };
        assert_eq!(pids(ticked(&unknown, &ticks)), [11, 20]);
        assert_eq!(pids(ticked(&abandoned, &ticks)), [10, 11]);
        assert!(ticked(&unknown, &HashSet::from([abandoned[0].key()])).is_empty());
    }

    #[test]
    fn an_app_that_what_opened_monirust_has_joined_is_refused() {
        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        // Its own too: any other member may belong to a parallel test and end.
        let opener = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        let group = monitor
            .groups()
            .find(|group| group.members.contains(&orphan.pid))
            .expect("grouped with the app that started it");
        // Only the orphan is listed, so nothing else is quit if this fails.
        let app = Item {
            subject: Subject::App {
                name: group.name.to_string(),
                bundle: group.key.bundle().expect("an app").to_owned(),
                members: vec![Process {
                    pid: orphan.pid,
                    identity: orphan.identity,
                    name: "orphan".to_owned(),
                }],
            },
            ..item(&orphan, false)
        };
        assert!(group.members.contains(&opener.pid));
        let mut safety = Safety::current();
        safety.ancestors.insert(opener.pid);
        let reports = quit_as(&[app], &Ignored::default(), &safety);
        assert_eq!(reports[0].outcome, Outcome::Refused(Refusal::Ancestor));
        assert_eq!(sys::identity(orphan.pid), Some(orphan.identity));
    }
}
