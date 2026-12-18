//! Tracks the running processes and their groups from one sample to the next.
//!
//! What cannot change while a process lives (name, path, group) is read once,
//! when the process first appears. Each later sample costs one identity check
//! per process plus one usage read for those the kernel lets us read.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;

use libc::pid_t;

use crate::group::{self, Key, Kind, Process};
use crate::signature::SignatureCache;
use crate::sys::{self, CpuTicks, Identity, MemoryStats};

/// Stable for the life of a group; never reused.
pub type GroupId = u64;

pub struct TrackedProcess {
    pub pid: pid_t,
    pub uid: u32,
    pub name: String,
    pub path: Option<String>,
    pub group: GroupId,
    pub identity: Identity,
    /// CPU usage over the last interval, where 100 is one full core. `None`
    /// when the kernel denies access.
    pub cpu: Option<f32>,
    /// Physical footprint in bytes. `None` when the kernel denies access.
    pub memory: Option<u64>,
    /// Cumulative CPU time at the last sample.
    cpu_ns: u64,
    readable: bool,
    /// Sample in which the process was last seen.
    seen: u64,
}

pub struct TrackedGroup {
    pub id: GroupId,
    pub key: Key,
    pub name: String,
    pub members: Vec<pid_t>,
    /// Sums over the readable members.
    pub cpu: f32,
    pub memory: u64,
    /// Members whose CPU and memory the kernel would not disclose.
    pub unreadable: usize,
    /// Members with a CPU figure for the last interval.
    measured: usize,
    lowest_pid: pid_t,
}

impl TrackedGroup {
    pub fn kind(&self) -> Kind {
        self.key.kind()
    }

    fn any_readable(&self) -> bool {
        self.unreadable < self.members.len()
    }

    /// `None` when no member has a CPU figure: none is readable, or the
    /// sample was only a baseline (see [`Monitor::resume`]).
    pub fn readable_cpu(&self) -> Option<f32> {
        (self.measured > 0).then_some(self.cpu)
    }

    /// `None` when no member is readable.
    pub fn readable_memory(&self) -> Option<u64> {
        self.any_readable().then_some(self.memory)
    }
}

/// Machine-wide figures for the summary bar.
#[derive(Debug, Clone, Copy, Default)]
pub struct Summary {
    /// Shares of all CPU time over the last interval, in percent.
    pub cpu_user: f32,
    pub cpu_system: f32,
    pub cpu_idle: f32,
    pub memory: MemoryStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Cpu,
    Memory,
    Processes,
    Pid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub column: Column,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            column: Column::Memory,
            ascending: false,
        }
    }
}

/// Case-insensitive name filter; a number also matches that pid.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    needle: String,
    pid: Option<pid_t>,
}

impl Filter {
    pub fn new(text: &str) -> Self {
        let text = text.trim();
        Filter {
            needle: text.to_lowercase(),
            pid: text.parse().ok(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.needle.is_empty() {
            return true;
        }
        if name.is_ascii() && self.needle.is_ascii() {
            // No allocation on the common path.
            let needle = self.needle.as_bytes();
            name.as_bytes()
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle))
        } else {
            name.to_lowercase().contains(&self.needle)
        }
    }

    fn matches_process(&self, process: &TrackedProcess) -> bool {
        self.pid == Some(process.pid) || self.matches(&process.name)
    }
}

/// The two visibility options, independent of the search text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hidden {
    /// Hide the macOS group.
    pub macos: bool,
    /// Hide apps whose code is signed by Apple.
    pub apple: bool,
}

/// Rows the visibility options leave out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HiddenCounts {
    /// Processes in hidden groups.
    pub processes: usize,
    /// Hidden application groups.
    pub apps: usize,
}

/// A newcomer's state, kept apart from the [`Process`] used to group it.
struct Fresh {
    identity: Identity,
    cpu_ns: u64,
    readable: bool,
}

