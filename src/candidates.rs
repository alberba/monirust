//! Rules for processes that could be cleaned up.
//!
//! Detection is a pure function over plain facts, so the command line can
//! feed it one sample and a later cleanup detector can reuse it.
//!
//! Candidates are:
//! - zombies;
//! - standalone processes whose parent app or terminal exited (reparented to
//!   launchd);
//! - groups of two or more identical standalone processes of this user;
//! - processes holding much memory with no CPU over the sample.

use std::collections::HashMap;

use libc::pid_t;

use crate::group::Kind;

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

    pub fn description(self) -> &'static str {
        match self {
            Reason::Zombie => "zombie process waiting to be reaped",
            Reason::ParentExited => "parent app or terminal exited",
            Reason::IdenticalGroup => "group of identical leftover processes",
            Reason::HighMemoryIdle => "holds much memory with no CPU over the sample",
        }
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
    pub group_name: String,
    pub group_kind: Kind,
    pub uid: u32,
    pub zombie: bool,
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
    pub memory_bytes: u64,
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
    for process in &eligible {
        if process.zombie {
            candidates.push(Candidate {
                target: process_target(process),
                reasons: vec![Reason::Zombie],
                memory_bytes: process.memory_bytes.unwrap_or(0),
            });
            continue;
        }
        let mut reasons = Vec::new();
        if process.ppid == 1 && process.group_kind == Kind::Other {
            reasons.push(Reason::ParentExited);
        }
        if is_heavy_and_idle(process, thresholds) {
            reasons.push(Reason::HighMemoryIdle);
        }
        if !reasons.is_empty() {
            candidates.push(Candidate {
                target: process_target(process),
                reasons,
                memory_bytes: process.memory_bytes.unwrap_or(0),
            });
        }
    }

    // Groups of identical standalone processes of the current user.
    let mut groups: HashMap<&str, Vec<&ProcessFacts>> = HashMap::new();
    for process in &eligible {
        if process.group_kind == Kind::Other && !process.zombie {
            groups
                .entry(process.group_name.as_str())
                .or_default()
                .push(process);
        }
    }
    for (name, mut members) in groups {
        if members.len() < 2 {
            continue;
        }
        members.sort_by_key(|process| process.pid);
        let memory_bytes = members
            .iter()
            .map(|process| process.memory_bytes.unwrap_or(0))
            .sum();
        candidates.push(Candidate {
            target: Target::Group {
                name: name.to_owned(),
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
            .cmp(&a.memory_bytes)
            .then_with(|| target_key(&a.target).cmp(&target_key(&b.target)))
    });
    candidates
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
            group_name: group_name.to_owned(),
            group_kind,
            uid: ME,
            zombie: false,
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

        zombie.uid = 0;
        assert!(detect(&[zombie], ME, thresholds()).is_empty());
    }

    #[test]
    fn orphaned_standalone_processes_are_candidates() {
        let mut orphan = process(20, "node", Kind::Other);
        orphan.ppid = 1;
        let found = reasons_for(&orphan);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reasons, [Reason::ParentExited]);

        orphan.ppid = 99;
        assert!(reasons_for(&orphan).is_empty());

        // System processes and app processes are not orphans in this sense.
        let mut system = process(21, "macOS", Kind::System);
        system.ppid = 1;
        assert!(reasons_for(&system).is_empty());
        let mut app = process(22, "Brave Browser", Kind::App);
        app.ppid = 1;
        assert!(reasons_for(&app).is_empty());
    }

    #[test]
    fn identical_leftover_groups_need_two_live_members() {
        let mut first = process(30, "node", Kind::Other);
        first.ppid = 1;
        let mut second = process(31, "node", Kind::Other);
        second.ppid = 1;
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
        assert_eq!(group.memory_bytes, 20 * 1024 * 1024);

        assert!(
            detect(std::slice::from_ref(&first), ME, thresholds())
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );

        // Another user's copy, a zombie or an app member does not form the group.
        let mut other_user = second.clone();
        other_user.uid = 0;
        other_user.ppid = 99;
        let mut zombie = second.clone();
        zombie.zombie = true;
        zombie.ppid = 99;
        let mut app = second;
        app.group_kind = Kind::App;
        app.ppid = 99;
        let found = detect(&[first, other_user, zombie, app], ME, thresholds());
        assert!(
            found
                .iter()
                .all(|candidate| candidate.reasons != [Reason::IdenticalGroup])
        );
    }

    #[test]
    fn heavy_idle_processes_are_candidates() {
        let mut heavy = process(40, "server", Kind::Other);
        heavy.memory_bytes = Some(600 * 1024 * 1024);
        heavy.cpu_percent = Some(0.05);
        let found = reasons_for(&heavy);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reasons, [Reason::HighMemoryIdle]);
        assert_eq!(found[0].memory_bytes, 600 * 1024 * 1024);

        // Busy, small, unreadable or system processes are not.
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
        heavy.group_kind = Kind::System;
        assert!(reasons_for(&heavy).is_empty());
    }

    #[test]
    fn reasons_combine_and_thresholds_are_configurable() {
        let mut high = process(50, "server", Kind::Other);
        high.ppid = 1;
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
