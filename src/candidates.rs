//! Rules for processes that could be cleaned up.
//!
//! Detection is a pure function over plain facts, so the command line can
//! feed it one sample and a later cleanup detector can reuse it.
//!
//! Candidates are:
//! - zombies;
//! - standalone processes whose parent app or terminal exited and whose
//!   responsible process is gone (reparented to launchd);
//! - groups of two or more identical standalone processes of this user that
//!   also meet another reason, keyed by executable path and arguments;
//! - standalone processes (never app processes) holding much memory with no
//!   CPU over the sample.

use std::collections::HashMap;

use std::time::Duration;

use libc::pid_t;

use crate::group::Kind;
use crate::lang::Text;
use crate::monitor::{Monitor, Needs};
use crate::sys;
use crate::texts;

/// Default memory floor for "holds much memory" (512 MB).
pub const HEAVY_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
/// Default CPU ceiling for "no CPU over the sample" (percent of one core).
pub const IDLE_CPU_PERCENT: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub heavy_memory_bytes: u64,
    pub idle_cpu_percent: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            heavy_memory_bytes: HEAVY_MEMORY_BYTES,
            idle_cpu_percent: IDLE_CPU_PERCENT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Zombie,
    ParentExited,
    IdenticalGroup,
    HighMemoryIdle,
}

impl Reason {
    /// Stable identifier used by the command line's JSON output.
    pub fn id(self) -> &'static str {
        match self {
            Reason::Zombie => "zombie",
            Reason::ParentExited => "parent_exited",
            Reason::IdenticalGroup => "identical_group",
            Reason::HighMemoryIdle => "high_memory_idle",
        }
    }

    /// Written once for the command line, which is always in English, and
    /// the window.
    pub fn text(self) -> Text {
        match self {
            Reason::Zombie => texts::CANDIDATE_ZOMBIE,
            Reason::ParentExited => texts::CANDIDATE_PARENT_EXITED,
            Reason::IdenticalGroup => texts::CANDIDATE_IDENTICAL,
            Reason::HighMemoryIdle => texts::CANDIDATE_MEMORY,
        }
    }

    pub fn description(self) -> &'static str {
        self.text().en
    }
}

/// What clean-up rules need to know about a process.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessFacts {
    pub pid: pid_t,
    /// Wall-clock start time in Unix nanoseconds; part of the process token.
    pub start_ns: u64,
    pub ppid: pid_t,
    pub name: String,
    /// Absolute path of the executable, when readable.
    pub path: Option<String>,
    /// Command-line arguments, when the kernel discloses them.
    pub arguments: Option<Vec<String>>,
    pub group_name: String,
    pub group_kind: Kind,
    pub uid: u32,
    pub zombie: bool,
    /// Whether the process macOS holds responsible for this one still
    /// exists. A launchd job, `ssh-agent` or app main process responsible
    /// for itself counts as alive.
    pub responsible_alive: bool,
    /// CPU usage over the sample, where 100 is one full core.
    pub cpu_percent: Option<f32>,
    /// Physical footprint in bytes.
    pub memory_bytes: Option<u64>,
}

/// What a candidate would act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Process {
        pid: pid_t,
        start_ns: u64,
        name: String,
        group_name: String,
    },
    Group {
        name: String,
        /// Members sorted by pid.
        members: Vec<(pid_t, u64, String)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub target: Target,
    pub reasons: Vec<Reason>,
    /// Bytes of memory that quitting the target would release, where readable.
    /// `None` when macOS does not disclose the figure.
    pub memory_bytes: Option<u64>,
}