#[derive(Default)]
pub struct Monitor {
    uid: u32,
    pids: Vec<pid_t>,
    processes: HashMap<pid_t, TrackedProcess>,
    groups: HashMap<GroupId, TrackedGroup>,
    by_key: HashMap<Key, GroupId>,
    next_group: GroupId,
    /// Number of samples taken so far.
    generation: u64,
    sampled_at: u64,
    fresh: Vec<Process>,
    fresh_state: Vec<Fresh>,
    cpu_ticks: Option<CpuTicks>,
    summary: Summary,
    /// Signatures of app bundles, read at most once per bundle.
    signatures: RefCell<SignatureCache>,
    /// Set by [`Monitor::resume`]: the next sample is only a baseline.
    resuming: bool,
}

impl Monitor {
    pub fn new() -> Self {
        Monitor {
            uid: sys::current_uid(),
            next_group: 1,
            ..Monitor::default()
        }
    }

    /// Declares that sampling stopped for a while. The next [`refresh`] only
    /// sets the baseline for CPU figures: existing processes show none
    /// rather than their average over the whole pause, and the summary keeps
    /// its last shares. Memory figures are current as usual.
    ///
    /// [`refresh`]: Monitor::refresh
    pub fn resume(&mut self) {
        self.resuming = true;
    }

    /// Takes a new sample. CPU figures cover the time since the previous
    /// one; on the first, each process's average over its lifetime.
    pub fn refresh(&mut self) {
        let baseline = std::mem::take(&mut self.resuming);
        self.generation += 1;
        let generation = self.generation;
        let now = sys::now_ns();
        sys::list_pids(&mut self.pids);

        for index in 0..self.pids.len() {
            let pid = self.pids[index];
            // The process may have exited since the pid list was read.
            let Some(identity) = sys::identity(pid) else {
                continue;
            };
            match self.processes.get_mut(&pid) {
                Some(process) if process.identity == identity => {
                    process.seen = generation;
                    if process.readable {
                        update_usage(process, now, self.sampled_at, baseline);
                    }
                    continue;
                }
                // The pid was reused or the process ran `exec`.
                Some(_) => self.forget(pid),
                None => {}
            }
            self.discover(pid, identity, now, baseline);
        }

        let groups = &mut self.groups;
        self.processes.retain(|&pid, process| {
            let alive = process.seen == generation;
            if !alive {
                detach(groups, process.group, pid);
            }
            alive
        });
        self.adopt_fresh();
        self.groups.retain(|_, group| !group.members.is_empty());
        let groups = &self.groups;
        self.by_key.retain(|_, id| groups.contains_key(id));
        self.add_up();
        self.sample_system(baseline);
        self.sampled_at = now;
    }

    fn forget(&mut self, pid: pid_t) {
        if let Some(process) = self.processes.remove(&pid) {
            detach(&mut self.groups, process.group, pid);
        }
    }

    /// Reads what does not change for a newly seen process.
    fn discover(&mut self, pid: pid_t, identity: Identity, now: u64, baseline: bool) {
        let Some(info) = sys::short_info(pid) else {
            return;
        };
        let path = sys::path(pid);
        // The kernel name is cut at 15 bytes; the file name is complete.
        let name = path
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .filter(|file| !file.is_empty())
            .map_or(info.name, str::to_owned);
        let usage = sys::usage(pid);
        // A newcomer has no previous sample: average over its lifetime. Not
        // in a baseline sample, where it would be the only figure in a group
        // whose other members show none.
        let cpu = usage
            .as_ref()
            .filter(|_| !baseline)
            .map(|usage| rate(usage.cpu_ns, now.saturating_sub(usage.start_ns)));
        self.fresh_state.push(Fresh {
            identity,
            cpu_ns: usage.as_ref().map_or(0, |usage| usage.cpu_ns),
            readable: usage.is_some(),
        });
        self.fresh.push(Process {
            pid,
            ppid: info.ppid,
            uid: info.uid,
            name,
            path,
            responsible: sys::responsible_pid(pid),
            memory: usage.map(|usage| usage.footprint),
            cpu,
        });
    }

    /// Groups the processes found in this sample and starts tracking them.
    fn adopt_fresh(&mut self) {
        if self.fresh.is_empty() {
            return;
        }
        let apps = {
            let (processes, groups) = (&self.processes, &self.groups);
            let known = |pid| {
                let process = processes.get(&pid)?;
                Some(
                    groups
                        .get(&process.group)
                        .and_then(|group| group.key.bundle()),
                )
            };
            group::owning_apps(&self.fresh, &known)
        };
        let fresh = self.fresh.drain(..).zip(self.fresh_state.drain(..));
        for ((process, state), app) in fresh.zip(apps) {
            let key = group::key(&process, app, self.uid);
            let id = match self.by_key.get(&key) {
                Some(&id) => id,
                None => {
                    let id = self.next_group;
                    self.next_group += 1;
                    self.by_key.insert(key.clone(), id);
                    self.groups.insert(
                        id,
                        TrackedGroup {
                            id,
                            name: key.name(),
                            key,
                            members: Vec::new(),
                            cpu: 0.0,
                            memory: 0,
                            unreadable: 0,
                            measured: 0,
                            lowest_pid: 0,
                        },
                    );
                    id
                }
            };
            if let Some(group) = self.groups.get_mut(&id) {
                group.members.push(process.pid);
            }
            self.processes.insert(
                process.pid,
                TrackedProcess {
                    pid: process.pid,
                    uid: process.uid,
                    name: process.name,
                    path: process.path,
                    group: id,
                    identity: state.identity,
                    cpu: process.cpu,
                    memory: process.memory,
                    cpu_ns: state.cpu_ns,
                    readable: state.readable,
                    seen: self.generation,
                },
            );
        }
    }

    fn add_up(&mut self) {
        for group in self.groups.values_mut() {
            group.cpu = 0.0;
            group.memory = 0;
            group.unreadable = 0;
            group.measured = 0;
            group.lowest_pid = pid_t::MAX;
        }
        for process in self.processes.values() {
            let Some(group) = self.groups.get_mut(&process.group) else {
                continue;
            };
            if let Some(cpu) = process.cpu {
                group.cpu += cpu;
                group.measured += 1;
            }
            match process.memory {
                Some(memory) => group.memory += memory,
                None => group.unreadable += 1,
            }
            group.lowest_pid = group.lowest_pid.min(process.pid);
        }
    }

    fn sample_system(&mut self, baseline: bool) {
        if let Some(ticks) = sys::cpu_ticks() {
            // Since boot on the first sample, since the previous one after.
            let before = self.cpu_ticks.unwrap_or_default();
            if baseline && self.cpu_ticks.is_some() {
                // The shares would average the whole pause.
                self.cpu_ticks = Some(ticks);
                return self.sample_memory();
            }
            let user = ticks.user.wrapping_sub(before.user) + ticks.nice.wrapping_sub(before.nice);
            let system = ticks.system.wrapping_sub(before.system);
            let idle = ticks.idle.wrapping_sub(before.idle);
            let total = (user + system + idle).max(1) as f32;
            self.summary.cpu_user = user as f32 / total * 100.0;
            self.summary.cpu_system = system as f32 / total * 100.0;
            self.summary.cpu_idle = idle as f32 / total * 100.0;
            self.cpu_ticks = Some(ticks);
        }
        self.sample_memory();
    }

    fn sample_memory(&mut self) {
        if let Some(memory) = sys::memory_stats() {
            self.summary.memory = memory;
        }
    }

    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    pub fn process_count(&self) -> usize {
        self.processes.len()
    }

    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// Groups that are applications, as opposed to "macOS" or programs.
    pub fn app_count(&self) -> usize {
        self.groups
            .values()
            .filter(|group| group.kind() == Kind::App)
            .count()
    }

    pub fn group(&self, id: GroupId) -> Option<&TrackedGroup> {
        self.groups.get(&id)
    }

    pub fn process(&self, pid: pid_t) -> Option<&TrackedProcess> {
        self.processes.get(&pid)
    }

    /// Whether the group's own name passes `filter`, as opposed to only
    /// some of its processes.
    pub fn group_name_matches(&self, id: GroupId, filter: &Filter) -> bool {
        self.groups
            .get(&id)
            .is_some_and(|group| filter.matches(&group.name))
    }