/// Finds clean-up candidates among `processes` for the current user.
pub fn detect(
    processes: &[ProcessFacts],
    current_uid: u32,
    thresholds: Thresholds,
) -> Vec<Candidate> {
    let eligible: Vec<&ProcessFacts> = processes
        .iter()
        .filter(|process| {
            process.pid > 1 && process.uid == current_uid && process.group_kind != Kind::System
        })
        .collect();

    let mut candidates = Vec::new();
    // Standalone processes that already qualify for a reason other than
    // identical_group; only those may join an identical group.
    let mut qualifying: Vec<&ProcessFacts> = Vec::new();
    for process in &eligible {
        if process.zombie {
            candidates.push(Candidate {
                target: process_target(process),
                reasons: vec![Reason::Zombie],
                memory_bytes: process.memory_bytes,
            });
            continue;
        }
        let mut reasons = Vec::new();
        if process.group_kind == Kind::Other && process.ppid == 1 && !process.responsible_alive {
            reasons.push(Reason::ParentExited);
        }
        if process.group_kind == Kind::Other && is_heavy_and_idle(process, thresholds) {
            reasons.push(Reason::HighMemoryIdle);
        }
        if !reasons.is_empty() {
            qualifying.push(process);
            candidates.push(Candidate {
                target: process_target(process),
                reasons,
                memory_bytes: process.memory_bytes,
            });
        }
    }

    // Groups of identical standalone processes of the current user: same
    // executable path and arguments, and each member already qualifies for
    // another reason.
    let mut groups: HashMap<(String, Vec<String>), Vec<&ProcessFacts>> = HashMap::new();
    for process in &qualifying {
        if process.group_kind != Kind::Other {
            continue;
        }
        let (Some(path), Some(arguments)) = (process.path.as_deref(), process.arguments.as_deref())
        else {
            continue;
        };
        groups
            .entry((path.to_owned(), arguments.to_vec()))
            .or_default()
            .push(process);
    }
    for (_, mut members) in groups {
        if members.len() < 2 {
            continue;
        }
        members.sort_by_key(|process| process.pid);
        let name = members[0].name.clone();
        let memory_bytes = sum_memory(members.iter().map(|process| process.memory_bytes));
        candidates.push(Candidate {
            target: Target::Group {
                name,
                members: members
                    .iter()
                    .map(|process| (process.pid, process.start_ns, process.name.clone()))
                    .collect(),
            },
            reasons: vec![Reason::IdenticalGroup],
            memory_bytes,
        });
    }

    candidates.sort_by(|a, b| {
        b.memory_bytes
            .unwrap_or(0)
            .cmp(&a.memory_bytes.unwrap_or(0))
            .then_with(|| target_key(&a.target).cmp(&target_key(&b.target)))
    });
    candidates
}