    /// Fills `out` with the groups that pass `filter` and the visibility
    /// options, in `sort` order. Hidden groups stay hidden during a search.
    pub fn visible_groups(
        &self,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<GroupId>,
    ) {
        out.clear();
        out.extend(
            self.groups
                .values()
                .filter(|group| {
                    !self.is_hidden(group, hidden)
                        && (filter.matches(&group.name)
                            || group.members.iter().any(|pid| {
                                self.processes
                                    .get(pid)
                                    .is_some_and(|p| filter.matches_process(p))
                            }))
                })
                .map(|group| group.id),
        );
        out.sort_by(|a, b| compare_groups(&self.groups[a], &self.groups[b], sort));
    }

    /// How many processes and apps the visibility options hide, whatever the
    /// search text.
    pub fn hidden_counts(&self, hidden: Hidden) -> HiddenCounts {
        let mut counts = HiddenCounts::default();
        for group in self.groups.values() {
            if self.is_hidden(group, hidden) {
                counts.processes += group.members.len();
                if group.kind() == Kind::App {
                    counts.apps += 1;
                }
            }
        }
        counts
    }

    fn is_hidden(&self, group: &TrackedGroup, hidden: Hidden) -> bool {
        match group.kind() {
            Kind::System => hidden.macos,
            Kind::Other => false,
            Kind::App => {
                hidden.apple
                    && group
                        .key
                        .bundle()
                        .is_some_and(|bundle| self.signatures.borrow_mut().get(bundle).is_apple())
            }
        }
    }

    /// Fills `out` with the processes of group `id` shown under `filter`:
    /// all of them when the group name matches, else those that match.
    pub fn visible_members(&self, id: GroupId, sort: Sort, filter: &Filter, out: &mut Vec<pid_t>) {
        out.clear();
        let Some(group) = self.groups.get(&id) else {
            return;
        };
        let all = filter.matches(&group.name);
        out.extend(group.members.iter().copied().filter(|pid| {
            all || self
                .processes
                .get(pid)
                .is_some_and(|process| filter.matches_process(process))
        }));
        out.sort_by(|a, b| compare_processes(&self.processes[a], &self.processes[b], sort));
    }
}

fn update_usage(process: &mut TrackedProcess, now: u64, sampled_at: u64, baseline: bool) {
    match sys::usage(process.pid) {
        Some(usage) => {
            let since = sampled_at.max(usage.start_ns);
            let spent = usage.cpu_ns.saturating_sub(process.cpu_ns);
            process.cpu = (!baseline).then(|| rate(spent, now.saturating_sub(since)));
            process.cpu_ns = usage.cpu_ns;
            process.memory = Some(usage.footprint);
        }
        None => {
            // It changed owner (a setuid exec); stop asking.
            process.readable = false;
            process.cpu = None;
            process.memory = None;
        }
    }
}

/// CPU time spent over wall time elapsed, in percent of one core.
fn rate(spent_ns: u64, elapsed_ns: u64) -> f32 {
    if elapsed_ns == 0 {
        return 0.0;
    }
    (spent_ns as f64 / elapsed_ns as f64 * 100.0) as f32
}

fn detach(groups: &mut HashMap<GroupId, TrackedGroup>, id: GroupId, pid: pid_t) {
    if let Some(group) = groups.get_mut(&id)
        && let Some(index) = group.members.iter().position(|&member| member == pid)
    {
        group.members.swap_remove(index);
    }
}

/// Case-insensitive name order that does not allocate.
fn compare_names(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// Unreadable figures sort below every readable one.
fn compare_cpu(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.unwrap_or(-1.0).total_cmp(&b.unwrap_or(-1.0))
}

fn directed(order: Ordering, sort: Sort) -> Ordering {
    if sort.ascending {
        order
    } else {
        order.reverse()
    }
}

fn compare_groups(a: &TrackedGroup, b: &TrackedGroup, sort: Sort) -> Ordering {
    let order = match sort.column {
        Column::Name => compare_names(&a.name, &b.name),
        Column::Cpu => compare_cpu(a.readable_cpu(), b.readable_cpu()),
        Column::Memory => a.readable_memory().cmp(&b.readable_memory()),
        Column::Processes => a.members.len().cmp(&b.members.len()),
        Column::Pid => a.lowest_pid.cmp(&b.lowest_pid),
    };
    // Ties keep a fixed order so rows do not swap places between samples.
    directed(order, sort)
        .then_with(|| compare_names(&a.name, &b.name))
        .then(a.id.cmp(&b.id))
}

fn compare_processes(a: &TrackedProcess, b: &TrackedProcess, sort: Sort) -> Ordering {
    let order = match sort.column {
        Column::Name => compare_names(&a.name, &b.name),
        Column::Cpu => compare_cpu(a.cpu, b.cpu),
        Column::Memory => a.memory.cmp(&b.memory),
        Column::Processes | Column::Pid => a.pid.cmp(&b.pid),
    };
    directed(order, sort)
        .then_with(|| compare_names(&a.name, &b.name))
        .then(a.pid.cmp(&b.pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_ignores_case_and_matches_pids() {
        let filter = Filter::new(" Brave ");
        assert!(filter.matches("Brave Browser Helper"));
        assert!(filter.matches("brave"));
        assert!(!filter.matches("Safari"));
        assert!(Filter::new("ÉCLAIR").matches("éclair"));
        assert!(Filter::default().matches("anything"));
        assert_eq!(Filter::new("123").pid, Some(123));
    }

    #[test]
    fn tracks_this_process_across_samples() {
        let mut monitor = Monitor::new();
        monitor.refresh();
        let pid = std::process::id() as pid_t;
        let first = monitor.process(pid).expect("own process").identity;
        let group = monitor.process(pid).unwrap().group;
        monitor.refresh();
        let me = monitor.process(pid).expect("still tracked");
        assert_eq!(me.identity, first);
        assert_eq!(me.group, group, "the group is cached");
        assert!(me.memory.is_some() && me.cpu.is_some());
        assert!(monitor.group(group).unwrap().members.contains(&pid));

        // Every process sits in exactly one existing group.
        let members: usize = monitor.groups.values().map(|g| g.members.len()).sum();
        assert_eq!(members, monitor.process_count());
        assert!(monitor.summary().memory.physical > 0);
    }

    #[test]
    fn first_sample_after_a_pause_only_sets_the_baseline() {
        let mut monitor = Monitor::new();
        monitor.refresh();
        let pid = std::process::id() as pid_t;
        let group = monitor.process(pid).unwrap().group;

        monitor.resume();
        monitor.refresh();
        let me = monitor.process(pid).unwrap();
        assert_eq!(me.cpu, None, "no average over the pause");
        assert!(me.memory.is_some(), "memory is current");
        assert_eq!(monitor.group(group).unwrap().readable_cpu(), None);
        assert!(
            monitor.groups.values().all(|g| g.readable_cpu().is_none()),
            "no group shows a partial sum"
        );

        // The next sample measures from the baseline.
        monitor.refresh();
        assert!(monitor.process(pid).unwrap().cpu.is_some());
        assert!(monitor.group(group).unwrap().readable_cpu().is_some());
    }

    #[test]
    fn visible_lists_follow_filter_and_sort() {
        let mut monitor = Monitor::new();
        monitor.refresh();
        let mut groups = Vec::new();
        monitor.visible_groups(
            Sort::default(),
            &Filter::default(),
            Hidden::default(),
            &mut groups,
        );
        assert_eq!(groups.len(), monitor.group_count());
        let memory = |id: &GroupId| monitor.group(*id).unwrap().readable_memory();
        assert!(groups.windows(2).all(|w| memory(&w[0]) >= memory(&w[1])));

        let name = monitor
            .process(std::process::id() as pid_t)
            .unwrap()
            .name
            .clone();
        let filter = Filter::new(&name);
        monitor.visible_groups(Sort::default(), &filter, Hidden::default(), &mut groups);
        assert!(!groups.is_empty());
        let mut members = Vec::new();
        for &id in &groups {
            monitor.visible_members(id, Sort::default(), &filter, &mut members);
            assert!(!members.is_empty());
        }
    }

    fn fake_monitor() -> Monitor {
        let mut monitor = Monitor::default();
        let groups = [
            (1, Key::System, vec![1, 2, 3]),
            (2, Key::App("/bin/ls".to_owned()), vec![4]),
            (
                3,
                Key::App("/nonexistent/unsigned.app".to_owned()),
                vec![5, 6],
            ),
            (4, Key::Other("node".to_owned()), vec![7]),
        ];
        for (id, key, members) in groups {
            monitor.groups.insert(
                id,
                TrackedGroup {
                    id,
                    name: key.name(),
                    key,
                    members,
                    cpu: 0.0,
                    memory: 0,
                    unreadable: 0,
                    measured: 0,
                    lowest_pid: 0,
                },
            );
        }
        monitor
    }

    fn visible_names(monitor: &Monitor, filter: &Filter, hidden: Hidden) -> Vec<String> {
        let mut ids = Vec::new();
        monitor.visible_groups(Sort::default(), filter, hidden, &mut ids);
        ids.into_iter()
            .map(|id| monitor.group(id).unwrap().name.clone())
            .collect()
    }

    #[test]
    fn hide_options_hide_exactly_their_groups() {
        let monitor = fake_monitor();
        let all = visible_names(&monitor, &Filter::default(), Hidden::default());
        assert_eq!(all.len(), 4);
        assert_eq!(
            monitor.hidden_counts(Hidden::default()),
            HiddenCounts::default()
        );

        let macos = Hidden {
            macos: true,
            apple: false,
        };
        let names = visible_names(&monitor, &Filter::default(), macos);
        assert!(!names.contains(&"macOS".to_owned()));
        assert_eq!(names.len(), 3);
        assert_eq!(
            monitor.hidden_counts(macos),
            HiddenCounts {
                processes: 3,
                apps: 0
            }
        );

        // Hide Apple Apps hides the Apple-signed app, never the unsigned one
        // nor a program outside an app bundle.
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        let names = visible_names(&monitor, &Filter::default(), apple);
        assert!(!names.contains(&"ls".to_owned()));
        assert!(names.contains(&"unsigned".to_owned()));
        assert_eq!(names.len(), 3);
        assert_eq!(
            monitor.hidden_counts(apple),
            HiddenCounts {
                processes: 1,
                apps: 1
            }
        );

        let both = Hidden {
            macos: true,
            apple: true,
        };
        let names = visible_names(&monitor, &Filter::default(), both);
        assert_eq!(names.len(), 2);
        assert!(!names.contains(&"macOS".to_owned()));
        assert!(!names.contains(&"ls".to_owned()));
        assert_eq!(
            monitor.hidden_counts(both),
            HiddenCounts {
                processes: 4,
                apps: 1
            }
        );
    }

    #[test]
    fn hidden_groups_stay_hidden_during_a_search() {
        let monitor = fake_monitor();
        let hidden = Hidden {
            macos: true,
            apple: false,
        };
        assert!(visible_names(&monitor, &Filter::new("macOS"), hidden).is_empty());
        assert!(visible_names(&monitor, &Filter::new("macos"), hidden).is_empty());
        assert_eq!(
            visible_names(&monitor, &Filter::new("node"), hidden),
            ["node"]
        );
    }

    #[test]
    fn signatures_are_read_once_across_visibility_queries() {
        let mut monitor = Monitor::default();
        monitor.groups.insert(
            1,
            TrackedGroup {
                id: 1,
                name: "ls".to_owned(),
                key: Key::App("/bin/ls".to_owned()),
                members: vec![1],
                cpu: 0.0,
                memory: 0,
                unreadable: 0,
                measured: 0,
                lowest_pid: 0,
            },
        );
        let hidden = Hidden {
            macos: false,
            apple: true,
        };
        let mut groups = Vec::new();
        monitor.visible_groups(Sort::default(), &Filter::default(), hidden, &mut groups);
        assert!(groups.is_empty());
        assert_eq!(monitor.signatures.borrow().len(), 1);
        monitor.visible_groups(Sort::default(), &Filter::default(), hidden, &mut groups);
        monitor.hidden_counts(hidden);
        assert_eq!(monitor.signatures.borrow().len(), 1, "still read only once");
    }
}