/// Samples the machine for one second, for [`find`].
pub fn sample(monitor: &mut Monitor) {
    let needs = Needs {
        cpu: true,
        memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh(needs);
}

/// The clean-up candidates among the processes of a [`sample`]d monitor.
pub fn find(monitor: &Monitor, thresholds: Thresholds) -> Vec<Candidate> {
    let uid = sys::current_uid();
    let mut facts = Vec::new();
    for process in monitor.processes() {
        let Some(group) = monitor.group(process.group) else {
            continue;
        };
        let Some(info) = sys::short_info(process.pid) else {
            continue;
        };
        let Some(start_ns) = info.start_ns else {
            continue;
        };
        let standalone = process.uid == uid && group.kind() == Kind::Other && process.pid > 1;
        let (path, arguments) = if standalone && !info.zombie {
            (process.path.clone(), sys::arguments(process.pid))
        } else {
            (None, None)
        };
        let responsible_alive = if standalone && info.ppid == 1 {
            sys::responsible_alive(process.pid)
        } else {
            true
        };
        facts.push(ProcessFacts {
            pid: process.pid,
            start_ns,
            ppid: info.ppid,
            name: process.name.clone(),
            path,
            arguments,
            group_name: group.name.to_string(),
            group_kind: group.kind(),
            uid: process.uid,
            zombie: info.zombie,
            responsible_alive,
            cpu_percent: process.cpu,
            memory_bytes: process.memory,
        });
    }
    detect(&facts, uid, thresholds)
}

fn sum_memory(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    let mut readable = false;
    let mut total = 0u64;
    for bytes in values.flatten() {
        readable = true;
        total = total.saturating_add(bytes);
    }
    readable.then_some(total)
}

fn is_heavy_and_idle(process: &ProcessFacts, thresholds: Thresholds) -> bool {
    process
        .memory_bytes
        .is_some_and(|memory| memory >= thresholds.heavy_memory_bytes)
        && process
            .cpu_percent
            .is_some_and(|cpu| cpu <= thresholds.idle_cpu_percent)
}

fn process_target(process: &ProcessFacts) -> Target {
    Target::Process {
        pid: process.pid,
        start_ns: process.start_ns,
        name: process.name.clone(),
        group_name: process.group_name.clone(),
    }
}

/// Stable order key for sorting candidates with equal memory.
fn target_key(target: &Target) -> (pid_t, String, String) {
    match target {
        Target::Process {
            pid,
            name,
            group_name,
            ..
        } => (*pid, name.clone(), group_name.clone()),
        Target::Group { name, members } => (
            members.first().map_or(0, |(pid, _, _)| *pid),
            name.clone(),
            String::new(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u32 = 501;

    fn process(pid: pid_t, group_name: &str, group_kind: Kind) -> ProcessFacts {
        ProcessFacts {
            pid,
            start_ns: pid as u64 * 1_000,
            ppid: 100,
            name: group_name.to_owned(),
            path: Some(format!("/opt/homebrew/bin/{group_name}")),
            arguments: Some(vec![group_name.to_owned()]),
            group_name: group_name.to_owned(),
            group_kind,
            uid: ME,
            zombie: false,
            responsible_alive: true,
            cpu_percent: Some(10.0),
            memory_bytes: Some(10 * 1024 * 1024),
        }
    }

    fn thresholds() -> Thresholds {
        Thresholds {
            heavy_memory_bytes: 512 * 1024 * 1024,
            idle_cpu_percent: 0.1,
        }
    }

    fn reasons_for(process: &ProcessFacts) -> Vec<Candidate> {
        detect(std::slice::from_ref(process), ME, thresholds())
    }

    #[test]
    fn zombies_are_candidates_but_only_for_this_user() {
        let mut zombie = process(10, "node", Kind::Other);
        zombie.zombie = true;
        zombie.memory_bytes = Some(0);
        zombie.cpu_percent = None;
        let found = detect(&[zombie.clone()], ME, thresholds());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reasons, [Reason::Zombie]);
        assert!(matches!(found[0].target, Target::Process { pid: 10, .. }));

        zombie.memory_bytes = None;
        let found = detect(&[zombie.clone()], ME, thresholds());
        assert_eq!(found[0].memory_bytes, None);

        zombie.uid = 0;
        assert!(detect(&[zombie], ME, thresholds()).is_empty());
    }

    #[test]
    fn orphaned_standalone_processes_need_a_gone_responsible_process() {
        let mut orphan = process(20, "node", Kind::Other);
        orphan.ppid = 1;
        orphan.responsible_alive = false;
        let found = reasons_for(&orphan);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reasons, [Reason::ParentExited]);

        // A launchd job, agent or service is responsible for itself and is
        // still alive: never an orphan.
        orphan.responsible_alive = true;
        assert!(reasons_for(&orphan).is_empty());

        orphan.ppid = 99;
        orphan.responsible_alive = false;
        assert!(reasons_for(&orphan).is_empty());

        // System processes and app processes are not orphans in this sense.
        let mut system = process(21, "macOS", Kind::System);
        system.ppid = 1;
        system.responsible_alive = false;
        assert!(reasons_for(&system).is_empty());
        let mut app = process(22, "Brave Browser", Kind::App);
        app.ppid = 1;
        app.responsible_alive = false;
        assert!(reasons_for(&app).is_empty());
    }

    #[test]
    fn identical_leftover_groups_key_on_path_and_arguments_and_need_another_reason() {
        let mut first = process(30, "node", Kind::Other);
        first.ppid = 1;
        first.responsible_alive = false;
        let mut second = process(31, "node", Kind::Other);
        second.ppid = 1;
        second.responsible_alive = false;
        let found = detect(&[first.clone(), second.clone()], ME, thresholds());
        let group = found
            .iter()
            .find(|candidate| candidate.reasons == [Reason::IdenticalGroup])
            .expect("group candidate");
        assert_eq!(
            group.target,
            Target::Group {
                name: "node".to_owned(),
                members: vec![
                    (30, first.start_ns, "node".to_owned()),
                    (31, second.start_ns, "node".to_owned())
                ],
            }
        );
        assert_eq!(group.memory_bytes, Some(20 * 1024 * 1024));

        // One member alone is not a group.
        assert!(
            detect(std::slice::from_ref(&first), ME, thresholds())
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );

        // Same executable name but different arguments or paths: separate.
        let mut different_arguments = second.clone();
        different_arguments.arguments = Some(vec!["server.js".to_owned()]);
        let mut different_path = second.clone();
        different_path.path = Some("/usr/local/bin/node".to_owned());
        let found = detect(
            &[first.clone(), different_arguments, different_path],
            ME,
            thresholds(),
        );
        assert!(
            found
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );

        // A member that meets no other candidate reason does not join the
        // group, even with identical path and arguments.
        let mut not_abandoned = second.clone();
        not_abandoned.responsible_alive = true;
        not_abandoned.ppid = 100;
        not_abandoned.cpu_percent = Some(10.0);
        let found = detect(&[first.clone(), not_abandoned], ME, thresholds());
        assert!(
            found
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );

        // Another user's copy, a zombie or an app member does not form the group.
        let mut other_user = second.clone();
        other_user.uid = 0;
        let mut zombie = second.clone();
        zombie.zombie = true;
        let mut app = second;
        app.group_kind = Kind::App;
        let found = detect(&[first, other_user, zombie, app], ME, thresholds());
        assert!(
            found
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );
    }

    #[test]
    fn heavy_idle_processes_are_candidates_only_outside_apps() {
        let mut heavy = process(40, "server", Kind::Other);
        heavy.memory_bytes = Some(600 * 1024 * 1024);
        heavy.cpu_percent = Some(0.05);
        let found = reasons_for(&heavy);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reasons, [Reason::HighMemoryIdle]);
        assert_eq!(found[0].memory_bytes, Some(600 * 1024 * 1024));

        // Busy, small, unreadable, app or system processes are not.
        heavy.cpu_percent = Some(1.0);
        assert!(reasons_for(&heavy).is_empty());
        heavy.cpu_percent = Some(0.05);
        heavy.memory_bytes = Some(100 * 1024 * 1024);
        assert!(reasons_for(&heavy).is_empty());
        heavy.memory_bytes = Some(600 * 1024 * 1024);
        heavy.cpu_percent = None;
        assert!(reasons_for(&heavy).is_empty());
        heavy.cpu_percent = Some(0.05);
        heavy.memory_bytes = None;
        assert!(reasons_for(&heavy).is_empty());
        heavy.memory_bytes = Some(600 * 1024 * 1024);
        heavy.group_kind = Kind::App;
        assert!(reasons_for(&heavy).is_empty());
        heavy.group_kind = Kind::System;
        assert!(reasons_for(&heavy).is_empty());
    }

    #[test]
    fn reasons_combine_and_missing_memory_stays_null() {
        let mut high = process(50, "server", Kind::Other);
        high.ppid = 1;
        high.responsible_alive = false;
        high.memory_bytes = Some(1000);
        high.cpu_percent = Some(0.0);
        let tiny = Thresholds {
            heavy_memory_bytes: 1000,
            idle_cpu_percent: 0.0,
        };
        let found = detect(&[high], ME, tiny);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].reasons,
            [Reason::ParentExited, Reason::HighMemoryIdle]
        );

        // An orphan's unreadable memory is reported as null, not zero.
        let mut orphan = process(52, "server", Kind::Other);
        orphan.ppid = 1;
        orphan.responsible_alive = false;
        orphan.memory_bytes = None;
        let found = detect(&[orphan], ME, thresholds());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].memory_bytes, None);
    }

    #[test]
    fn reason_ids_are_stable() {
        assert_eq!(Reason::Zombie.id(), "zombie");
        assert_eq!(Reason::ParentExited.id(), "parent_exited");
        assert_eq!(Reason::IdenticalGroup.id(), "identical_group");
        assert_eq!(Reason::HighMemoryIdle.id(), "high_memory_idle");
        assert!(!Reason::Zombie.description().is_empty());
    }
}
