//! Tracks the running processes and their groups from one sample to the next.
//!
//! What cannot change while a process lives (name, path, group) is read once,
//! when the process first appears. Each later sample costs one identity check
//! per process plus one usage read for those the kernel lets us read.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use libc::pid_t;

use crate::abandoned::{self, DescriptorKind, IgnoreKey, Ignored};
use crate::app_names;
use crate::bundle;
use crate::busiest::App;
use crate::extensions::only_extensions;
use crate::format::{self, Power};
use crate::gpu::{self, Clients, Ledger};
use crate::group::{self, Key, Kind, Process};
use crate::known::{self, Area, Known};
use crate::naming;
use crate::nstat::{NetworkStatistics, ProcessTraffic};
use crate::project::{self, Finder, Found, Repository, Worktree};
use crate::signature::{Signature, SignatureCache};
use crate::sys::{
    self, Battery, CpuTicks, DiskStats, Identity, MemoryPressure, MemoryStats, NetworkTotals,
};

/// Stable for the life of a group; never reused.
pub type GroupId = u64;

/// Stable for the life of a project row; never reused. The same repository
/// has one per app that works in it, and so does each area of macOS.
pub type ProjectId = u64;

/// Samples between reads of a process's working folder (~10 s at the
/// two-second refresh interval), spread so each sample reads a few.
const FOLDER_RECHECK_SAMPLES: u64 = 5;

/// A repository and one of its worktrees.
type Work = (Rc<Repository>, Rc<Worktree>);

/// What puts a process in a project, and its worktree in a repository.
type Place = (Topic, Option<Rc<Worktree>>);

/// Longest line of ancestors followed.
const MAX_ANCESTORS: usize = 64;

/// Cumulative per-process traffic from the network manager, keyed by PID and
/// process identity.
type TrafficMap = HashMap<(pid_t, Identity), (u64, u64)>;

/// Samples between checks of a candidate orphan's descriptors and evidence
/// (~10 s at the two-second refresh interval).
const ABANDONED_RECHECK_SAMPLES: u64 = 5;

/// Refreshes to skip recreating the network manager after a query times out
/// (~10 s at the two-second refresh interval).
const NETWORK_BACKOFF_REFRESHES: u32 = 5;

/// Age of the first reading of a process at which the next refresh checks it,
/// once. That reading can come while macOS replaces the program the process
/// runs (see [`was_misread`]), which was seen to take up to 4 ms.
const SETTLE_NS: u64 = 100_000_000;

pub struct TrackedProcess {
    pub pid: pid_t,
    pub uid: u32,
    /// File name of the executable.
    pub name: String,
    /// What it runs, when that says more than `name` (see [`naming`]).
    running: Option<String>,
    /// The name shown while another process of its app that runs the same file
    /// is its parent.
    helper: Option<String>,
    pub path: Option<String>,
    /// What it does, for a macOS process we know, in whatever group it is.
    pub known: Option<&'static Known>,
    pub group: GroupId,
    /// Project the process works in, inside an app's group, or its area in
    /// the macOS group.
    pub project: Option<ProjectId>,
    /// Process of the same project whose row this one is folded in.
    pub holder: Option<pid_t>,
    /// Processes folded in this one's row.
    pub held: Vec<pid_t>,
    pub identity: Identity,
    /// When to check what was read of it, until that is done.
    check_at: Option<u64>,
    /// CPU usage over the last interval, where 100 is one full core. `None`
    /// when the kernel denies access or the view does not show it.
    pub cpu: Option<f32>,
    /// Cumulative CPU time in nanoseconds, when the current view shows it.
    pub cpu_time: Option<u64>,
    /// Number of threads in the process, when the current view shows it.
    pub threads: Option<u32>,
    /// Physical footprint in bytes. `None` when the kernel denies access or
    /// the view does not show it.
    pub memory: Option<u64>,
    /// Arguments after `argv[0]`, when the environment was read.
    pub args: Option<Vec<String>>,
    /// `__CFBundleIdentifier` from its environment, when read.
    pub bundle_id: Option<String>,
    /// Bundle path the identifier resolved to.
    pub starter_app: Option<String>,
    /// Start time on the [`sys::now_ns`] clock.
    pub started_ns: u64,
    /// Whether the process currently meets the abandoned conditions.
    pub abandoned: bool,
    /// Compressed memory in bytes, when the current view shows it and macOS
    /// lets monirust read it.
    pub compressed: Option<u64>,
    /// Cumulative bytes read from storage since the process started, when the
    /// current view shows disk figures and the kernel discloses them.
    pub bytes_read: Option<u64>,
    /// Cumulative bytes written to storage since the process started.
    pub bytes_written: Option<u64>,
    /// Bytes read per second over the last interval.
    pub read_rate: Option<f32>,
    /// Bytes written per second over the last interval.
    pub write_rate: Option<f32>,
    /// Cumulative bytes sent, when the Network view shows it and the private
    /// NetworkStatistics framework is available.
    pub network_sent: Option<u64>,
    /// Cumulative bytes received, when the Network view shows it.
    pub network_received: Option<u64>,
    /// Bytes sent per second over the last interval.
    pub network_sent_rate: Option<f32>,
    /// Bytes received per second over the last interval.
    pub network_received_rate: Option<f32>,
    /// Average power over the last interval, in watts. `None` when macOS does
    /// not disclose the energy counter, the view does not show it, or there
    /// is no earlier reading of this process to measure from.
    pub power: Option<f32>,
    /// Share of the GPU used over the last interval, where 100 is all of it.
    /// `None` when macOS does not say, the view does not show it or there is
    /// no earlier reading to measure from. A process that does not use the GPU
    /// has 0.
    pub gpu: Option<f32>,
    /// GPU time in nanoseconds, with that of the clients seen to close.
    pub gpu_time: Option<u64>,
    /// Its GPU clients, kept while other views are shown.
    gpu_ledger: Ledger,
    /// Whether the process holds a power assertion that prevents system
    /// sleep, known for every process whoever owns it. `None` when the view
    /// does not show it or macOS does not answer.
    pub preventing_sleep: Option<bool>,
    /// Whether per-process network figures are disclosed for this process
    /// (the current user's processes, or one the framework reported). Used
    /// for the group unreadable count while the Network view is shown.
    pub network_readable: bool,
    /// Counters at the previous sample, for the next interval's rate.
    network_sent_prev: u64,
    network_received_prev: u64,
    /// Whether the previous sample held cumulative network counters for this
    /// process (false for a new process or after the view was left).
    network_seen: bool,
    /// Cumulative CPU time at the last sample.
    cpu_ns: u64,
    /// Cumulative disk bytes at the last sample.
    disk_bytes_read: u64,
    disk_bytes_written: u64,
    /// Cumulative energy at the last sample, if that sample read it.
    energy_nj: Option<u64>,
    /// Whether the kernel lets monirust read this process's usage at all.
    readable: bool,
    /// Sample in which the process was last seen.
    seen: u64,
    /// Parent pid at the last read.
    ppid: pid_t,
    /// Identity of the parent when `ppid` was last verified; `None` when its
    /// parent is launchd or was not tracked.
    parent_identity: Option<Identity>,
    /// Repository containing its own working folder, and which of its
    /// worktrees.
    repository: Option<Work>,
    /// What is checked out where it works, by its own folder or an ancestor's.
    /// Only known when its project spans several worktrees.
    branch: Option<Rc<str>>,
    /// Whether the working folder was ever asked for.
    folder_read: bool,
    /// Whether the environment and arguments were read for this process.
    strings_read: bool,
    /// Sample in which abandonment was last evaluated; 0 means due now.
    abandoned_checked: u64,
    /// The standard descriptors can never be abandoned (a file, terminal,
    /// `/dev/null` or a missing descriptor), so this process needs no
    /// further checking.
    descriptors_ruled_out: bool,
}

/// Whether to read the arguments and environment of a process of our user:
/// it may need attribution (not in an app bundle), may be abandoned (its
/// parent is launchd), may run a script that names it (Python lives in a
/// bundle of its own) or may be one of an app's helpers, named after its role.
/// What is read for a name changes nothing else: the bundle a process lives in
/// decides its group first, and only a child of launchd can be abandoned.
fn needs_strings(name: &str, path: Option<&str>, ppid: pid_t) -> bool {
    ppid == 1
        || naming::is_interpreter(name)
        || path.is_none_or(|path| {
            group::user_facing_bundle(path).is_none() || naming::is_app_helper(name, path)
        })
}

impl TrackedProcess {
    /// Name shown for the process: what it runs, or else its executable.
    /// Private script names can appear here, so it never leaves the Mac.
    pub fn display_name(&self) -> &str {
        let better = self.helper.as_deref().or(self.running.as_deref());
        better.unwrap_or(&self.name)
    }

    /// The branch checked out where it works, or the short commit, when others
    /// of its project work in another worktree. Private, like a script's name.
    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    /// The name to send when searching the web: always the executable's, as a
    /// script's can be private.
    pub fn web_search_name(&self) -> &str {
        &self.name
    }

    /// Whether it is a shell with no script of its own: it holds nothing, or
    /// the shell of a terminal tab would hide the tool started from it.
    fn is_bare_shell(&self) -> bool {
        // By the name shown: xonsh is itself a script that Python runs.
        naming::is_shell(self.display_name())
    }

    /// Tooltip and sheet reason when this process is abandoned.
    pub fn abandoned_reason(&self, now_ns: u64) -> Option<String> {
        if !self.abandoned {
            return None;
        }
        let app = self
            .starter_app
            .as_deref()
            .map(app_names::shown)
            .or(self.bundle_id.as_deref().map(Cow::Borrowed))?;
        let running = now_ns.saturating_sub(self.started_ns) / 1_000_000_000;
        Some(abandoned::reason(&app, running))
    }

    fn ignore_key(&self) -> Option<IgnoreKey> {
        let path = self.path.as_ref()?;
        let args = self.args.as_ref()?;
        Some(IgnoreKey::new(path.clone(), args.iter().cloned()))
    }
}

pub struct TrackedGroup {
    pub id: GroupId,
    pub key: Key,
    /// The name of its file, for an app, whatever the language.
    pub name: Rc<str>,
    /// The name to show in the window: see [`app_names`]. Shared with the
    /// points of the history graphs that remember it.
    pub shown_name: Rc<str>,
    pub members: Vec<pid_t>,
    /// Whether it is an app that is not open: macOS only runs its widgets or
    /// other extensions.
    pub only_extensions: bool,
    /// Sums over the readable members.
    pub cpu: f32,
    pub cpu_time: u64,
    pub threads: u64,
    pub memory: u64,
    pub compressed: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub read_rate: f32,
    pub write_rate: f32,
    pub network_sent: u64,
    pub network_received: u64,
    pub network_sent_rate: f32,
    pub network_received_rate: f32,
    /// Average power in watts.
    pub power: f32,
    /// Share of the GPU, where 100 is all of it.
    pub gpu: f32,
    pub gpu_time: u64,
    /// Whether any member prevents system sleep.
    pub preventing_sleep: Option<bool>,
    /// Members whose usage the kernel would not disclose.
    pub unreadable: usize,
    /// Members with a CPU figure for the last interval.
    measured: usize,
    memory_readable: usize,
    cpu_time_readable: usize,
    threads_readable: usize,
    compressed_readable: usize,
    bytes_read_readable: usize,
    bytes_written_readable: usize,
    read_rate_measured: usize,
    write_rate_measured: usize,
    network_readable: usize,
    network_rate_readable: usize,
    power_measured: usize,
    gpu_measured: usize,
    gpu_time_readable: usize,
    lowest_pid: pid_t,
}

/// The name to show for the group of `key`, called `name`.
fn shown_name(key: &Key, name: &Rc<str>) -> Rc<str> {
    match key.bundle().map(app_names::shown) {
        Some(shown) if *shown != **name => shown.into(),
        _ => Rc::clone(name),
    }
}

impl TrackedGroup {
    /// Whether `filter` finds it by the name shown or by that of its file.
    fn matches(&self, filter: &Filter) -> bool {
        filter.matches(&self.shown_name) || filter.matches(&self.name)
    }

    pub fn kind(&self) -> Kind {
        self.key.kind()
    }

    /// `None` when no member has a CPU figure: none is readable, or the
    /// sample was only a baseline (see [`Monitor::resume`]).
    pub fn readable_cpu(&self) -> Option<f32> {
        (self.measured > 0).then_some(self.cpu)
    }

    /// `None` when no member is readable.
    pub fn readable_memory(&self) -> Option<u64> {
        (self.memory_readable > 0).then_some(self.memory)
    }

    /// `None` when no member's CPU time is readable.
    pub fn readable_cpu_time(&self) -> Option<u64> {
        (self.cpu_time_readable > 0).then_some(self.cpu_time)
    }

    /// `None` when no member's thread count is readable.
    pub fn readable_threads(&self) -> Option<u64> {
        (self.threads_readable > 0).then_some(self.threads)
    }

    /// `None` when no member's compressed memory is readable.
    pub fn readable_compressed(&self) -> Option<u64> {
        (self.compressed_readable > 0).then_some(self.compressed)
    }

    /// `None` when no member's bytes read are readable.
    pub fn readable_bytes_read(&self) -> Option<u64> {
        (self.bytes_read_readable > 0).then_some(self.bytes_read)
    }

    /// `None` when no member's bytes written are readable.
    pub fn readable_bytes_written(&self) -> Option<u64> {
        (self.bytes_written_readable > 0).then_some(self.bytes_written)
    }

    /// `None` when no member has a read rate for the last interval.
    pub fn readable_read_rate(&self) -> Option<f32> {
        (self.read_rate_measured > 0).then_some(self.read_rate)
    }

    /// `None` when no member has a write rate for the last interval.
    pub fn readable_write_rate(&self) -> Option<f32> {
        (self.write_rate_measured > 0).then_some(self.write_rate)
    }

    /// `None` when no member's network traffic is readable.
    pub fn readable_network_sent(&self) -> Option<u64> {
        (self.network_readable > 0).then_some(self.network_sent)
    }

    pub fn readable_network_received(&self) -> Option<u64> {
        (self.network_readable > 0).then_some(self.network_received)
    }

    /// `None` when no member has a network rate for the last interval.
    pub fn readable_network_sent_rate(&self) -> Option<f32> {
        (self.network_rate_readable > 0).then_some(self.network_sent_rate)
    }

    pub fn readable_network_received_rate(&self) -> Option<f32> {
        (self.network_rate_readable > 0).then_some(self.network_received_rate)
    }

    /// `None` when no member has a power figure for the last interval.
    pub fn readable_power(&self) -> Option<f32> {
        (self.power_measured > 0).then_some(self.power)
    }

    /// `None` when no member has a GPU figure for the last interval.
    pub fn readable_gpu(&self) -> Option<f32> {
        (self.gpu_measured > 0).then_some(self.gpu)
    }

    /// `None` when no member's GPU time is known.
    pub fn readable_gpu_time(&self) -> Option<u64> {
        (self.gpu_time_readable > 0).then_some(self.gpu_time)
    }
}

/// What the processes of a project have in common.
#[derive(Debug, Clone)]
pub enum Topic {
    /// The repository they work in, in an app's group.
    Repository(Rc<Repository>),
    /// What they do, in the macOS group.
    Area(Area),
}

/// What tells the projects of a group apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TopicKey {
    Repository(String),
    Area(Area),
}

/// The processes of one app that work in one repository, or those of macOS
/// in one area.
pub struct TrackedProject {
    pub id: ProjectId,
    pub group: GroupId,
    /// Repository name, with part of its path when another project of the
    /// app has the same name; an area's, in the window's language.
    pub name: String,
    pub topic: Topic,
    pub members: Vec<pid_t>,
    /// The worktrees its processes work in, and who does in each. Told apart
    /// by their branch when there are several.
    worktrees: Vec<(Rc<Worktree>, Vec<pid_t>)>,
}

impl TrackedProject {
    pub fn repository(&self) -> Option<&Repository> {
        match &self.topic {
            Topic::Repository(repository) => Some(repository),
            Topic::Area(_) => None,
        }
    }

    pub fn area(&self) -> Option<Area> {
        match self.topic {
            Topic::Repository(_) => None,
            Topic::Area(area) => Some(area),
        }
    }
}

/// A row directly under a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Member {
    Project(ProjectId),
    Process(pid_t),
}

/// A row at the top level of the window's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TopRow {
    Group(GroupId),
    /// The one that gathers the apps of which only extensions are running.
    Extensions,
}

/// Whole-machine disk figures: bytes since boot and bytes per second over
/// the last full sample interval.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DiskSummary {
    /// Bytes read since boot, when IOKit provides block-storage statistics.
    pub bytes_read: Option<u64>,
    /// Bytes written since boot, when IOKit provides block-storage statistics.
    pub bytes_written: Option<u64>,
    /// Bytes read per second over the last full interval.
    pub read_rate: Option<f32>,
    /// Bytes written per second over the last full interval.
    pub write_rate: Option<f32>,
}

/// Machine-wide network totals and rates for the summary panel and graph.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NetworkSummary {
    /// Cumulative bytes sent since boot on non-loopback interfaces.
    pub sent: u64,
    /// Cumulative bytes received since boot on non-loopback interfaces.
    pub received: u64,
    /// Bytes per second over the last full interval; `None` when the sample
    /// is only a baseline after a pause or view switch.
    pub sent_rate: Option<f32>,
    pub received_rate: Option<f32>,
}

/// Power of the processes macOS discloses it for, which is not the power of
/// the whole machine.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PowerSummary {
    /// Processes whose energy counter macOS lets monirust read.
    pub readable: usize,
    /// Their summed average power over the last interval, in watts; `None`
    /// when no process has a figure, as in a baseline sample.
    pub watts: Option<f32>,
}

/// What the whole machine does with the GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpuSummary {
    /// Share used by all the processes over the last interval, from 0 to 100;
    /// `None` without a reading before, or when that of any is unknown.
    pub usage: Option<f32>,
    /// Processes with a client of the GPU open.
    pub processes: Option<usize>,
}

/// Machine-wide figures for the summary bar.
#[derive(Debug, Clone, Copy, Default)]
pub struct Summary {
    /// Shares of all CPU time over the last interval, in percent.
    pub cpu_user: f32,
    pub cpu_system: f32,
    pub cpu_idle: f32,
    pub memory: MemoryStats,
    /// Memory pressure level sampled with the memory figures.
    pub pressure: MemoryPressure,
    /// Percent of memory the system reports as free, from
    /// `kern.memorystatus_level`; `None` when unavailable.
    pub pressure_free_percent: Option<f32>,
    /// Which of the figures in this sample are fresh: interval figures
    /// measured over a full interval since the previous sample (not only a
    /// baseline or rates kept from before), and instantaneous figures read
    /// in this sample. Graphs check this per source before recording a point.
    pub fresh: Needs,
    /// Threads running on the whole machine, when the view shows them.
    pub threads: Option<u64>,
    /// Whole-machine disk figures, when the view shows them.
    pub disk: DiskSummary,
    /// Whole-machine network totals and rates.
    pub network: NetworkSummary,
    /// Summed power of the readable processes, when the view shows it.
    pub power: PowerSummary,
    /// The GPU, when the view shows it.
    pub gpu: GpuSummary,
    /// The internal battery; `None` on a Mac without one.
    pub battery: Option<Battery>,
}

/// Figures a view displays. [`Monitor::refresh`] reads only these.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Needs {
    /// Per-process CPU percentage (from the usage read).
    pub cpu: bool,
    /// Per-process cumulative CPU time (from the usage read).
    pub cpu_time: bool,
    /// Per-process thread count (one extra `proc_pidinfo` call).
    pub threads: bool,
    /// Per-process physical footprint (from the usage read).
    pub memory: bool,
    /// Per-process compressed memory (one extra task info read).
    pub compressed: bool,
    /// Whole-machine CPU split.
    pub system_cpu: bool,
    /// Whole-machine memory figures.
    pub system_memory: bool,
    /// Whole-machine thread count.
    pub system_threads: bool,
    /// Per-process bytes read and written and their rates (from the usage
    /// read).
    pub disk: bool,
    /// Whole-machine disk totals and rates from IOKit block-storage
    /// statistics.
    pub system_disk: bool,
    /// Per-process network bytes sent and received (private framework).
    pub network: bool,
    /// Whole-machine network totals and rates.
    pub system_network: bool,
    /// Per-process average power (from the usage read, with the flavor that
    /// carries the energy counter).
    pub energy: bool,
    /// Which processes prevent system sleep (one IOKit call per sample).
    pub sleep: bool,
    /// Summed power of the readable processes; needs `energy` too.
    pub system_power: bool,
    /// Battery charge and remaining time (IOPowerSources).
    pub battery: bool,
    /// Per-process GPU use and time (one registry entry for each client).
    pub gpu: bool,
    /// Share of the GPU used by all the processes (one registry entry for each
    /// client, but no list of processes).
    pub system_gpu: bool,
}

impl Needs {
    pub const NONE: Self = Self {
        cpu: false,
        cpu_time: false,
        threads: false,
        memory: false,
        compressed: false,
        system_cpu: false,
        system_memory: false,
        system_threads: false,
        disk: false,
        system_disk: false,
        network: false,
        system_network: false,
        energy: false,
        sleep: false,
        system_power: false,
        battery: false,
        gpu: false,
        system_gpu: false,
    };

    pub const fn union(self, other: Self) -> Self {
        Self {
            cpu: self.cpu || other.cpu,
            cpu_time: self.cpu_time || other.cpu_time,
            threads: self.threads || other.threads,
            memory: self.memory || other.memory,
            compressed: self.compressed || other.compressed,
            system_cpu: self.system_cpu || other.system_cpu,
            system_memory: self.system_memory || other.system_memory,
            system_threads: self.system_threads || other.system_threads,
            disk: self.disk || other.disk,
            system_disk: self.system_disk || other.system_disk,
            network: self.network || other.network,
            system_network: self.system_network || other.system_network,
            energy: self.energy || other.energy,
            sleep: self.sleep || other.sleep,
            system_power: self.system_power || other.system_power,
            battery: self.battery || other.battery,
            gpu: self.gpu || other.gpu,
            system_gpu: self.system_gpu || other.system_gpu,
        }
    }

    /// Whether any per-process figure comes from `proc_pid_rusage`.
    pub fn reads_usage(self) -> bool {
        self.cpu || self.cpu_time || self.memory || self.disk || self.energy
    }

    /// Whether every figure set in `required` is also set in `self`.
    pub const fn includes(self, required: Self) -> bool {
        (!required.cpu || self.cpu)
            && (!required.cpu_time || self.cpu_time)
            && (!required.threads || self.threads)
            && (!required.memory || self.memory)
            && (!required.compressed || self.compressed)
            && (!required.system_cpu || self.system_cpu)
            && (!required.system_memory || self.system_memory)
            && (!required.system_threads || self.system_threads)
            && (!required.disk || self.disk)
            && (!required.system_disk || self.system_disk)
            && (!required.network || self.network)
            && (!required.system_network || self.system_network)
            && (!required.energy || self.energy)
            && (!required.sleep || self.sleep)
            && (!required.system_power || self.system_power)
            && (!required.battery || self.battery)
            && (!required.gpu || self.gpu)
            && (!required.system_gpu || self.system_gpu)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Cpu,
    CpuTime,
    Threads,
    Memory,
    CompressedMemory,
    BytesWritten,
    BytesRead,
    WriteRate,
    ReadRate,
    SentBytes,
    ReceivedBytes,
    SentRate,
    ReceivedRate,
    Power,
    PreventingSleep,
    Gpu,
    GpuTime,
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
        self.pid == Some(process.pid)
            || self.matches(&process.name)
            || process.branch().is_some_and(|branch| self.matches(branch))
            || self.matches(process.display_name())
    }
}

/// The two visibility options, independent of the search text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hidden {
    /// Hide the macOS group.
    pub macos: bool,
    /// Hide Apple-signed apps and, inside them, Apple-signed processes.
    pub apple: bool,
}

/// Rows the visibility options leave out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HiddenCounts {
    /// Processes hidden by the options.
    pub processes: usize,
    /// Application groups hidden entirely.
    pub apps: usize,
}

/// Figures of a group over its visible members.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GroupFigures {
    /// Visible processes.
    pub members: usize,
    /// Visible members whose usage the kernel would not disclose.
    pub unreadable: usize,
    pub cpu: f32,
    pub cpu_time: u64,
    pub threads: u64,
    pub memory: u64,
    pub compressed: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub read_rate: f32,
    pub write_rate: f32,
    pub network_sent: u64,
    pub network_received: u64,
    pub network_sent_rate: f32,
    pub network_received_rate: f32,
    /// Average power in watts.
    pub power: f32,
    /// Share of the GPU, where 100 is all of it.
    pub gpu: f32,
    pub gpu_time: u64,
    /// Whether any member prevents system sleep.
    pub preventing_sleep: Option<bool>,
    measured: usize,
    memory_readable: usize,
    cpu_time_readable: usize,
    threads_readable: usize,
    compressed_readable: usize,
    bytes_read_readable: usize,
    bytes_written_readable: usize,
    read_rate_measured: usize,
    write_rate_measured: usize,
    network_readable: usize,
    network_rate_readable: usize,
    power_measured: usize,
    gpu_measured: usize,
    gpu_time_readable: usize,
    lowest_pid: pid_t,
}

impl GroupFigures {
    fn empty() -> Self {
        GroupFigures {
            lowest_pid: pid_t::MAX,
            ..GroupFigures::default()
        }
    }

    /// Adds one visible process.
    fn add(&mut self, process: &TrackedProcess, unreadable: bool) {
        self.members += 1;
        if unreadable {
            self.unreadable += 1;
        }
        if let Some(cpu) = process.cpu {
            self.cpu += cpu;
            self.measured += 1;
        }
        if let Some(cpu_time) = process.cpu_time {
            self.cpu_time += cpu_time;
            self.cpu_time_readable += 1;
        }
        if let Some(threads) = process.threads {
            self.threads += u64::from(threads);
            self.threads_readable += 1;
        }
        if let Some(memory) = process.memory {
            self.memory += memory;
            self.memory_readable += 1;
        }
        if let Some(compressed) = process.compressed {
            self.compressed += compressed;
            self.compressed_readable += 1;
        }
        if let Some(bytes) = process.bytes_read {
            self.bytes_read = self.bytes_read.saturating_add(bytes);
            self.bytes_read_readable += 1;
        }
        if let Some(bytes) = process.bytes_written {
            self.bytes_written = self.bytes_written.saturating_add(bytes);
            self.bytes_written_readable += 1;
        }
        if let Some(rate) = process.read_rate {
            self.read_rate += rate;
            self.read_rate_measured += 1;
        }
        if let Some(rate) = process.write_rate {
            self.write_rate += rate;
            self.write_rate_measured += 1;
        }
        if let (Some(sent), Some(received)) = (process.network_sent, process.network_received) {
            self.network_sent += sent;
            self.network_received += received;
            self.network_readable += 1;
        }
        if let Some(rate) = process.network_sent_rate {
            self.network_sent_rate += rate;
            self.network_rate_readable += 1;
        }
        if let Some(rate) = process.network_received_rate {
            self.network_received_rate += rate;
        }
        if let Some(power) = process.power {
            self.power += power;
            self.power_measured += 1;
        }
        if let Some(gpu) = process.gpu {
            self.gpu += gpu;
            self.gpu_measured += 1;
        }
        if let Some(time) = process.gpu_time {
            self.gpu_time = self.gpu_time.saturating_add(time);
            self.gpu_time_readable += 1;
        }
        // `None` < `Some(false)` < `Some(true)`: yes if any member does.
        self.preventing_sleep = self.preventing_sleep.max(process.preventing_sleep);
        self.lowest_pid = self.lowest_pid.min(process.pid);
    }

    /// `None` when no visible member has a CPU figure.
    pub fn readable_cpu(&self) -> Option<f32> {
        (self.measured > 0).then_some(self.cpu)
    }

    /// `None` when no visible member has a CPU time figure.
    pub fn readable_cpu_time(&self) -> Option<u64> {
        (self.cpu_time_readable > 0).then_some(self.cpu_time)
    }

    /// `None` when no visible member's thread count is readable.
    pub fn readable_threads(&self) -> Option<u64> {
        (self.threads_readable > 0).then_some(self.threads)
    }

    /// `None` when no visible member is readable.
    pub fn readable_memory(&self) -> Option<u64> {
        (self.memory_readable > 0).then_some(self.memory)
    }

    /// `None` when no visible member's compressed memory is readable.
    pub fn readable_compressed(&self) -> Option<u64> {
        (self.compressed_readable > 0).then_some(self.compressed)
    }

    /// `None` when no visible member's bytes read are readable.
    pub fn readable_bytes_read(&self) -> Option<u64> {
        (self.bytes_read_readable > 0).then_some(self.bytes_read)
    }

    /// `None` when no visible member's bytes written are readable.
    pub fn readable_bytes_written(&self) -> Option<u64> {
        (self.bytes_written_readable > 0).then_some(self.bytes_written)
    }

    /// `None` when no visible member has a read rate for the last interval.
    pub fn readable_read_rate(&self) -> Option<f32> {
        (self.read_rate_measured > 0).then_some(self.read_rate)
    }

    /// `None` when no visible member has a write rate for the last interval.
    pub fn readable_write_rate(&self) -> Option<f32> {
        (self.write_rate_measured > 0).then_some(self.write_rate)
    }

    /// `None` when no visible member's network traffic is readable.
    pub fn readable_network_sent(&self) -> Option<u64> {
        (self.network_readable > 0).then_some(self.network_sent)
    }

    pub fn readable_network_received(&self) -> Option<u64> {
        (self.network_readable > 0).then_some(self.network_received)
    }

    /// `None` when no visible member has a network rate for the last interval.
    pub fn readable_network_sent_rate(&self) -> Option<f32> {
        (self.network_rate_readable > 0).then_some(self.network_sent_rate)
    }

    pub fn readable_network_received_rate(&self) -> Option<f32> {
        (self.network_rate_readable > 0).then_some(self.network_received_rate)
    }

    /// `None` when no member has a power figure for the last interval.
    pub fn readable_power(&self) -> Option<f32> {
        (self.power_measured > 0).then_some(self.power)
    }

    /// `None` when no member has a GPU figure for the last interval.
    pub fn readable_gpu(&self) -> Option<f32> {
        (self.gpu_measured > 0).then_some(self.gpu)
    }

    /// `None` when no member's GPU time is known.
    pub fn readable_gpu_time(&self) -> Option<u64> {
        (self.gpu_time_readable > 0).then_some(self.gpu_time)
    }
}

/// A newcomer's state, kept apart from the [`Process`] used to group it.
struct Fresh {
    running: Option<String>,
    identity: Identity,
    check_at: Option<u64>,
    /// It ran `exec` since the last sample, which knew it.
    ran_exec: bool,
    cpu_ns: u64,
    cpu_time: Option<u64>,
    threads: Option<u32>,
    compressed: Option<u64>,
    bytes_read: Option<u64>,
    bytes_written: Option<u64>,
    read_rate: Option<f32>,
    write_rate: Option<f32>,
    disk_bytes_read: u64,
    disk_bytes_written: u64,
    energy_nj: Option<u64>,
    readable: bool,
    ppid: pid_t,
    started_ns: u64,
    args: Option<Vec<String>>,
    bundle_id: Option<String>,
    starter_app: Option<String>,
    strings_read: bool,
}

#[derive(Default)]
pub struct Monitor {
    uid: u32,
    pids: Vec<pid_t>,
    processes: HashMap<pid_t, TrackedProcess>,
    groups: HashMap<GroupId, TrackedGroup>,
    by_key: HashMap<Key, GroupId>,
    explanations: known::Finder,
    next_group: GroupId,
    projects: HashMap<ProjectId, TrackedProject>,
    project_ids: HashMap<(GroupId, TopicKey), ProjectId>,
    next_project: ProjectId,
    finder: Finder,
    /// A process came, left or changed folder, group or parent since
    /// projects were last assigned.
    projects_stale: bool,
    /// Number of samples taken so far.
    generation: u64,
    sampled_at: u64,
    fresh: Vec<Process>,
    fresh_state: Vec<Fresh>,
    cpu_ticks: Option<CpuTicks>,
    /// Whether the previous sample read [`Self::cpu_ticks`], so the next one
    /// can take shares over just that interval.
    cpu_sampled_last: bool,
    /// Whether the previous sample read per-process usage, so the first one
    /// after a gap can set a baseline instead of measuring over the gap.
    reads_usage_last: bool,
    /// Whole-machine disk totals at the last sample that read them.
    disk_totals: Option<DiskStats>,
    /// Whether the previous sample read whole-machine disk totals.
    disk_sampled_last: bool,
    /// Whether the previous sample read per-process disk counters, so the
    /// first Disk sample after another view (or at launch) is only a baseline.
    disk_usage_last: bool,
    /// Whether the previous sample read per-process network counters.
    reads_network_last: bool,
    /// Whether the previous sample read the GPU's clients.
    reads_gpu_last: bool,
    /// When that was and what it gave, if it could be read.
    gpu_reading: Option<(u64, Clients)>,
    /// Live private-framework manager, only while the Network view needs it.
    network: Option<NetworkStatistics>,
    /// Previous machine-wide interface counters for the next rate.
    network_totals: Option<NetworkTotals>,
    /// Whether the previous sample read machine network counters.
    network_sampled_last: bool,
    /// Processes preventing sleep at the last sample; a reused buffer.
    sleep_pids: HashSet<pid_t>,
    /// Refreshes left before retrying the network manager after a timeout.
    network_backoff: u32,
    summary: Summary,
    /// Signatures of app bundles, read at most once per bundle.
    signatures: RefCell<SignatureCache>,
    /// Set by [`Monitor::resume`]: the next sample is only a baseline.
    resuming: bool,
    ignored: Ignored,
}

impl Monitor {
    pub fn new() -> Self {
        Monitor {
            uid: sys::current_uid(),
            next_group: 1,
            next_project: 1,
            finder: Finder::new(sys::home_dir(sys::current_uid())),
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

    /// Stops per-process network sampling and drops the private-framework
    /// manager. Called when the window becomes hidden or the user leaves the
    /// Network view, so no manager or callback queue stays alive.
    pub fn stop_network(&mut self) {
        self.network = None;
        self.network_backoff = 0;
        self.reads_network_last = false;
        self.network_sampled_last = false;
        self.summary.fresh.system_network = false;
        self.summary.network.sent_rate = None;
        self.summary.network.received_rate = None;
        for process in self.processes.values_mut() {
            clear_network_figures(process);
            process.network_readable = true;
        }
        for group in self.groups.values_mut() {
            group.network_sent = 0;
            group.network_received = 0;
            group.network_sent_rate = 0.0;
            group.network_received_rate = 0.0;
            group.network_readable = 0;
            group.network_rate_readable = 0;
        }
    }

    /// Whether the private framework manager is live and returning samples.
    /// False when the framework is unavailable or after a timeout backoff.
    pub fn network_available(&self) -> bool {
        self.network.is_some()
    }

    /// Advances the post-timeout backoff and returns whether to try the
    /// network manager on this refresh.
    fn network_due(&mut self) -> bool {
        if self.network_backoff > 0 {
            self.network_backoff -= 1;
            false
        } else {
            true
        }
    }

    /// Queries per-process network counters while the manager is due and
    /// healthy. On a timeout the manager is dropped and skipped for
    /// [`NETWORK_BACKOFF_REFRESHES`] refreshes so a stalled framework cannot
    /// freeze the UI on every tick.
    fn sample_process_network(&mut self) -> Option<Vec<ProcessTraffic>> {
        if !self.network_due() {
            self.network = None;
            return None;
        }
        if self.network.is_none() {
            self.network = NetworkStatistics::new();
        }
        let had_manager = self.network.is_some();
        let snapshot = self.network.as_mut().and_then(|stats| stats.sample());
        if snapshot.is_some() {
            self.network_backoff = 0;
        } else {
            if had_manager {
                self.network_backoff = NETWORK_BACKOFF_REFRESHES;
            }
            self.network = None;
        }
        snapshot
    }

    /// Takes a new sample for a view showing `needs`. CPU figures cover the
    /// time since the previous one; on the first, each process's average over
    /// its lifetime. The first sample that reads per-process usage after one
    /// that did not only sets a baseline. Figures the view does not show are
    /// not read.
    pub fn refresh(&mut self, needs: Needs) {
        self.take_sample(needs, false);
    }

    /// Takes a new sample like [`refresh`], but keeps the CPU percentages and
    /// machine CPU shares from the previous sample: for a switch that samples
    /// too soon after the last sample to measure rates over. Other figures
    /// are read as usual, and the next sample measures from these counters.
    ///
    /// [`refresh`]: Monitor::refresh
    pub fn refresh_keeping_rates(&mut self, needs: Needs) {
        self.take_sample(needs, true);
    }

    /// Nanoseconds since the last sample, or `None` before the first.
    pub fn since_last_sample_ns(&self) -> Option<u64> {
        (self.generation > 0).then(|| sys::now_ns().saturating_sub(self.sampled_at))
    }

    /// Brings the processes and their apps up to date without reading a
    /// figure, for the menu of the menu bar item while the window is out of
    /// sight. What the window shows stays as it was, and its next sample is a
    /// baseline, as after [`Monitor::resume`]. Projects wait for that sample.
    pub fn list_apps(&mut self) {
        self.resuming = true;
        self.generation += 1;
        let now = sys::now_ns();
        sys::list_pids(&mut self.pids);
        for index in 0..self.pids.len() {
            let pid = self.pids[index];
            let Some(identity) = sys::identity(pid) else {
                continue;
            };
            if let Some(process) = self.processes.get_mut(&pid)
                && runs_the_same(process, identity, now, self.uid)
            {
                process.seen = self.generation;
                continue;
            }
            self.discover(pid, identity, now, true, true, Needs::NONE);
        }
        self.drop_exited();
        self.adopt_fresh();
        self.drop_empty_groups();
        self.find_extension_apps();
    }

    /// Finds the apps of which only extensions are running, once a process has
    /// come, left or changed.
    fn find_extension_apps(&mut self) {
        if !self.projects_stale {
            return;
        }
        for group in self.groups.values_mut() {
            group.only_extensions = group.key.bundle().is_some_and(|bundle| {
                let members = group.members.iter();
                let paths = members.map(|pid| self.processes.get(pid)?.path.as_deref());
                only_extensions(bundle, paths)
            });
        }
    }

    fn drop_empty_groups(&mut self) {
        self.groups.retain(|_, group| !group.members.is_empty());
        let groups = &self.groups;
        self.by_key.retain(|_, id| groups.contains_key(id));
    }

    fn take_sample(&mut self, needs: Needs, keep_rates: bool) {
        let reads_usage = needs.reads_usage();
        // A view that starts reading usage after one that did not (like a
        // pause marked with `resume`) only sets a fresh CPU baseline.
        let gap = self.generation > 0 && reads_usage && !self.reads_usage_last;
        let resuming = std::mem::take(&mut self.resuming);
        let baseline = resuming || gap;
        // Disk counters are read only in the Disk view, so its first sample
        // after launch, a pause or another view only sets a baseline.
        let disk_baseline = baseline || !self.disk_usage_last;
        self.reads_usage_last = reads_usage;
        self.disk_usage_last = needs.disk;
        let reads_network = needs.network;
        let network_gap = self.generation > 0 && reads_network && !self.reads_network_last;
        let network_baseline = baseline || network_gap;
        self.reads_network_last = reads_network;
        self.generation += 1;
        let generation = self.generation;
        let now = sys::now_ns();
        let network_traffic = if reads_network {
            self.sample_process_network()
        } else {
            self.network = None;
            self.network_backoff = 0;
            None
        };
        let network_traffic: Option<TrafficMap> = network_traffic.map(|entries| {
            entries
                .into_iter()
                .map(
                    |ProcessTraffic {
                         pid,
                         identity,
                         sent,
                         received,
                     }| { ((pid, identity), (sent, received)) },
                )
                .collect()
        });
        sys::list_pids(&mut self.pids);

        for index in 0..self.pids.len() {
            let pid = self.pids[index];
            // The process may have exited since the pid list was read.
            let Some(identity) = sys::identity(pid) else {
                continue;
            };
            if let Some(process) = self.processes.get_mut(&pid)
                && runs_the_same(process, identity, now, self.uid)
            {
                process.seen = generation;
                if process.readable && reads_usage {
                    update_usage(
                        process,
                        now,
                        self.sampled_at,
                        baseline,
                        disk_baseline,
                        keep_rates,
                        needs,
                    );
                } else if !reads_usage {
                    clear_process_figures(process);
                }
                continue;
            }
            self.discover(pid, identity, now, baseline, disk_baseline, needs);
        }

        self.drop_exited();
        self.adopt_fresh();
        self.update_abandonment();
        self.drop_empty_groups();
        self.find_extension_apps();
        self.update_projects();
        apply_process_network(
            &mut self.processes,
            reads_network,
            network_traffic.as_ref(),
            network_baseline,
            self.uid,
            now,
            self.sampled_at,
        );
        self.sample_gpu(needs, resuming, keep_rates);
        self.sample_sleep(needs.sleep);
        self.add_up();
        self.summary.fresh = Needs::NONE;
        self.sample_system(now, baseline, needs, keep_rates);
        self.sampled_at = now;
        self.retain_signatures();
    }

    /// Reads the GPU, if the view shows it. The clients come after the list of
    /// processes: one that ends in between and gives its pid to another is
    /// found out by the next sample, which starts the other from nothing.
    fn sample_gpu(&mut self, needs: Needs, resuming: bool, keep_rates: bool) {
        if needs.gpu || needs.system_gpu {
            let now = sys::now_ns();
            self.apply_gpu(gpu::clients(), now, resuming, keep_rates);
        } else if std::mem::take(&mut self.reads_gpu_last) {
            self.gpu_reading = None;
            self.summary.gpu = GpuSummary::default();
            self.summary.fresh.system_gpu = false;
            for process in self.processes.values_mut() {
                process.gpu = None;
                process.gpu_time = None;
            }
        }
    }

    /// Shares `clients`, read at `now`, out among the processes, and adds them
    /// up for the whole machine.
    pub(crate) fn apply_gpu(
        &mut self,
        clients: Option<Clients>,
        now: u64,
        resuming: bool,
        keep_rates: bool,
    ) {
        self.reads_gpu_last = true;
        let last = self.gpu_reading.take().filter(|_| !resuming);
        let Some(clients) = clients else {
            self.summary.gpu = GpuSummary::default();
            for process in self.processes.values_mut() {
                process.gpu = None;
                process.gpu_time = None;
            }
            return;
        };
        let newest = last.as_ref().map(|(_, last)| last.newest());
        let elapsed = last.as_ref().map(|&(at, _)| now.saturating_sub(at));
        for process in self.processes.values_mut() {
            let spent = process
                .gpu_ledger
                .update(&clients, process.pid, newest, now);
            let measured =
                elapsed.and_then(|elapsed| gpu::percent(spent.since_last?, elapsed, clients.gpus));
            process.gpu = if keep_rates {
                process.gpu.filter(|_| measured.is_some())
            } else {
                measured
            };
            process.gpu_time = spent.total;
        }
        let used = last
            .as_ref()
            .and_then(|(at, last)| clients.used_since(last, now.saturating_sub(*at)));
        self.summary.gpu = GpuSummary {
            usage: if keep_rates {
                self.summary.gpu.usage.filter(|_| used.is_some())
            } else {
                used
            },
            processes: clients.processes(),
        };
        self.gpu_reading = Some((now, clients));
    }

    /// Marks which processes prevent system sleep, if the view shows it.
    fn sample_sleep(&mut self, wanted: bool) {
        let known = wanted && sys::processes_preventing_sleep(&mut self.sleep_pids);
        for process in self.processes.values_mut() {
            process.preventing_sleep = known.then(|| self.sleep_pids.contains(&process.pid));
        }
    }

    /// Drops cached signatures for paths no live group or process uses, so
    /// translocated apps and replaced bundles do not accumulate.
    fn retain_signatures(&mut self) {
        let used: HashSet<&str> = self
            .groups
            .values()
            .filter_map(|group| group.key.bundle())
            .chain(
                self.processes
                    .values()
                    .filter_map(|process| process.path.as_deref()),
            )
            .collect();
        self.signatures.get_mut().retain(|path| used.contains(path));
    }

    /// Forgets the processes this sample did not see.
    fn drop_exited(&mut self) {
        let generation = self.generation;
        let groups = &mut self.groups;
        let stale = &mut self.projects_stale;
        self.processes.retain(|&pid, process| {
            let alive = process.seen == generation;
            if !alive {
                *stale = true;
                detach(groups, process.group, pid);
            }
            alive
        });
    }

    /// Forgets what was known of `pid`, if anything: its number was reused, it
    /// ran `exec` or it was misread, and so has this same `identity`. Returns
    /// the identity it had.
    fn forget(&mut self, pid: pid_t, identity: Identity) -> Option<Identity> {
        let old = self.processes.remove(&pid)?;
        detach(&mut self.groups, old.group, pid);
        self.projects_stale = true;
        if old.identity != identity {
            return Some(old.identity);
        }
        // The ones it started were compared with that reading, and
        // its identity will not tell them that it changed.
        for process in self.processes.values_mut() {
            if process.ppid == pid {
                process.parent_identity = None;
            }
        }
        Some(identity)
    }

    /// Reads what does not change for a newly seen process, or for one that
    /// runs another program than the one known.
    fn discover(
        &mut self,
        pid: pid_t,
        identity: Identity,
        now: u64,
        baseline: bool,
        disk_baseline: bool,
        needs: Needs,
    ) {
        let before = self.forget(pid, identity);
        // By the time a misreading is found, what is read is settled. Checking
        // it again could go on for ever: a program that keeps rewriting its
        // arguments, under a parent of the same file that cannot be read,
        // looks misread each time.
        let check_at = (before != Some(identity)).then(|| sys::now_ns().saturating_add(SETTLE_NS));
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
        let usage = needs
            .reads_usage()
            .then(|| sys::usage(pid, needs.disk, needs.energy))
            .flatten();
        let started_ns = usage.as_ref().map_or(0, |usage| usage.start_ns);
        // Only a failed real read shows the process is unreadable; a view
        // that does not read usage leaves it to be read when one does.
        let readable = usage.is_some() || !needs.reads_usage();
        // A newcomer has no previous sample: average over its lifetime. Not
        // in a baseline sample, where it would be the only figure in a group
        // whose other members show none.
        let cpu = usage
            .as_ref()
            .filter(|_| !baseline && needs.cpu)
            .map(|usage| rate(usage.cpu_ns, now.saturating_sub(usage.start_ns)));
        let cpu_time = usage
            .as_ref()
            .filter(|_| needs.cpu_time)
            .map(|usage| usage.cpu_ns);
        let threads = usage
            .as_ref()
            .filter(|_| needs.threads)
            .and_then(|_| sys::threads(pid));
        let compressed = usage
            .as_ref()
            .filter(|_| needs.compressed)
            .and_then(|_| sys::compressed(pid));
        let memory = usage
            .as_ref()
            .filter(|_| needs.memory)
            .map(|usage| usage.footprint);
        let disk = usage.as_ref().and_then(|usage| usage.disk);
        let disk_bytes_read = disk.map_or(0, |disk| disk.bytes_read);
        let disk_bytes_written = disk.map_or(0, |disk| disk.bytes_written);
        let bytes_read = disk.map(|disk| disk.bytes_read);
        let bytes_written = disk.map(|disk| disk.bytes_written);
        let read_rate = disk
            .filter(|_| !disk_baseline)
            .map(|disk| bytes_per_second(disk.bytes_read, now.saturating_sub(started_ns)));
        let write_rate = disk
            .filter(|_| !disk_baseline)
            .map(|disk| bytes_per_second(disk.bytes_written, now.saturating_sub(started_ns)));
        let read_strings = info.uid == self.uid && needs_strings(&name, path.as_deref(), info.ppid);
        let strings = read_strings.then(|| sys::process_strings(pid));
        let channel = path.as_deref().and_then(naming::channel_app);
        let called = channel.unwrap_or(&name);
        let mut running = None;
        let (args, bundle_id, starter_app, strings_read) = match strings.flatten() {
            Some(strings) => {
                running = running_name(called, &strings, identity, || sys::identity(pid));
                let bundle_id = strings.bundle_id.filter(|id| !id.is_empty());
                let starter_app = bundle_id.as_deref().and_then(bundle::resolve);
                (Some(strings.args), bundle_id, starter_app, true)
            }
            None => (None, None, None, false),
        };
        let running = running.or_else(|| channel.map(str::to_owned)).or_else(|| {
            let path = path.as_deref()?;
            naming::extension_name(&name, || self.explanations.point(path))
        });
        self.fresh_state.push(Fresh {
            running,
            identity,
            check_at,
            ran_exec: before
                .is_some_and(|before| before != identity && before.unique_id == identity.unique_id),
            cpu_ns: usage.as_ref().map_or(0, |usage| usage.cpu_ns),
            cpu_time,
            threads,
            compressed,
            bytes_read,
            bytes_written,
            read_rate,
            write_rate,
            disk_bytes_read,
            disk_bytes_written,
            // Only a baseline: a newcomer shows no power until the next
            // sample.
            energy_nj: usage.as_ref().and_then(|usage| usage.energy_nj),
            readable,
            ppid: info.ppid,
            started_ns,
            args,
            bundle_id: bundle_id.clone(),
            starter_app,
            strings_read,
        });
        self.fresh.push(Process {
            pid,
            ppid: info.ppid,
            uid: info.uid,
            name,
            path,
            responsible: sys::responsible_pid(pid),
            bundle_id,
            memory,
            cpu,
        });
    }

    /// Groups the processes found in this sample and starts tracking them.
    fn adopt_fresh(&mut self) {
        if self.fresh.is_empty() {
            return;
        }
        self.projects_stale = true;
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
            group::owning_apps(&self.fresh, &known, &bundle::resolve)
        };
        let fresh_pids: Vec<(pid_t, bool)> = self
            .fresh
            .iter()
            .zip(&self.fresh_state)
            .map(|(process, state)| (process.pid, state.ran_exec))
            .collect();
        let fresh = self.fresh.drain(..).zip(self.fresh_state.drain(..));
        for ((process, state), app) in fresh.zip(apps) {
            let Fresh {
                running,
                identity,
                check_at,
                ran_exec: _,
                cpu_ns,
                cpu_time,
                threads,
                compressed,
                bytes_read,
                bytes_written,
                read_rate,
                write_rate,
                disk_bytes_read,
                disk_bytes_written,
                energy_nj,
                readable,
                ppid,
                started_ns,
                args,
                bundle_id,
                starter_app,
                strings_read,
            } = state;
            let key = group::key(&process, app, self.uid);
            let id = match self.by_key.get(&key) {
                Some(&id) => id,
                None => {
                    let id = self.next_group;
                    self.next_group += 1;
                    self.by_key.insert(key.clone(), id);
                    let name = key.name().into();
                    self.groups.insert(
                        id,
                        TrackedGroup {
                            id,
                            shown_name: shown_name(&key, &name),
                            name,
                            key,
                            members: Vec::new(),
                            only_extensions: false,
                            cpu: 0.0,
                            cpu_time: 0,
                            threads: 0,
                            memory: 0,
                            compressed: 0,
                            bytes_read: 0,
                            bytes_written: 0,
                            read_rate: 0.0,
                            write_rate: 0.0,
                            network_sent: 0,
                            network_received: 0,
                            network_sent_rate: 0.0,
                            network_received_rate: 0.0,
                            power: 0.0,
                            gpu: 0.0,
                            gpu_time: 0,
                            preventing_sleep: None,
                            unreadable: 0,
                            measured: 0,
                            memory_readable: 0,
                            cpu_time_readable: 0,
                            threads_readable: 0,
                            compressed_readable: 0,
                            bytes_read_readable: 0,
                            bytes_written_readable: 0,
                            read_rate_measured: 0,
                            write_rate_measured: 0,
                            network_readable: 0,
                            network_rate_readable: 0,
                            power_measured: 0,
                            gpu_measured: 0,
                            gpu_time_readable: 0,
                            lowest_pid: 0,
                        },
                    );
                    id
                }
            };
            if let Some(group) = self.groups.get_mut(&id) {
                group.members.push(process.pid);
            }
            // Also inside an app: only the file says whose a process is.
            let known = self
                .explanations
                .find(process.pid, &process.name, process.path.as_deref());
            self.processes.insert(
                process.pid,
                TrackedProcess {
                    pid: process.pid,
                    uid: process.uid,
                    name: process.name,
                    running,
                    helper: None,
                    path: process.path,
                    known,
                    group: id,
                    project: None,
                    holder: None,
                    held: Vec::new(),
                    repository: None,
                    branch: None,
                    folder_read: false,
                    identity,
                    check_at,
                    cpu: process.cpu,
                    cpu_time,
                    threads,
                    memory: process.memory,
                    args,
                    bundle_id,
                    starter_app,
                    started_ns,
                    abandoned: false,
                    compressed,
                    bytes_read,
                    bytes_written,
                    read_rate,
                    write_rate,
                    network_sent: None,
                    network_received: None,
                    network_sent_rate: None,
                    network_received_rate: None,
                    network_readable: true,
                    network_sent_prev: 0,
                    network_received_prev: 0,
                    network_seen: false,
                    cpu_ns,
                    disk_bytes_read,
                    disk_bytes_written,
                    power: None,
                    gpu: None,
                    gpu_time: None,
                    gpu_ledger: Ledger::default(),
                    preventing_sleep: None,
                    energy_nj,
                    readable,
                    seen: self.generation,
                    ppid,
                    parent_identity: None,
                    strings_read,
                    abandoned_checked: 0,
                    descriptors_ruled_out: false,
                },
            );
        }
        for (pid, ran_exec) in fresh_pids {
            let may_be_misread = ran_exec || self.may_be_misread(pid);
            let parent_identity = self.processes.get(&pid).and_then(|process| {
                if process.ppid > 1 {
                    self.processes
                        .get(&process.ppid)
                        .map(|parent| parent.identity)
                } else {
                    None
                }
            });
            if let Some(process) = self.processes.get_mut(&pid) {
                process.parent_identity = parent_identity;
                if !may_be_misread {
                    process.check_at = None;
                }
            }
            self.name_helper(pid);
        }
    }

    /// Whether what was just read of `pid`, a process not seen before, could
    /// be of the program it ran before: until its `exec` it has the path of
    /// its parent, except that launchd starts another program first, which
    /// then runs the one it was asked for. Unknown counts as yes, also for
    /// the arguments of another user's process. Nothing is read to answer.
    fn may_be_misread(&self, pid: pid_t) -> bool {
        let Some(process) = self.processes.get(&pid) else {
            return false;
        };
        let path = process.path.as_deref();
        let parent = self.processes.get(&process.ppid);
        path.is_none()
            || parent.is_none_or(|parent| parent.path.as_deref() == path)
            || (process.args.is_none() && needs_strings(&process.name, path, process.ppid))
    }

    /// Tells a process of an app from the one of the same file that started
    /// it. For when its parent is first known or changes.
    fn name_helper(&mut self, pid: pid_t) {
        let helper = self.processes.get(&pid).and_then(|process| {
            let path = process.path.as_deref()?;
            let parent = self.parent(process)?;
            let group = self.groups.get(&process.group)?;
            let same = parent.path.as_deref() == Some(path)
                && group::user_facing_bundle(path)
                    .is_some_and(|bundle| group.key.bundle() == Some(bundle));
            // Not from the name shown, which can say Helper from before.
            let own = process.running.as_deref().unwrap_or(&process.name);
            same.then(|| naming::helper_name(&process.name, own))?
        });
        if let Some(process) = self.processes.get_mut(&pid) {
            process.helper = helper;
        }
    }

    fn update_abandonment(&mut self) {
        self.refresh_parents();
        let generation = self.generation;
        let current_uid = self.uid;
        let ignored = &self.ignored;
        for process in self.processes.values_mut() {
            if process.uid != current_uid || process.descriptors_ruled_out || process.ppid != 1 {
                process.abandoned = false;
                continue;
            }
            if !process.strings_read {
                let Some(strings) = sys::process_strings(process.pid) else {
                    process.abandoned = false;
                    continue;
                };
                let bundle_id = strings.bundle_id.filter(|id| !id.is_empty());
                let starter_app = bundle_id.as_deref().and_then(bundle::resolve);
                process.bundle_id = bundle_id;
                process.starter_app = starter_app;
                process.args = Some(strings.args);
                process.strings_read = true;
                process.abandoned_checked = 0;
            }
            if process.bundle_id.as_deref().is_none_or(str::is_empty) {
                process.abandoned = false;
                continue;
            }
            if process.abandoned_checked != 0
                && generation.saturating_sub(process.abandoned_checked) < ABANDONED_RECHECK_SAMPLES
            {
                continue;
            }
            process.abandoned_checked = generation;
            match abandoned::evaluate(process.pid, current_uid, ignored) {
                Some(evidence) => {
                    process.abandoned = true;
                    process.bundle_id = Some(evidence.bundle_id);
                    process.starter_app = evidence.app;
                    process.args = Some(evidence.args);
                    process.started_ns = evidence.started_ns;
                    process.strings_read = true;
                }
                None => {
                    process.abandoned = false;
                    if rules_out_stdio(&sys::standard_descriptors(process.pid)) {
                        process.descriptors_ruled_out = true;
                    }
                }
            }
        }
    }

    /// Re-reads a process's parent only when the parent it was recorded with
    /// has left the tracked set or changed identity (exec or a reused pid).
    fn refresh_parents(&mut self) {
        let mut changed = Vec::new();
        for (&pid, process) in &self.processes {
            if process.ppid <= 1 {
                continue;
            }
            let still_tracked = process.parent_identity.is_some_and(|identity| {
                self.processes
                    .get(&process.ppid)
                    .is_some_and(|parent| parent.identity == identity)
            });
            if !still_tracked {
                changed.push(pid);
            }
        }
        for pid in changed {
            let Some(info) = sys::short_info(pid) else {
                continue;
            };
            let parent_identity = if info.ppid > 1 {
                self.processes.get(&info.ppid).map(|parent| parent.identity)
            } else {
                None
            };
            if let Some(process) = self.processes.get_mut(&pid) {
                if process.ppid != info.ppid {
                    process.ppid = info.ppid;
                    self.projects_stale = true;
                    process.abandoned = false;
                    process.abandoned_checked = 0;
                }
                process.uid = info.uid;
                process.parent_identity = parent_identity;
            }
            self.name_helper(pid);
        }
    }

    /// Finds the project of each process inside an app. The working folder is
    /// read when a process appears and every few samples after that.
    fn update_projects(&mut self) {
        let generation = self.generation;
        for process in self.processes.values_mut() {
            let due = !process.folder_read
                || (generation + process.pid as u64).is_multiple_of(FOLDER_RECHECK_SAMPLES);
            if !due || process.uid != self.uid {
                continue;
            }
            let in_app = self
                .groups
                .get(&process.group)
                .is_some_and(|group| group.kind() == Kind::App);
            if !in_app {
                continue;
            }
            process.folder_read = true;
            let repository = match sys::working_folder(process.pid)
                .map(|folder| self.finder.find(&folder, generation))
            {
                Some(Found::Repository(repository, worktree)) => Some((repository, worktree)),
                Some(Found::Nothing) => None,
                // Its work did not move: keep the last answer.
                Some(Found::Gone) | None => continue,
            };
            if process.repository != repository {
                process.repository = repository;
                self.projects_stale = true;
            }
        }
        if generation.is_multiple_of(FOLDER_RECHECK_SAMPLES) {
            self.finder.forget_old(generation);
        }
        if std::mem::take(&mut self.projects_stale) {
            self.assign_projects();
        }
        self.update_branches();
    }

    /// Reads the branch of each worktree, only of the projects that show it.
    /// The finder reuses its answers, so most samples read nothing.
    fn update_branches(&mut self) {
        for project in self.projects.values() {
            let several = project.worktrees.len() > 1;
            for (worktree, pids) in &project.worktrees {
                let branch = several
                    .then(|| self.finder.branch(worktree, self.generation))
                    .flatten();
                for pid in pids {
                    if let Some(process) = self.processes.get_mut(pid)
                        && process.branch != branch
                    {
                        process.branch.clone_from(&branch);
                    }
                }
            }
        }
    }

    fn assign_projects(&mut self) {
        for project in self.projects.values_mut() {
            project.members.clear();
            project.worktrees.clear();
        }
        let before = self.next_project;
        let found: Vec<(pid_t, GroupId, Option<Place>)> = self
            .processes
            .values()
            .map(|process| (process.pid, process.group, self.topic_of(process)))
            .collect();
        for (pid, group, topic) in found {
            let id = topic.map(|(topic, worktree)| {
                let (key, name) = match &topic {
                    Topic::Repository(repository) => (
                        TopicKey::Repository(repository.key.clone()),
                        &*repository.name,
                    ),
                    Topic::Area(area) => (TopicKey::Area(*area), area.name().get()),
                };
                let id = *self.project_ids.entry((group, key)).or_insert_with(|| {
                    self.next_project += 1;
                    self.next_project - 1
                });
                let project = self.projects.entry(id).or_insert_with(|| TrackedProject {
                    id,
                    group,
                    name: name.to_owned(),
                    topic: topic.clone(),
                    members: Vec::new(),
                    worktrees: Vec::new(),
                });
                project.members.push(pid);
                if let Some(worktree) = worktree {
                    let worktrees = &mut project.worktrees;
                    match worktrees.iter_mut().find(|(known, _)| *known == worktree) {
                        Some((_, pids)) => pids.push(pid),
                        None => worktrees.push((worktree, vec![pid])),
                    }
                }
                id
            });
            if let Some(process) = self.processes.get_mut(&pid) {
                process.project = id;
                if id.is_none() {
                    process.branch = None;
                }
            }
        }
        let count = self.projects.len();
        self.projects
            .retain(|_, project| !project.members.is_empty());
        let projects = &self.projects;
        self.project_ids.retain(|_, id| projects.contains_key(id));
        if self.next_project != before || projects.len() != count {
            self.name_projects();
        }
        self.assign_holders();
    }

    /// Folds each process of a repository in the outermost one it comes from.
    /// In an area every process has its own row: which one started it says
    /// little there.
    fn assign_holders(&mut self) {
        let mut folded: Vec<(pid_t, pid_t)> = self
            .projects
            .values()
            .filter(|project| project.repository().is_some())
            .flat_map(|project| &project.members)
            .filter_map(|&pid| Some((pid, self.holder_of(&self.processes[&pid])?)))
            .collect();
        folded.sort_unstable();
        for process in self.processes.values_mut() {
            process.holder = None;
            process.held.clear();
        }
        for (pid, holder) in folded {
            if let Some(process) = self.processes.get_mut(&pid) {
                process.holder = Some(holder);
            }
            if let Some(process) = self.processes.get_mut(&holder) {
                process.held.push(pid);
            }
        }
    }

    /// The outermost ancestor of `process`, bare shells aside, reached
    /// without leaving its project. That one has no holder itself, so folding
    /// is one level deep.
    fn holder_of(&self, process: &TrackedProcess) -> Option<pid_t> {
        let mut holder = None;
        let mut current = process;
        for _ in 0..MAX_ANCESTORS {
            // A project is of one app, so this compares the app too.
            let Some(parent) = self
                .parent(current)
                .filter(|parent| parent.project == process.project)
            else {
                return holder;
            };
            if !parent.is_bare_shell() {
                holder = Some(parent.pid);
            }
            current = parent;
        }
        // Not a real ancestry: parents read at different times formed a cycle.
        None
    }

    /// The process that started `process`, if it is still the one running
    /// under that pid.
    fn parent(&self, process: &TrackedProcess) -> Option<&TrackedProcess> {
        self.processes.get(&process.ppid).filter(|parent| {
            process.parent_identity == Some(parent.identity)
                // Set at birth and always rising: a parent is older.
                && parent.identity.unique_id < process.identity.unique_id
        })
    }

    /// What puts `process` in a project of its group: its area in the macOS
    /// group, its repository in an app's.
    fn topic_of(&self, process: &TrackedProcess) -> Option<Place> {
        if self.groups.get(&process.group)?.kind() == Kind::System {
            let area = process.known.map_or(Area::Other, |known| known.area);
            return Some((Topic::Area(area), None));
        }
        let (repository, worktree) = self.repository_of(process)?;
        Some((Topic::Repository(repository), Some(worktree)))
    }

    /// The repository `process` works in: its own folder's or, failing that,
    /// its nearest ancestor's in the same app. The app's own main process has
    /// none, wherever it was started from, so quitting a project never quits
    /// the app.
    fn repository_of(&self, process: &TrackedProcess) -> Option<Work> {
        let group = self.groups.get(&process.group)?;
        if group.kind() != Kind::App {
            return None;
        }
        let mut current = process;
        // Parents read at different times could form a cycle.
        for _ in 0..MAX_ANCESTORS {
            if current.group == process.group {
                if self.is_app_itself(current, group) {
                    return None;
                }
                if current.repository.is_some() {
                    return current.repository.clone();
                }
            }
            if current.ppid <= 1 {
                return None;
            }
            current = self.processes.get(&current.ppid)?;
        }
        None
    }

    /// Whether `process` runs the app's own code and nothing in the app
    /// started it.
    fn is_app_itself(&self, process: &TrackedProcess, group: &TrackedGroup) -> bool {
        let own_code = process
            .path
            .as_deref()
            .and_then(group::user_facing_bundle)
            .is_some_and(|bundle| group.key.bundle() == Some(bundle));
        own_code
            && self
                .processes
                .get(&process.ppid)
                .is_none_or(|parent| parent.group != group.id)
    }

    /// Names the repositories of each app so that no two look the same. The
    /// areas of macOS have different names already.
    fn name_projects(&mut self) {
        let mut by_group: HashMap<GroupId, Vec<ProjectId>> = HashMap::new();
        for project in self.projects.values() {
            if project.repository().is_some() {
                by_group.entry(project.group).or_default().push(project.id);
            }
        }
        for ids in by_group.into_values() {
            let repositories: Vec<&Repository> = ids
                .iter()
                .filter_map(|id| self.projects[id].repository())
                .collect();
            let names = project::labels(&repositories);
            for (id, name) in ids.iter().zip(names) {
                if let Some(project) = self.projects.get_mut(id) {
                    project.name = name;
                }
            }
        }
    }

    fn add_up(&mut self) {
        let (network_view, gpu_view) = (self.reads_network_last, self.reads_gpu_last);
        for group in self.groups.values_mut() {
            group.cpu = 0.0;
            group.cpu_time = 0;
            group.threads = 0;
            group.memory = 0;
            group.compressed = 0;
            group.bytes_read = 0;
            group.bytes_written = 0;
            group.read_rate = 0.0;
            group.write_rate = 0.0;
            group.network_sent = 0;
            group.network_received = 0;
            group.network_sent_rate = 0.0;
            group.network_received_rate = 0.0;
            group.power = 0.0;
            group.gpu = 0.0;
            group.gpu_time = 0;
            group.preventing_sleep = None;
            group.unreadable = 0;
            group.measured = 0;
            group.memory_readable = 0;
            group.cpu_time_readable = 0;
            group.threads_readable = 0;
            group.compressed_readable = 0;
            group.bytes_read_readable = 0;
            group.bytes_written_readable = 0;
            group.read_rate_measured = 0;
            group.write_rate_measured = 0;
            group.network_readable = 0;
            group.network_rate_readable = 0;
            group.power_measured = 0;
            group.gpu_measured = 0;
            group.gpu_time_readable = 0;
            group.lowest_pid = pid_t::MAX;
        }
        for process in self.processes.values() {
            let Some(group) = self.groups.get_mut(&process.group) else {
                continue;
            };
            if undisclosed(process, network_view, gpu_view) {
                group.unreadable += 1;
            }
            if let Some(cpu) = process.cpu {
                group.cpu += cpu;
                group.measured += 1;
            }
            if let Some(cpu_time) = process.cpu_time {
                group.cpu_time += cpu_time;
                group.cpu_time_readable += 1;
            }
            if let Some(threads) = process.threads {
                group.threads += u64::from(threads);
                group.threads_readable += 1;
            }
            if let Some(memory) = process.memory {
                group.memory += memory;
                group.memory_readable += 1;
            }
            if let Some(compressed) = process.compressed {
                group.compressed += compressed;
                group.compressed_readable += 1;
            }
            if let Some(bytes) = process.bytes_read {
                group.bytes_read = group.bytes_read.saturating_add(bytes);
                group.bytes_read_readable += 1;
            }
            if let Some(bytes) = process.bytes_written {
                group.bytes_written = group.bytes_written.saturating_add(bytes);
                group.bytes_written_readable += 1;
            }
            if let Some(rate) = process.read_rate {
                group.read_rate += rate;
                group.read_rate_measured += 1;
            }
            if let Some(rate) = process.write_rate {
                group.write_rate += rate;
                group.write_rate_measured += 1;
            }
            if let (Some(sent), Some(received)) = (process.network_sent, process.network_received) {
                group.network_sent += sent;
                group.network_received += received;
                group.network_readable += 1;
            }
            if let Some(rate) = process.network_sent_rate {
                group.network_sent_rate += rate;
                group.network_rate_readable += 1;
            }
            if let Some(rate) = process.network_received_rate {
                group.network_received_rate += rate;
            }
            if let Some(power) = process.power {
                group.power += power;
                group.power_measured += 1;
            }
            if let Some(gpu) = process.gpu {
                group.gpu += gpu;
                group.gpu_measured += 1;
            }
            if let Some(time) = process.gpu_time {
                group.gpu_time = group.gpu_time.saturating_add(time);
                group.gpu_time_readable += 1;
            }
            group.preventing_sleep = group.preventing_sleep.max(process.preventing_sleep);
            group.lowest_pid = group.lowest_pid.min(process.pid);
        }
    }

    fn sample_system(&mut self, now: u64, baseline: bool, needs: Needs, keep_rates: bool) {
        self.summary.fresh.system_cpu = false;
        if needs.system_cpu {
            if let Some(ticks) = sys::cpu_ticks() {
                if keep_rates && self.cpu_ticks.is_some() {
                    // Keep the shares shown before the switch; the next sample
                    // measures over a full interval from these ticks.
                    self.cpu_ticks = Some(ticks);
                } else {
                    // Shares cover the time since the previous sample that also
                    // read CPU ticks. A gap (a pause or another view in
                    // between) only sets a fresh baseline, keeping the last
                    // shares.
                    let contiguous = self.cpu_ticks.is_some() && self.cpu_sampled_last;
                    let restart = baseline && self.cpu_ticks.is_some() || !contiguous;
                    if self.cpu_ticks.is_some() && restart {
                        self.cpu_ticks = Some(ticks);
                    } else {
                        // Since boot on the first sample, since the previous
                        // one after.
                        let before = self.cpu_ticks.unwrap_or_default();
                        if let Some((user, system, idle)) = cpu_shares(before, ticks) {
                            self.summary.cpu_user = user;
                            self.summary.cpu_system = system;
                            self.summary.cpu_idle = idle;
                            self.summary.fresh.system_cpu = true;
                        }
                        self.cpu_ticks = Some(ticks);
                    }
                }
                self.cpu_sampled_last = true;
            } else {
                self.cpu_sampled_last = false;
            }
        } else {
            self.cpu_sampled_last = false;
        }
        if needs.system_threads {
            self.summary.threads = sys::thread_count();
        }
        if needs.system_memory {
            self.sample_memory();
        }
        self.summary.fresh.system_disk = false;
        if needs.system_disk {
            match sys::disk_stats() {
                Some(stats) => {
                    self.summary.disk.bytes_read = Some(stats.bytes_read);
                    self.summary.disk.bytes_written = Some(stats.bytes_written);
                    let contiguous = self.disk_totals.is_some() && self.disk_sampled_last;
                    if keep_rates && contiguous {
                        // Keep the rates shown before the switch; the next
                        // sample measures from these totals.
                        self.disk_totals = Some(stats);
                    } else if baseline || !contiguous {
                        // Only a baseline: the rates show nothing instead of
                        // averaging over the pause or the time another view
                        // was shown.
                        self.summary.disk.read_rate = None;
                        self.summary.disk.write_rate = None;
                        self.disk_totals = Some(stats);
                    } else {
                        let before = self.disk_totals.unwrap_or_default();
                        let elapsed = now.saturating_sub(self.sampled_at);
                        self.summary.disk.read_rate = Some(bytes_per_second(
                            stats.bytes_read.saturating_sub(before.bytes_read),
                            elapsed,
                        ));
                        self.summary.disk.write_rate = Some(bytes_per_second(
                            stats.bytes_written.saturating_sub(before.bytes_written),
                            elapsed,
                        ));
                        self.summary.fresh.system_disk = elapsed > 0;
                        self.disk_totals = Some(stats);
                    }
                    self.disk_sampled_last = true;
                }
                None => {
                    self.summary.disk = DiskSummary::default();
                    self.disk_totals = None;
                    self.disk_sampled_last = true;
                }
            }
        } else {
            self.disk_sampled_last = false;
        }
        self.sample_power(needs, keep_rates);
        self.summary.fresh.system_gpu = self.summary.gpu.usage.is_some() && !keep_rates;
        self.summary.fresh.system_network = false;
        if needs.system_network {
            self.sample_network(baseline, keep_rates, now);
        } else {
            self.network_sampled_last = false;
            self.summary.network.sent_rate = None;
            self.summary.network.received_rate = None;
        }
    }

    /// Adds up the power of the readable processes and reads the battery, for
    /// a view that shows them.
    fn sample_power(&mut self, needs: Needs, keep_rates: bool) {
        self.summary.power = PowerSummary::default();
        if needs.system_power {
            for process in self.processes.values() {
                self.summary.power.readable += usize::from(process.energy_nj.is_some());
                if let Some(power) = process.power {
                    *self.summary.power.watts.get_or_insert(0.0) += power;
                }
            }
        }
        let measured = self.summary.power.watts.is_some() && !keep_rates;
        self.summary.fresh.energy = measured;
        self.summary.fresh.system_power = measured;
        self.summary.battery = needs.battery.then(sys::battery).flatten();
    }

    fn sample_network(&mut self, baseline: bool, keep_rates: bool, now: u64) {
        let Some(totals) = sys::network_totals() else {
            self.network_sampled_last = false;
            self.summary.network.sent_rate = None;
            self.summary.network.received_rate = None;
            return;
        };
        self.summary.network.sent = totals.sent;
        self.summary.network.received = totals.received;
        let contiguous = self.network_totals.is_some() && self.network_sampled_last;
        let restart = self.network_totals.is_none() || baseline || keep_rates || !contiguous;
        if restart {
            // The first sample, or the first after a pause or view switch,
            // only sets the baseline: totals show, rates show nothing until
            // the next full interval, never a since-boot average or a spike.
            self.network_totals = Some(totals);
            self.summary.network.sent_rate = None;
            self.summary.network.received_rate = None;
            self.network_sampled_last = true;
            return;
        }
        let before = self.network_totals.unwrap_or_default();
        let elapsed_ns = now.saturating_sub(self.sampled_at);
        if elapsed_ns > 0 {
            self.summary.network.sent_rate = Some(bytes_per_second(
                totals.sent.saturating_sub(before.sent),
                elapsed_ns,
            ));
            self.summary.network.received_rate = Some(bytes_per_second(
                totals.received.saturating_sub(before.received),
                elapsed_ns,
            ));
            self.summary.fresh.system_network = true;
        }
        self.network_totals = Some(totals);
        self.network_sampled_last = true;
    }

    fn sample_memory(&mut self) {
        if let Some(memory) = sys::memory_stats() {
            self.summary.memory = memory;
        }
        self.summary.pressure = sys::memory_pressure();
        self.summary.pressure_free_percent = sys::memory_pressure_free_percent();
        self.summary.fresh.system_memory = true;
    }

    /// Abandoned processes visible under the hide options.
    pub fn abandoned_processes(
        &self,
        hidden: Hidden,
    ) -> impl Iterator<Item = &TrackedProcess> + '_ {
        self.processes
            .values()
            .filter(move |process| process.abandoned && !self.process_hidden(process, hidden))
    }

    /// Number of processes currently marked abandoned and visible under the
    /// hide options.
    pub fn abandoned_count(&self, hidden: Hidden) -> usize {
        self.abandoned_processes(hidden).count()
    }

    /// Fills `out` with the pids of abandoned processes visible under the
    /// hide options.
    pub fn abandoned(&self, hidden: Hidden, out: &mut Vec<pid_t>) {
        out.clear();
        out.extend(self.abandoned_processes(hidden).map(|process| process.pid));
    }

    /// Replaces the "Never mark as abandoned" set.
    pub fn set_ignored(&mut self, keys: impl IntoIterator<Item = IgnoreKey>) {
        self.ignored = Ignored::from_keys(keys);
        self.invalidate_abandoned();
    }

    /// The "Never mark as abandoned" set.
    pub fn ignored(&self) -> &Ignored {
        &self.ignored
    }

    /// The ignored keys, in a stable order.
    pub fn ignored_keys(&self) -> Vec<IgnoreKey> {
        self.ignored.keys()
    }

    fn invalidate_abandoned(&mut self) {
        for process in self.processes.values_mut() {
            process.abandoned_checked = 0;
        }
    }

    /// The executable path and arguments of `pid`, reading them on demand.
    pub fn ignored_key(&mut self, pid: pid_t) -> Option<IgnoreKey> {
        let process = self.processes.get(&pid)?;
        if process.uid != self.uid {
            return None;
        }
        if !process.strings_read {
            let strings = sys::process_strings(pid)?;
            let bundle_id = strings.bundle_id.filter(|id| !id.is_empty());
            let starter_app = bundle_id.as_deref().and_then(bundle::resolve);
            let process = self.processes.get_mut(&pid)?;
            process.args = Some(strings.args);
            process.bundle_id = bundle_id;
            process.starter_app = starter_app;
            process.strings_read = true;
            process.abandoned_checked = 0;
        }
        self.processes.get(&pid)?.ignore_key()
    }

    /// Whether `pid` is currently in the "Never mark as abandoned" set.
    pub fn ignored_state(&mut self, pid: pid_t) -> Option<bool> {
        let key = self.ignored_key(pid)?;
        Some(self.ignored.contains(&key))
    }

    /// Adds or removes `pid` from the ignored set; returns its new state.
    pub fn toggle_ignored(&mut self, pid: pid_t) -> Option<bool> {
        let key = self.ignored_key(pid)?;
        let state = self.ignored.toggle(key);
        self.invalidate_abandoned();
        Some(state)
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

    pub fn project(&self, id: ProjectId) -> Option<&TrackedProject> {
        self.projects.get(&id)
    }

    /// Whether `project` is shown by its own name under `filter`, or its
    /// group's, as opposed to only for some of its processes.
    pub fn project_name_matches(&self, id: ProjectId, filter: &Filter) -> bool {
        self.projects.get(&id).is_some_and(|project| {
            filter.matches(&project.name) || self.group_name_matches(project.group, filter)
        })
    }

    /// Whether `process` passes `filter` by itself or through its project.
    fn member_matches(&self, process: &TrackedProcess, filter: &Filter) -> bool {
        filter.matches_process(process)
            || process
                .project
                .and_then(|id| self.projects.get(&id))
                .is_some_and(|project| filter.matches(&project.name))
    }

    /// The branch to show next to the name of process `pid`. One folded in the
    /// row of another says it only if they differ.
    pub fn shown_branch(&self, pid: pid_t, hidden: Hidden) -> Option<&str> {
        let process = self.processes.get(&pid)?;
        let branch = process.branch()?;
        let holder = self
            .shown_holder(process, hidden)
            .and_then(|holder| self.processes.get(&holder));
        holder
            .is_none_or(|holder| holder.branch() != Some(branch))
            .then_some(branch)
    }

    /// Every tracked process, in no particular order.
    pub fn processes(&self) -> impl Iterator<Item = &TrackedProcess> {
        self.processes.values()
    }

    /// Every tracked group, in no particular order.
    pub fn groups(&self) -> impl Iterator<Item = &TrackedGroup> {
        self.groups.values()
    }

    /// The apps that the visibility options leave in the table, in no
    /// particular order, with the sum of `cpu` over the members shown. Those
    /// without a figure are left out.
    pub fn visible_group_cpu(
        &self,
        hidden: Hidden,
        cpu: impl Fn(&TrackedProcess) -> Option<f32>,
    ) -> Vec<App> {
        let of_group = |group: &TrackedGroup| {
            let apple_group = self.is_apple_group(group, hidden);
            let sum = group
                .members
                .iter()
                .filter_map(|pid| self.processes.get(pid))
                .filter(|process| !self.member_hidden(group, process, hidden, apple_group))
                .filter_map(&cpu)
                .reduce(|sum, cpu| sum + cpu)?;
            Some(App {
                id: group.id,
                name: Rc::clone(&group.shown_name),
                cpu: sum,
            })
        };
        self.groups.values().filter_map(of_group).collect()
    }

    /// Whether one of the group's own names passes `filter`, as opposed to only
    /// some of its processes.
    pub fn group_name_matches(&self, id: GroupId, filter: &Filter) -> bool {
        self.groups
            .get(&id)
            .is_some_and(|group| group.matches(filter))
    }

    /// The signature of `path`, read once and shared with the cache that
    /// decides the visibility options, so other views reuse it. `None` when it
    /// cannot be read without leaving the bundle for a place we must not touch.
    pub fn signature(&self, path: &str) -> Option<Signature> {
        self.signatures.borrow_mut().get(path).cloned()
    }

    /// Fills `out` with the groups that have visible members passing `filter`
    /// and the visibility options, in `sort` order. Hidden groups stay hidden
    /// during a search.
    pub fn visible_groups(
        &self,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<GroupId>,
    ) {
        let mut visible = self.shown_groups(None, filter, hidden, |_| true);
        self.sort_groups(&mut visible, sort);
        out.clear();
        out.extend(visible.into_iter().map(|(id, _)| id));
    }

    /// Fills `out` with the top level of the window's table: like
    /// [`Self::visible_groups`], with the apps of which only extensions are
    /// running in one row, which goes by the name `extensions`.
    ///
    /// The group `also` is there even if none of its processes pass `filter`:
    /// something else in it does.
    pub fn visible_top(
        &self,
        also: Option<GroupId>,
        extensions: &str,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<TopRow>,
    ) {
        let mut open = self.shown_groups(also, filter, hidden, |group| !group.only_extensions);
        self.sort_groups(&mut open, sort);
        out.clear();
        out.extend(open.iter().map(|&(id, _)| TopRow::Group(id)));
        let found = filter.matches(extensions)
            || self.groups.values().any(|group| {
                group.only_extensions && self.group_figures(group, filter, hidden).members > 0
            });
        let Some(figures) = self.extension_figures(hidden).filter(|_| found) else {
            return;
        };
        // No group has the number 0.
        let row = (extensions, 0, &figures);
        let at = open.partition_point(|(id, figures)| {
            let group = (&*self.groups[id].shown_name, *id, figures);
            compare_groups(group, row, sort).is_lt()
        });
        out.insert(at, TopRow::Extensions);
    }

    /// Fills `out` with the apps of which only extensions are running, as
    /// [`Self::visible_groups`] does with all.
    pub fn visible_extension_apps(
        &self,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<GroupId>,
    ) {
        let mut visible = self.shown_groups(None, filter, hidden, |group| group.only_extensions);
        self.sort_groups(&mut visible, sort);
        out.clear();
        out.extend(visible.into_iter().map(|(id, _)| id));
    }

    /// Figures of all the apps of which only extensions are running, over the
    /// processes the options leave visible; `None` if there are none. Like a
    /// group's, they ignore the search.
    pub fn extension_figures(&self, hidden: Hidden) -> Option<GroupFigures> {
        let everything = Filter::default();
        let mut figures = GroupFigures::empty();
        for group in self.groups.values().filter(|group| group.only_extensions) {
            self.add_members(&mut figures, group, &group.members, &everything, hidden);
        }
        (figures.members > 0).then_some(figures)
    }

    /// The groups that pass `which`, `filter` and the options, in no order,
    /// with the figures of all the members the options leave visible.
    fn shown_groups(
        &self,
        also: Option<GroupId>,
        filter: &Filter,
        hidden: Hidden,
        which: impl Fn(&TrackedGroup) -> bool,
    ) -> Vec<(GroupId, GroupFigures)> {
        let everything = Filter::default();
        self.groups
            .values()
            .filter(|group| which(group))
            .filter_map(|group| {
                let filter = if also == Some(group.id) {
                    &everything
                } else {
                    filter
                };
                let shown = self.group_figures(group, filter, hidden).members > 0;
                shown.then(|| (group.id, self.group_figures(group, &everything, hidden)))
            })
            .collect()
    }

    fn sort_groups(&self, groups: &mut [(GroupId, GroupFigures)], sort: Sort) {
        groups.sort_by(|(a_id, a), (b_id, b)| {
            compare_groups(
                (&self.groups[a_id].shown_name, *a_id, a),
                (&self.groups[b_id].shown_name, *b_id, b),
                sort,
            )
        });
    }

    /// How many processes and apps the visibility options hide, whatever the
    /// search text.
    pub fn hidden_counts(&self, hidden: Hidden) -> HiddenCounts {
        let mut counts = HiddenCounts::default();
        for group in self.groups.values() {
            match group.kind() {
                Kind::System if hidden.macos => {
                    counts.processes += group.members.len();
                }
                Kind::App if hidden.apple => {
                    if !self.is_apple_group(group, hidden) {
                        continue;
                    }
                    let hidden_members = group
                        .members
                        .iter()
                        .filter(|&&pid| {
                            self.processes
                                .get(&pid)
                                .is_some_and(|process| self.process_is_apple(process))
                        })
                        .count();
                    counts.processes += hidden_members;
                    if hidden_members == group.members.len() && !group.members.is_empty() {
                        counts.apps += 1;
                    }
                }
                _ => {}
            }
        }
        counts
    }

    /// Whether the group is an app bundle signed by Apple, and Hide Apple Apps
    /// is on.
    fn is_apple_group(&self, group: &TrackedGroup, hidden: Hidden) -> bool {
        hidden.apple
            && group.kind() == Kind::App
            && group.key.bundle().is_some_and(|bundle| {
                self.signatures
                    .borrow_mut()
                    .get(bundle)
                    .is_some_and(Signature::is_apple)
            })
    }

    fn process_is_apple(&self, process: &TrackedProcess) -> bool {
        process.path.as_deref().is_some_and(|path| {
            self.signatures
                .borrow_mut()
                .get(path)
                .is_some_and(Signature::is_apple)
        })
    }

    fn member_hidden(
        &self,
        group: &TrackedGroup,
        process: &TrackedProcess,
        hidden: Hidden,
        apple_group: bool,
    ) -> bool {
        match group.kind() {
            Kind::System => hidden.macos,
            Kind::Other => false,
            Kind::App => apple_group && self.process_is_apple(process),
        }
    }

    fn process_hidden(&self, process: &TrackedProcess, hidden: Hidden) -> bool {
        let Some(group) = self.groups.get(&process.group) else {
            return true;
        };
        if group.kind() == Kind::System && hidden.macos {
            return true;
        }
        let apple_group = self.is_apple_group(group, hidden);
        self.member_hidden(group, process, hidden, apple_group)
    }

    /// Figures over the members of `group` that pass `filter` and are not
    /// hidden by the options.
    fn group_figures(&self, group: &TrackedGroup, filter: &Filter, hidden: Hidden) -> GroupFigures {
        self.figures_of(group, &group.members, filter, hidden)
    }

    /// Like [`Self::group_figures`], over some `members` of `group`.
    fn figures_of(
        &self,
        group: &TrackedGroup,
        members: &[pid_t],
        filter: &Filter,
        hidden: Hidden,
    ) -> GroupFigures {
        let mut figures = GroupFigures::empty();
        self.add_members(&mut figures, group, members, filter, hidden);
        figures
    }

    /// Adds to `figures` those of some `members` of `group`.
    fn add_members(
        &self,
        figures: &mut GroupFigures,
        group: &TrackedGroup,
        members: &[pid_t],
        filter: &Filter,
        hidden: Hidden,
    ) {
        if group.kind() == Kind::System && hidden.macos {
            return;
        }
        let apple_group = self.is_apple_group(group, hidden);
        let all_match = group.matches(filter);
        for &pid in members {
            let Some(process) = self.processes.get(&pid) else {
                continue;
            };
            if self.member_hidden(group, process, hidden, apple_group) {
                continue;
            }
            if !all_match && !self.member_matches(process, filter) {
                continue;
            }
            figures.add(process, self.undisclosed(process));
        }
    }

    /// Figures of group `id` over all its members the options leave visible,
    /// or `None` when the group is not shown: no visible member passes
    /// `filter`. A search decides which groups appear, not their totals.
    pub fn visible_group_figures(
        &self,
        id: GroupId,
        filter: &Filter,
        hidden: Hidden,
    ) -> Option<GroupFigures> {
        let group = self.groups.get(&id)?;
        if self.group_figures(group, filter, hidden).members == 0 {
            return None;
        }
        Some(self.group_figures(group, &Filter::default(), hidden))
    }

    /// Fills `out` with the processes of group `id` shown under `filter`,
    /// ignoring the visibility options.
    pub fn visible_members(&self, id: GroupId, sort: Sort, filter: &Filter, out: &mut Vec<pid_t>) {
        self.visible_members_with_hidden(id, sort, filter, Hidden::default(), out);
    }

    /// Fills `out` with the processes of group `id` shown under `filter` and
    /// the visibility options: all non-hidden ones when the group name
    /// matches, else those that match.
    pub fn visible_members_with_hidden(
        &self,
        id: GroupId,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<pid_t>,
    ) {
        out.clear();
        let Some(group) = self.groups.get(&id) else {
            return;
        };
        if group.kind() == Kind::System && hidden.macos {
            return;
        }
        let apple_group = self.is_apple_group(group, hidden);
        let all = group.matches(filter);
        out.extend(group.members.iter().copied().filter(|pid| {
            let Some(process) = self.processes.get(pid) else {
                return false;
            };
            !self.member_hidden(group, process, hidden, apple_group)
                && (all || self.member_matches(process, filter))
        }));
        out.sort_by(|a, b| compare_processes(&self.processes[a], &self.processes[b], sort));
    }

    /// Figures of project `id` over the members the options leave visible, or
    /// `None` when it is not shown under `filter`; as for a group.
    pub fn visible_project_figures(
        &self,
        id: ProjectId,
        filter: &Filter,
        hidden: Hidden,
    ) -> Option<GroupFigures> {
        let project = self.projects.get(&id)?;
        let group = self.groups.get(&project.group)?;
        let figures = |filter: &Filter| self.figures_of(group, &project.members, filter, hidden);
        (figures(filter).members > 0).then(|| figures(&Filter::default()))
    }

    /// Fills `out` with the rows directly under project `id`: the processes
    /// shown under `filter` and the visibility options that are folded in no
    /// other, and those that hold one shown.
    pub fn visible_project_members(
        &self,
        id: ProjectId,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<pid_t>,
    ) {
        out.clear();
        let Some(project) = self.projects.get(&id) else {
            return;
        };
        let mut pids: Vec<pid_t> = project
            .members
            .iter()
            .filter_map(|pid| self.processes.get(pid))
            .filter(|process| self.process_shown(process, filter, hidden))
            .map(|process| self.shown_holder(process, hidden).unwrap_or(process.pid))
            .collect();
        pids.sort_unstable();
        pids.dedup();
        let mut rows: Vec<(&TrackedProcess, GroupFigures)> = pids
            .iter()
            .map(|pid| {
                let process = &self.processes[pid];
                (process, self.row_figures(process, hidden))
            })
            .collect();
        rows.sort_by(|(a, a_figures), (b, b_figures)| {
            let order = compare_figures(
                a.display_name(),
                a_figures,
                b.display_name(),
                b_figures,
                sort,
            );
            // The rest of `compare_processes`, whose figures are of one
            // process.
            let order = match sort.column {
                Column::Processes => order.then(a.pid.cmp(&b.pid)),
                Column::Pid => a.pid.cmp(&b.pid),
                Column::Name => compare_shown_names(a, b),
                _ => order,
            };
            directed(order, sort)
                .then_with(|| compare_shown_names(a, b))
                .then(a.pid.cmp(&b.pid))
        });
        out.extend(rows.iter().map(|(process, _)| process.pid));
    }

    /// Fills `out` with the processes folded in the row of `pid` that are
    /// shown under `filter` and the visibility options.
    pub fn visible_held(
        &self,
        pid: pid_t,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<pid_t>,
    ) {
        out.clear();
        let Some(holder) = self.processes.get(&pid) else {
            return;
        };
        if holder.held.is_empty() || self.process_hidden(holder, hidden) {
            return;
        }
        out.extend(holder.held.iter().copied().filter(|pid| {
            self.processes
                .get(pid)
                .is_some_and(|process| self.process_shown(process, filter, hidden))
        }));
        out.sort_by(|a, b| compare_processes(&self.processes[a], &self.processes[b], sort));
    }

    /// Whether the row of `pid` holds others the visibility options leave in.
    /// A search does not count: it hides what a row holds, not that it does.
    pub fn holds_others(&self, pid: pid_t, hidden: Hidden) -> bool {
        self.processes.get(&pid).is_some_and(|holder| {
            !holder.held.is_empty()
                && !self.process_hidden(holder, hidden)
                && holder.held.iter().any(|pid| {
                    self.processes
                        .get(pid)
                        .is_some_and(|process| !self.process_hidden(process, hidden))
                })
        })
    }

    /// Figures of process `pid` and those folded in its row that the options
    /// leave visible. Like a group's, they ignore the search.
    pub fn visible_held_figures(&self, pid: pid_t, hidden: Hidden) -> Option<GroupFigures> {
        let process = self.processes.get(&pid)?;
        Some(self.row_figures(process, hidden))
    }

    fn undisclosed(&self, process: &TrackedProcess) -> bool {
        undisclosed(process, self.reads_network_last, self.reads_gpu_last)
    }

    fn row_figures(&self, process: &TrackedProcess, hidden: Hidden) -> GroupFigures {
        let mut figures = GroupFigures::empty();
        if self.process_hidden(process, hidden) {
            return figures;
        }
        figures.add(process, self.undisclosed(process));
        for held in process
            .held
            .iter()
            .filter_map(|pid| self.processes.get(pid))
        {
            if !self.process_hidden(held, hidden) {
                figures.add(held, self.undisclosed(held));
            }
        }
        figures
    }

    /// The process whose row `process` is folded in, unless the options hide
    /// that row: it then has one of its own.
    fn shown_holder(&self, process: &TrackedProcess, hidden: Hidden) -> Option<pid_t> {
        process.holder.filter(|holder| {
            self.processes
                .get(holder)
                .is_some_and(|holder| !self.process_hidden(holder, hidden))
        })
    }

    /// Whether the table shows `process`, in a row of its own or folded.
    fn process_shown(&self, process: &TrackedProcess, filter: &Filter, hidden: Hidden) -> bool {
        !self.process_hidden(process, hidden)
            && (self.process_name_matches(process.pid, filter)
                || self
                    .shown_holder(process, hidden)
                    .is_some_and(|holder| self.process_name_matches(holder, filter)))
    }

    /// Whether `filter` finds process `pid` by itself or by its project or
    /// app, as opposed to only by some of the processes folded in it.
    pub fn process_name_matches(&self, pid: pid_t, filter: &Filter) -> bool {
        self.processes.get(&pid).is_some_and(|process| {
            self.member_matches(process, filter) || self.group_name_matches(process.group, filter)
        })
    }

    /// Where the table shows process `pid` inside a project: the project and
    /// the process whose row it is folded in.
    pub fn place(
        &self,
        pid: pid_t,
        filter: &Filter,
        hidden: Hidden,
    ) -> Option<(ProjectId, Option<pid_t>)> {
        let process = self.processes.get(&pid)?;
        let project = process.project?;
        self.shows(pid, filter, hidden)
            .then(|| (project, self.shown_holder(process, hidden)))
    }

    /// Whether the table has a row for process `pid`, open or not: it is shown
    /// or holds one that is.
    pub fn shows(&self, pid: pid_t, filter: &Filter, hidden: Hidden) -> bool {
        self.processes.get(&pid).is_some_and(|process| {
            let held = process.held.iter();
            !self.process_hidden(process, hidden)
                && (self.process_shown(process, filter, hidden)
                    || held
                        .filter_map(|pid| self.processes.get(pid))
                        .any(|held| self.process_shown(held, filter, hidden)))
        })
    }

    /// Fills `out` with the rows directly under group `id`: its projects, then
    /// the processes without one, each block in `sort` order.
    pub fn visible_children(
        &self,
        id: GroupId,
        sort: Sort,
        filter: &Filter,
        hidden: Hidden,
        out: &mut Vec<Member>,
    ) {
        out.clear();
        let mut members = Vec::new();
        self.visible_members_with_hidden(id, sort, filter, hidden, &mut members);
        let mut projects: Vec<ProjectId> = members
            .iter()
            .filter_map(|pid| self.processes[pid].project)
            .collect();
        projects.sort_unstable();
        projects.dedup();
        let mut rows: Vec<(&TrackedProject, GroupFigures)> = projects
            .iter()
            .filter_map(|&id| {
                let figures = self.visible_project_figures(id, filter, hidden)?;
                Some((&self.projects[&id], figures))
            })
            .collect();
        rows.sort_by(|(a, a_figures), (b, b_figures)| {
            // The remainder comes last, whatever the order.
            let is_other = |project: &TrackedProject| project.area() == Some(Area::Other);
            is_other(a)
                .cmp(&is_other(b))
                .then_with(|| {
                    directed(
                        compare_figures(&a.name, a_figures, &b.name, b_figures, sort),
                        sort,
                    )
                })
                .then_with(|| compare_names(&a.name, &b.name))
                .then(a.id.cmp(&b.id))
        });
        out.extend(rows.iter().map(|(project, _)| Member::Project(project.id)));
        out.extend(
            members
                .into_iter()
                .filter(|pid| self.processes[pid].project.is_none())
                .map(Member::Process),
        );
    }
}

/// The name of what the program `name` runs, read from its arguments.
///
/// `identity_now` is only asked when there is one. If it no longer gives the
/// `identity` that `name` was read for, the process ran `exec` in between and
/// these may be the arguments of another program: the next sample starts
/// again.
fn running_name(
    name: &str,
    strings: &sys::ProcessStrings,
    identity: Identity,
    identity_now: impl FnOnce() -> Option<Identity>,
) -> Option<String> {
    let argv0 = strings.argv0.as_deref().unwrap_or_default();
    naming::display_name(name, argv0, &strings.args).filter(|_| identity_now() == Some(identity))
}

/// Whether `process` still runs the program it was read for, `now` that its
/// pid has this `identity`. Only one that could be misread is read for it, once.
fn runs_the_same(process: &mut TrackedProcess, identity: Identity, now: u64, uid: u32) -> bool {
    if process.identity != identity {
        return false;
    }
    if process.check_at.is_none_or(|at| now < at) {
        return true;
    }
    process.check_at = None;
    !was_misread(process, uid)
}

/// Whether what is known of `process` is from the program it ran before: the
/// one of its parent, for a process just started.
///
/// `exec` and `posix_spawn` change the version of a process first, and its
/// path and arguments a moment later. Read in between, they are the old ones
/// under the new identity, which does not change again. No flag tells: the one
/// that says a process ran `exec` is also set before.
fn was_misread(process: &TrackedProcess, uid: u32) -> bool {
    let path = sys::path(process.pid);
    if path.is_some() && path != process.path {
        return true;
    }
    if process.uid != uid || !needs_strings(&process.name, path.as_deref(), process.ppid) {
        return false;
    }
    // The same file can be running something else, as a shell does.
    let Some(strings) = sys::process_strings(process.pid) else {
        return false;
    };
    let Some(args) = &process.args else {
        return true;
    };
    // A program can also rewrite its own arguments. Those that were its
    // parent's were not its own.
    *args != strings.args
        && sys::process_strings(process.ppid).is_none_or(|parent| parent.args == *args)
}

/// Whether a standard descriptor can never be abandoned: a file, terminal,
/// `/dev/null` or a missing descriptor rules the process out for good.
fn rules_out_stdio(stdio: &[abandoned::Descriptor; 3]) -> bool {
    stdio.iter().any(|descriptor| {
        matches!(
            descriptor.kind,
            DescriptorKind::File
                | DescriptorKind::Terminal
                | DescriptorKind::Null
                | DescriptorKind::Missing
        )
    })
}

/// Whether macOS gives none of the figures of `process` that the view shows.
fn undisclosed(process: &TrackedProcess, network_view: bool, gpu_view: bool) -> bool {
    if gpu_view {
        process.gpu_time.is_none()
    } else if network_view {
        !process.network_readable
    } else {
        !process.readable
    }
}

fn clear_process_figures(process: &mut TrackedProcess) {
    process.cpu = None;
    process.cpu_time = None;
    process.threads = None;
    process.memory = None;
    process.compressed = None;
    process.bytes_read = None;
    process.bytes_written = None;
    process.read_rate = None;
    process.write_rate = None;
    process.power = None;
    process.energy_nj = None;
}

fn clear_network_figures(process: &mut TrackedProcess) {
    process.network_sent = None;
    process.network_received = None;
    process.network_sent_rate = None;
    process.network_received_rate = None;
    process.network_sent_prev = 0;
    process.network_received_prev = 0;
    process.network_seen = false;
}

fn apply_process_network(
    processes: &mut HashMap<pid_t, TrackedProcess>,
    reads_network: bool,
    traffic: Option<&TrafficMap>,
    baseline: bool,
    own_uid: u32,
    now: u64,
    sampled_at: u64,
) {
    for process in processes.values_mut() {
        if !reads_network {
            clear_network_figures(process);
            process.network_readable = true;
            continue;
        }
        let Some(traffic) = traffic else {
            clear_network_figures(process);
            process.network_readable = false;
            continue;
        };
        let (sent, received) = match traffic.get(&(process.pid, process.identity)).copied() {
            Some(counters) => counters,
            // The framework only reports sockets it can see; one of our own
            // processes with no entry simply has no traffic. Another user's
            // process is undisclosed, so keep its figures "—".
            None if process.uid == own_uid => (0, 0),
            None => {
                clear_network_figures(process);
                process.network_readable = false;
                continue;
            }
        };
        process.network_readable = true;
        let fresh = process.network_seen && !baseline;
        process.network_sent = Some(sent);
        process.network_received = Some(received);
        if fresh {
            let elapsed_ns = now.saturating_sub(sampled_at);
            process.network_sent_rate = Some(bytes_per_second(
                sent.saturating_sub(process.network_sent_prev),
                elapsed_ns,
            ));
            process.network_received_rate = Some(bytes_per_second(
                received.saturating_sub(process.network_received_prev),
                elapsed_ns,
            ));
        } else {
            process.network_sent_rate = None;
            process.network_received_rate = None;
        }
        process.network_sent_prev = sent;
        process.network_received_prev = received;
        process.network_seen = true;
    }
}

fn update_usage(
    process: &mut TrackedProcess,
    now: u64,
    sampled_at: u64,
    baseline: bool,
    disk_baseline: bool,
    keep_rates: bool,
    needs: Needs,
) {
    match sys::usage(process.pid, needs.disk, needs.energy) {
        Some(usage) => {
            let since = sampled_at.max(usage.start_ns);
            let elapsed = now.saturating_sub(since);
            let spent = usage.cpu_ns.saturating_sub(process.cpu_ns);
            process.cpu = match (needs.cpu, baseline, keep_rates) {
                (true, false, false) => Some(rate(spent, elapsed)),
                (true, false, true) => process.cpu,
                _ => None,
            };
            process.cpu_time = needs.cpu_time.then_some(usage.cpu_ns);
            process.threads = needs.threads.then(|| sys::threads(process.pid)).flatten();
            process.memory = needs.memory.then_some(usage.footprint);
            process.compressed = needs
                .compressed
                .then(|| sys::compressed(process.pid))
                .flatten();
            match usage.disk {
                Some(disk) => {
                    let read = disk.bytes_read.saturating_sub(process.disk_bytes_read);
                    let written = disk
                        .bytes_written
                        .saturating_sub(process.disk_bytes_written);
                    process.read_rate = match (disk_baseline, keep_rates) {
                        (false, false) => Some(bytes_per_second(read, elapsed)),
                        (false, true) => process.read_rate,
                        (true, _) => None,
                    };
                    process.write_rate = match (disk_baseline, keep_rates) {
                        (false, false) => Some(bytes_per_second(written, elapsed)),
                        (false, true) => process.write_rate,
                        (true, _) => None,
                    };
                    process.bytes_read = Some(disk.bytes_read);
                    process.bytes_written = Some(disk.bytes_written);
                    process.disk_bytes_read = disk.bytes_read;
                    process.disk_bytes_written = disk.bytes_written;
                }
                None => {
                    process.bytes_read = None;
                    process.bytes_written = None;
                    process.read_rate = None;
                    process.write_rate = None;
                }
            }
            process.power = match (baseline, keep_rates && needs.energy) {
                (true, _) => None,
                (false, true) => process.power,
                (false, false) => average_watts(process.energy_nj, usage.energy_nj, elapsed),
            };
            process.energy_nj = usage.energy_nj;
            process.cpu_ns = usage.cpu_ns;
        }
        None => {
            // It changed owner (a setuid exec); stop asking.
            process.readable = false;
            clear_process_figures(process);
        }
    }
}

/// CPU time spent over wall time elapsed, in percent of one core.
pub(crate) fn rate(spent_ns: u64, elapsed_ns: u64) -> f32 {
    if elapsed_ns == 0 {
        return 0.0;
    }
    (spent_ns as f64 / elapsed_ns as f64 * 100.0) as f32
}

/// User, system and idle shares of all CPU time between two readings, in
/// percent; `None` when no tick has passed.
pub(crate) fn cpu_shares(before: CpuTicks, now: CpuTicks) -> Option<(f32, f32, f32)> {
    // Each counter may wrap; their sum must not.
    let spent = |now: u32, before: u32| u64::from(now.wrapping_sub(before));
    let user = spent(now.user, before.user) + spent(now.nice, before.nice);
    let system = spent(now.system, before.system);
    let idle = spent(now.idle, before.idle);
    let total = user + system + idle;
    let share = |ticks: u64| ticks as f32 / total as f32 * 100.0;
    (total > 0).then(|| (share(user), share(system), share(idle)))
}

/// Bytes transferred over wall time elapsed, in bytes per second.
pub(crate) fn bytes_per_second(bytes: u64, elapsed_ns: u64) -> f32 {
    if elapsed_ns == 0 {
        return 0.0;
    }
    (bytes as f64 * 1_000_000_000.0 / elapsed_ns as f64) as f32
}

/// Average power between two readings of a cumulative energy counter, in
/// watts. `None` without both readings, so a process first read now, or one
/// whose energy macOS does not disclose, has no figure instead of a spike.
fn average_watts(before_nj: Option<u64>, now_nj: Option<u64>, elapsed_ns: u64) -> Option<f32> {
    let spent = now_nj?.checked_sub(before_nj?)?;
    // One nanojoule per nanosecond is one watt.
    (elapsed_ns > 0).then(|| (spent as f64 / elapsed_ns as f64) as f32)
}

fn detach(groups: &mut HashMap<GroupId, TrackedGroup>, id: GroupId, pid: pid_t) {
    if let Some(group) = groups.get_mut(&id)
        && let Some(index) = group.members.iter().position(|&member| member == pid)
    {
        group.members.swap_remove(index);
    }
}

/// Case-insensitive name order that does not allocate.
pub(crate) fn compare_names(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// Order of two processes by name and, for equal ones, by branch.
fn compare_shown_names(a: &TrackedProcess, b: &TrackedProcess) -> Ordering {
    compare_names(a.display_name(), b.display_name()).then_with(|| a.branch().cmp(&b.branch()))
}

/// Unreadable figures sort below every readable one.
pub(crate) fn compare_cpu(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.unwrap_or(-1.0).total_cmp(&b.unwrap_or(-1.0))
}

fn compare_rate(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.unwrap_or(-1.0).total_cmp(&b.unwrap_or(-1.0))
}

/// Power compares as displayed: most processes draw next to nothing, and
/// ordering them by what the table rounds away would shuffle rows that read
/// the same on every sample.
fn compare_power(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.map(Power::new).cmp(&b.map(Power::new))
}

/// The GPU compares as displayed, for the same reason: most rows read 0.
fn compare_gpu(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.map(format::Cpu::new).cmp(&b.map(format::Cpu::new))
}

pub(crate) fn directed(order: Ordering, sort: Sort) -> Ordering {
    if sort.ascending {
        order
    } else {
        order.reverse()
    }
}

/// Order of two rows of the top level, each by its name, number and figures.
fn compare_groups(
    (a_name, a_id, a_figures): (&str, GroupId, &GroupFigures),
    (b_name, b_id, b_figures): (&str, GroupId, &GroupFigures),
    sort: Sort,
) -> Ordering {
    let order = compare_figures(a_name, a_figures, b_name, b_figures, sort);
    // Ties keep a fixed order so rows do not swap places between samples.
    directed(order, sort)
        .then_with(|| compare_names(a_name, b_name))
        .then(a_id.cmp(&b_id))
}

/// Ascending order of two rows by the figures they show.
fn compare_figures(
    a_name: &str,
    a_figures: &GroupFigures,
    b_name: &str,
    b_figures: &GroupFigures,
    sort: Sort,
) -> Ordering {
    match sort.column {
        Column::Name => compare_names(a_name, b_name),
        Column::Cpu => compare_cpu(a_figures.readable_cpu(), b_figures.readable_cpu()),
        Column::CpuTime => a_figures
            .readable_cpu_time()
            .cmp(&b_figures.readable_cpu_time()),
        Column::Threads => a_figures
            .readable_threads()
            .cmp(&b_figures.readable_threads()),
        Column::Memory => a_figures
            .readable_memory()
            .cmp(&b_figures.readable_memory()),
        Column::CompressedMemory => a_figures
            .readable_compressed()
            .cmp(&b_figures.readable_compressed()),
        Column::BytesWritten => a_figures
            .readable_bytes_written()
            .cmp(&b_figures.readable_bytes_written()),
        Column::BytesRead => a_figures
            .readable_bytes_read()
            .cmp(&b_figures.readable_bytes_read()),
        Column::WriteRate => compare_rate(
            a_figures.readable_write_rate(),
            b_figures.readable_write_rate(),
        ),
        Column::ReadRate => compare_rate(
            a_figures.readable_read_rate(),
            b_figures.readable_read_rate(),
        ),
        Column::SentBytes => a_figures
            .readable_network_sent()
            .cmp(&b_figures.readable_network_sent()),
        Column::ReceivedBytes => a_figures
            .readable_network_received()
            .cmp(&b_figures.readable_network_received()),
        Column::SentRate => compare_rate(
            a_figures.readable_network_sent_rate(),
            b_figures.readable_network_sent_rate(),
        ),
        Column::ReceivedRate => compare_rate(
            a_figures.readable_network_received_rate(),
            b_figures.readable_network_received_rate(),
        ),
        Column::Power => compare_power(a_figures.readable_power(), b_figures.readable_power()),
        Column::PreventingSleep => a_figures.preventing_sleep.cmp(&b_figures.preventing_sleep),
        Column::Gpu => compare_gpu(a_figures.readable_gpu(), b_figures.readable_gpu()),
        Column::GpuTime => a_figures
            .readable_gpu_time()
            .cmp(&b_figures.readable_gpu_time()),
        Column::Processes => a_figures.members.cmp(&b_figures.members),
        Column::Pid => a_figures.lowest_pid.cmp(&b_figures.lowest_pid),
    }
}

fn compare_processes(a: &TrackedProcess, b: &TrackedProcess, sort: Sort) -> Ordering {
    let order = match sort.column {
        Column::Name => compare_shown_names(a, b),
        Column::Cpu => compare_cpu(a.cpu, b.cpu),
        Column::CpuTime => a.cpu_time.cmp(&b.cpu_time),
        Column::Threads => a.threads.cmp(&b.threads),
        Column::Memory => a.memory.cmp(&b.memory),
        Column::CompressedMemory => a.compressed.cmp(&b.compressed),
        Column::BytesWritten => a.bytes_written.cmp(&b.bytes_written),
        Column::BytesRead => a.bytes_read.cmp(&b.bytes_read),
        Column::WriteRate => compare_rate(a.write_rate, b.write_rate),
        Column::ReadRate => compare_rate(a.read_rate, b.read_rate),
        Column::SentBytes => a.network_sent.cmp(&b.network_sent),
        Column::ReceivedBytes => a.network_received.cmp(&b.network_received),
        Column::SentRate => compare_rate(a.network_sent_rate, b.network_sent_rate),
        Column::ReceivedRate => compare_rate(a.network_received_rate, b.network_received_rate),
        Column::Power => compare_power(a.power, b.power),
        Column::PreventingSleep => a.preventing_sleep.cmp(&b.preventing_sleep),
        Column::Gpu => compare_gpu(a.gpu, b.gpu),
        Column::GpuTime => a.gpu_time.cmp(&b.gpu_time),
        Column::Processes | Column::Pid => a.pid.cmp(&b.pid),
    };
    directed(order, sort)
        .then_with(|| compare_shown_names(a, b))
        .then(a.pid.cmp(&b.pid))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::abandoned::DescriptorKind;
    use crate::lang::{self, Lang};
    use crate::test_support::{self, Stdio};
    use std::os::fd::AsRawFd;

    fn descriptor_kinds(pid: pid_t) -> [DescriptorKind; 3] {
        let descriptors = sys::standard_descriptors(pid);
        [
            descriptors[0].kind,
            descriptors[1].kind,
            descriptors[2].kind,
        ]
    }

    #[test]
    fn arguments_read_after_an_exec_name_nothing() {
        let strings = |args: &[&str]| sys::ProcessStrings {
            argv0: Some("node".to_owned()),
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
            bundle_id: None,
            launchd_job: None,
        };
        let before = Identity {
            unique_id: 7,
            version: 1,
        };
        let after = Identity {
            version: 2,
            ..before
        };
        let name = |now| running_name("node", &strings(&["app.js"]), before, || now);
        assert_eq!(name(Some(before)).as_deref(), Some("app.js"));
        assert_eq!(name(Some(after)), None);
        // It exited.
        assert_eq!(name(None), None);
        // Without a name there is nothing to check.
        let unread = || panic!("read the identity");
        assert_eq!(running_name("node", &strings(&[]), before, unread), None);
    }

    #[test]
    fn orphan_with_a_bundle_identifier_joins_that_app() {
        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::FileStdout);
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        let process = monitor.process(orphan.pid).expect("orphan tracked");
        let group = monitor.group(process.group).expect("its group exists");
        assert_eq!(group.kind(), Kind::App);
        assert_eq!(&*group.name, "Finder");
        assert_eq!(process.bundle_id.as_deref(), Some("com.apple.finder"));
        assert!(!process.abandoned, "stdout is a file");
    }

    #[test]
    fn orphan_with_closed_pipes_is_abandoned() {
        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let descriptors = sys::standard_descriptors(orphan.pid);
        assert!(
            descriptors
                .iter()
                .all(|descriptor| descriptor.kind == DescriptorKind::Pipe
                    && descriptor.peer_closed)
        );
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        let process = monitor.process(orphan.pid).expect("orphan tracked");
        assert!(process.abandoned);
        let group = monitor.group(process.group).expect("its group exists");
        assert_eq!(&*group.name, "Finder");
        assert!(monitor.abandoned_count(Hidden::default()) >= 1);
        let mut abandoned = Vec::new();
        monitor.abandoned(Hidden::default(), &mut abandoned);
        assert!(abandoned.contains(&orphan.pid));
        let reason = process
            .abandoned_reason(sys::now_ns())
            .expect("abandoned reason");
        assert!(
            reason.starts_with(
                "Started by Finder, which has quit; nothing is connected to its input or output; running for "
            ),
            "{reason}"
        );
    }

    #[test]
    fn file_and_terminal_output_are_never_abandoned() {
        let file = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::FileStdout);
        let terminal = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::Terminal);
        assert_eq!(
            descriptor_kinds(file.pid),
            [
                DescriptorKind::Pipe,
                DescriptorKind::File,
                DescriptorKind::Pipe
            ]
        );
        assert_eq!(
            descriptor_kinds(terminal.pid),
            [
                DescriptorKind::Pipe,
                DescriptorKind::Terminal,
                DescriptorKind::Terminal
            ]
        );
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        assert!(!monitor.process(file.pid).expect("file tracked").abandoned);
        assert!(
            !monitor
                .process(terminal.pid)
                .expect("terminal tracked")
                .abandoned
        );
    }

    #[test]
    fn orphan_without_an_app_bundle_is_not_abandoned() {
        let orphan = test_support::spawn_orphan(None, Stdio::ClosedPipes);
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        let process = monitor.process(orphan.pid).expect("orphan tracked");
        assert_eq!(process.bundle_id, None);
        assert!(!process.abandoned);
    }

    #[test]
    fn ignored_processes_are_not_marked_until_unignored() {
        let orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::ClosedPipes);
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.process(orphan.pid).expect("tracked").abandoned);
        assert_eq!(monitor.ignored_state(orphan.pid), Some(false));
        assert_eq!(monitor.toggle_ignored(orphan.pid), Some(true));
        let keys = monitor.ignored_keys();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].path, test_support::own_executable());
        assert_eq!(keys[0].args.first().map(String::as_str), Some("--exact"));
        assert_eq!(
            keys[0].args.get(1).map(String::as_str),
            Some("test_support::sleeper")
        );
        monitor.refresh(ALL_NEEDS);
        assert!(!monitor.process(orphan.pid).expect("tracked").abandoned);
        assert_eq!(monitor.ignored_state(orphan.pid), Some(true));

        assert_eq!(monitor.toggle_ignored(orphan.pid), Some(false));
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.process(orphan.pid).expect("tracked").abandoned);
    }

    #[test]
    fn pipe_peer_closing_after_first_read_is_marked() {
        let mut orphan = test_support::spawn_orphan(Some("com.apple.finder"), Stdio::OpenPipes);
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        assert!(!monitor.process(orphan.pid).expect("tracked").abandoned);
        orphan.close_peers();
        monitor.refresh(ALL_NEEDS);
        assert!(
            !monitor.process(orphan.pid).expect("tracked").abandoned,
            "not re-read on every sample"
        );
        for _ in 1..ABANDONED_RECHECK_SAMPLES {
            monitor.refresh(ALL_NEEDS);
        }
        assert!(
            monitor.process(orphan.pid).expect("tracked").abandoned,
            "the fifth sample sees the closed peers"
        );
    }

    #[test]
    fn marked_process_whose_stdout_becomes_a_file_loses_the_mark() {
        use std::time::{Duration, Instant};

        let orphan = test_support::spawn_orphan_with(
            Some("com.apple.finder"),
            Stdio::ClosedPipes,
            "test_support::stdout_to_file_sleeper",
        );
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.process(orphan.pid).expect("tracked").abandoned);

        // SAFETY: plain signal to a helper process we started.
        unsafe { libc::kill(orphan.pid, libc::SIGUSR1) };
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && descriptor_kinds(orphan.pid)[1] != DescriptorKind::File {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(descriptor_kinds(orphan.pid)[1], DescriptorKind::File);
        assert!(monitor.process(orphan.pid).expect("tracked").abandoned);
        for _ in 0..ABANDONED_RECHECK_SAMPLES {
            monitor.refresh(ALL_NEEDS);
            if !monitor.process(orphan.pid).expect("tracked").abandoned {
                break;
            }
        }
        assert!(!monitor.process(orphan.pid).expect("tracked").abandoned);
    }

    #[test]
    fn abandoned_count_follows_the_hide_options() {
        let mut monitor = fake_monitor();
        monitor.processes.get_mut(&8).unwrap().abandoned = true;
        monitor.processes.get_mut(&1).unwrap().abandoned = true;
        assert_eq!(monitor.abandoned_count(Hidden::default()), 2);
        assert_eq!(
            monitor.abandoned_count(Hidden {
                macos: false,
                apple: true
            }),
            1
        );
        assert_eq!(
            monitor.abandoned_count(Hidden {
                macos: true,
                apple: true
            }),
            0
        );
        let mut pids = Vec::new();
        monitor.abandoned(
            Hidden {
                macos: true,
                apple: true,
            },
            &mut pids,
        );
        assert!(pids.is_empty());
    }

    /// What the All view and the command line show.
    const ALL_NEEDS: Needs = Needs {
        cpu: true,
        memory: true,
        system_cpu: true,
        system_memory: true,
        ..Needs::NONE
    };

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
        monitor.refresh(ALL_NEEDS);
        let pid = std::process::id() as pid_t;
        let first = monitor.process(pid).expect("own process").identity;
        let group = monitor.process(pid).unwrap().group;
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert_eq!(me.identity, first);
        assert_eq!(me.group, group, "the group is cached");
        assert!(me.memory.is_some() && me.cpu.is_some());
        // The All view does not show these, so they are not read.
        assert_eq!(me.cpu_time, None);
        assert_eq!(me.threads, None);
        assert_eq!(me.compressed, None);
        assert!(monitor.summary().threads.is_none());
        let group = monitor.group(group).unwrap();
        assert!(group.members.contains(&pid));
        assert_eq!(group.readable_cpu_time(), None);
        assert_eq!(group.readable_threads(), None);
        assert_eq!(group.readable_compressed(), None);

        // Every process sits in exactly one existing group.
        let members: usize = monitor.groups.values().map(|g| g.members.len()).sum();
        assert_eq!(members, monitor.process_count());
        assert!(monitor.summary().memory.physical > 0);
    }

    #[test]
    fn reads_only_the_figures_the_view_shows() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;

        // Memory view: memory and compressed memory, no CPU, threads or
        // whole-machine CPU figures.
        let memory_view = Needs {
            memory: true,
            compressed: true,
            system_memory: true,
            ..Needs::NONE
        };
        monitor.refresh(memory_view);
        let me = monitor.process(pid).unwrap();
        assert!(me.memory.is_some());
        assert!(
            me.compressed.is_some(),
            "own process always allows reading its compressed memory"
        );
        assert_eq!(me.cpu, None);
        assert_eq!(me.cpu_time, None);
        assert_eq!(me.threads, None);
        assert!(monitor.summary().threads.is_none());
        assert!(monitor.summary().memory.physical > 0);

        // CPU view: CPU time, threads and the machine thread count, no
        // memory figures.
        let cpu_view = Needs {
            cpu: true,
            cpu_time: true,
            threads: true,
            system_cpu: true,
            system_threads: true,
            ..Needs::NONE
        };
        monitor.refresh(cpu_view);
        let me = monitor.process(pid).unwrap();
        assert!(me.cpu_time.is_some_and(|time| time > 0));
        assert!(me.threads.is_some_and(|threads| threads >= 1));
        assert!(me.cpu.is_some());
        assert_eq!(me.memory, None);
        assert_eq!(me.compressed, None);
        assert!(monitor.summary().threads.is_some_and(|threads| threads > 0));
        let group = monitor.group(me.group).unwrap();
        assert!(group.readable_cpu_time().is_some());
        assert!(group.readable_threads().is_some());
        assert!(group.readable_compressed().is_none());
        assert!(group.readable_memory().is_none());

        // Back to All: only its figures, and the last summary shares stay.
        let threads = monitor.summary().threads;
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).unwrap();
        assert!(me.cpu.is_some() && me.memory.is_some());
        assert_eq!(me.cpu_time, None);
        assert_eq!(me.threads, None);
        assert_eq!(me.compressed, None);
        assert_eq!(monitor.summary().threads, threads);
    }

    #[test]
    fn network_rates_need_two_samples_and_ignore_a_reused_pid() {
        let mut monitor = fake_monitor();
        let after = sys::now_ns();
        let now = 10_000_000_000u64;
        let ids: HashMap<pid_t, Identity> = monitor
            .processes
            .iter()
            .map(|(&pid, process)| (pid, process.identity))
            .collect();
        let ident = |pid: pid_t| ids[&pid];
        let mut traffic = HashMap::new();
        traffic.insert((6, ident(6)), (1000u64, 2000u64));
        traffic.insert((7, ident(7)), (500u64, 250u64));
        // An old process that used pid 8 before it was reused: its bytes must
        // not be credited to the current process with pid 8.
        traffic.insert(
            (
                8,
                Identity {
                    unique_id: 999_999,
                    version: 1,
                },
            ),
            (7_000u64, 9_000u64),
        );
        apply_process_network(
            &mut monitor.processes,
            true,
            Some(&traffic),
            false,
            501,
            now,
            after,
        );
        let six = monitor.process(6).unwrap();
        assert_eq!(six.network_sent, Some(1000));
        assert_eq!(six.network_received, Some(2000));
        assert_eq!(six.network_sent_rate, None, "first sample is a baseline");
        assert_eq!(six.network_received_rate, None);
        let eight = monitor.process(8).unwrap();
        assert_eq!(eight.network_sent, Some(0), "reused pid gets no old bytes");
        assert_eq!(eight.network_received, Some(0));

        // Two seconds later the interval rates are computed.
        monitor.add_up();
        let figures = monitor
            .visible_group_figures(2, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(figures.readable_network_sent(), Some(1500));
        assert_eq!(figures.readable_network_received(), Some(2250));
        assert_eq!(figures.readable_network_sent_rate(), None);
        let mut traffic = HashMap::new();
        traffic.insert((6, ident(6)), (3000u64, 6000u64));
        traffic.insert((7, ident(7)), (1000u64, 500u64));
        apply_process_network(
            &mut monitor.processes,
            true,
            Some(&traffic),
            false,
            501,
            now + 2_000_000_000,
            now,
        );
        let six = monitor.process(6).unwrap();
        assert_eq!(six.network_sent, Some(3000));
        assert_eq!(six.network_sent_rate, Some(1000.0));
        assert_eq!(six.network_received_rate, Some(2000.0));
        monitor.add_up();
        let figures = monitor
            .visible_group_figures(2, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(figures.readable_network_sent(), Some(4000));
        assert_eq!(figures.readable_network_sent_rate(), Some(1250.0));

        // After a pause only the baseline is taken: no stale or spike rate.
        let mut more = HashMap::new();
        more.insert((6, ident(6)), (9000u64, 18000u64));
        apply_process_network(
            &mut monitor.processes,
            true,
            Some(&more),
            true,
            501,
            now + 10_000_000_000,
            now + 2_000_000_000,
        );
        let six = monitor.process(6).unwrap();
        assert_eq!(six.network_sent, Some(9000));
        assert_eq!(six.network_sent_rate, None);
        assert_eq!(six.network_received_rate, None);

        // Without the framework every per-process figure is "—".
        apply_process_network(&mut monitor.processes, true, None, false, 501, now, now);
        assert_eq!(monitor.process(6).unwrap().network_sent, None);
        assert_eq!(monitor.process(6).unwrap().network_sent_rate, None);
        assert!(!monitor.process(6).unwrap().network_readable);
    }

    #[test]
    fn network_other_user_figures_stay_unknown_and_count_unreadable() {
        let mut monitor = fake_monitor();
        // The fake macOS group member pid 1 is owned by root, not us.
        monitor.processes.get_mut(&1).unwrap().uid = 0;
        monitor.reads_network_last = true;
        let after = sys::now_ns();
        let now = 10_000_000_000u64;
        let ids: HashMap<pid_t, Identity> = monitor
            .processes
            .iter()
            .map(|(&pid, process)| (pid, process.identity))
            .collect();
        let mut traffic = HashMap::new();
        traffic.insert((6, ids[&6]), (100u64, 200u64));
        // A zero in the snapshot means the framework saw the process with no
        // traffic; a missing own-user process also reads as 0.
        traffic.insert((7, ids[&7]), (0u64, 0u64));
        apply_process_network(
            &mut monitor.processes,
            true,
            Some(&traffic),
            false,
            501,
            now,
            after,
        );
        let root = monitor.process(1).unwrap();
        assert_eq!(root.network_sent, None, "root's traffic is undisclosed");
        assert_eq!(root.network_received, None);
        assert!(!root.network_readable);
        let own_absent = monitor.process(2).unwrap();
        assert_eq!(own_absent.network_sent, Some(0), "our process, no sockets");
        assert!(own_absent.network_readable);
        let seen_zero = monitor.process(7).unwrap();
        assert_eq!(seen_zero.network_sent, Some(0));
        assert!(seen_zero.network_readable);
        let seen = monitor.process(6).unwrap();
        assert_eq!(seen.network_sent, Some(100));
        assert!(seen.network_readable);

        monitor.add_up();
        let macos = monitor
            .visible_group_figures(1, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(macos.readable_network_sent(), Some(0));
        assert_eq!(macos.unreadable, 1);
        let terminal = monitor
            .visible_group_figures(2, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(terminal.readable_network_sent(), Some(100));
        assert_eq!(terminal.unreadable, 0);

        // Without the framework every process is unreadable and "—".
        apply_process_network(&mut monitor.processes, true, None, false, 501, now, now);
        monitor.add_up();
        let macos = monitor
            .visible_group_figures(1, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(macos.readable_network_sent(), None);
        assert_eq!(macos.unreadable, 3);
    }

    #[test]
    fn network_backoff_skips_refreshes_after_a_timeout() {
        let mut monitor = Monitor::new();
        monitor.network_backoff = NETWORK_BACKOFF_REFRESHES;
        for remaining in (0..NETWORK_BACKOFF_REFRESHES).rev() {
            assert!(!monitor.network_due());
            assert_eq!(monitor.network_backoff, remaining);
        }
        assert!(monitor.network_due());
        // While backing off, the real framework is never touched.
        monitor.network_backoff = 1;
        monitor.network = None;
        assert!(monitor.sample_process_network().is_none());
        assert_eq!(monitor.network_backoff, 0);
        assert!(monitor.network.is_none());
    }

    #[test]
    fn network_columns_sort_groups_and_processes() {
        let mut monitor = fake_monitor();
        for (pid, sent, received, sent_rate, received_rate) in [
            (4, 10, 20, 1.0, 2.0),
            (6, 300, 400, 30.0, 40.0),
            (8, 800, 600, 80.0, 60.0),
            (9, 500, 900, 50.0, 70.0),
            (10, 100, 100, 10.0, 10.0),
        ] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.network_sent = Some(sent);
            process.network_received = Some(received);
            process.network_sent_rate = Some(sent_rate);
            process.network_received_rate = Some(received_rate);
        }
        let mut ids = Vec::new();
        let sort = |column| Sort {
            column,
            ascending: false,
        };
        monitor.visible_groups(
            sort(Column::ReceivedRate),
            &Filter::default(),
            Hidden::default(),
            &mut ids,
        );
        let names: Vec<_> = ids
            .iter()
            .map(|&id| monitor.group(id).unwrap().name.as_ref())
            .collect();
        assert_eq!(
            names,
            ["Brave Browser", "Safari", "Terminal", "node", "macOS"]
        );
        monitor.visible_groups(
            sort(Column::ReceivedBytes),
            &Filter::default(),
            Hidden::default(),
            &mut ids,
        );
        let names: Vec<_> = ids
            .iter()
            .map(|&id| monitor.group(id).unwrap().name.as_ref())
            .collect();
        assert_eq!(names[..3], ["Brave Browser", "Safari", "Terminal"]);
        // Processes inside Terminal sort by the same network figures; the
        // unreadable members sort below the readable ones.
        let mut members = Vec::new();
        monitor.visible_members(2, sort(Column::SentBytes), &Filter::default(), &mut members);
        assert_eq!(members, [6, 4, 7, 5]);
    }

    #[test]
    fn network_machine_rates_reset_after_a_pause() {
        let mut monitor = Monitor::new();
        // The very first machine network sample is also only a baseline.
        monitor.sample_network(false, false, 1_000_000_000);
        assert!(!monitor.summary().fresh.system_network);
        assert_eq!(monitor.summary().network.sent_rate, None);
        assert_eq!(monitor.summary().network.received_rate, None);
        assert!(monitor.summary().network.sent > 0);
        monitor.sampled_at = 1_000_000_000;
        monitor.sample_network(false, false, 3_000_000_000);
        assert!(monitor.summary().fresh.system_network);
        assert!(monitor.summary().network.sent_rate.is_some());
        assert!(monitor.summary().network.received_rate.is_some());

        monitor.stop_network();
        assert!(!monitor.summary().fresh.system_network);
        assert_eq!(monitor.summary().network.sent_rate, None);
        // First sample after the pause only sets the baseline.
        monitor.sampled_at = 3_000_000_000;
        monitor.sample_network(true, false, 5_000_000_000);
        assert!(!monitor.summary().fresh.system_network);
        assert_eq!(monitor.summary().network.sent_rate, None);
        assert_eq!(monitor.summary().network.received_rate, None);
        assert!(monitor.summary().network.sent > 0);
        // The next full interval produces rates.
        monitor.sampled_at = 5_000_000_000;
        monitor.sample_network(false, false, 7_000_000_000);
        assert!(monitor.summary().fresh.system_network);
        assert!(monitor.summary().network.sent_rate.is_some());
        assert!(monitor.summary().network.received_rate.is_some());
    }

    #[test]
    fn network_figures_are_read_only_in_the_network_view() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        let network_view = Needs {
            network: true,
            system_network: true,
            ..Needs::NONE
        };
        monitor.refresh(network_view);
        let available = monitor.network.is_some();
        let me = monitor.process(pid).unwrap();
        if available {
            assert!(me.network_sent.is_some());
            assert_eq!(me.network_sent_rate, None, "first sample is a baseline");
        } else {
            assert_eq!(me.network_sent, None, "fallback shows — per process");
            assert_eq!(me.network_sent_rate, None);
        }
        // The first machine network sample is a baseline too: no rates/gap.
        assert!(!monitor.summary().fresh.system_network);
        assert!(monitor.summary().network.sent > 0);
        assert_eq!(monitor.summary().network.sent_rate, None);
        assert_eq!(monitor.summary().network.received_rate, None);

        monitor.refresh(network_view);
        assert!(monitor.summary().fresh.system_network);
        assert!(monitor.summary().network.sent_rate.is_some());
        assert!(monitor.summary().network.received_rate.is_some());
        if available {
            assert!(monitor.process(pid).unwrap().network_sent_rate.is_some());
        }

        // Leaving the Network view drops the manager and clears its figures.
        monitor.refresh(Needs {
            memory: true,
            ..Needs::NONE
        });
        assert!(monitor.network.is_none());
        assert!(!monitor.network_available());
        assert_eq!(monitor.process(pid).unwrap().network_sent, None);
        assert_eq!(monitor.summary().network.sent_rate, None);
        assert!(!monitor.summary().fresh.system_network);
    }

    #[test]
    fn first_sample_after_a_pause_only_sets_the_baseline() {
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.summary().fresh.system_cpu && monitor.summary().fresh.system_memory);
        let pid = std::process::id() as pid_t;
        let group = monitor.process(pid).unwrap().group;

        monitor.resume();
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).unwrap();
        assert_eq!(me.cpu, None, "no average over the pause");
        assert!(me.memory.is_some(), "memory is current");
        assert!(
            !monitor.summary().fresh.system_cpu,
            "machine shares kept from before the pause are not fresh"
        );
        assert!(
            monitor.summary().fresh.system_memory,
            "memory is read fresh even when CPU is only a baseline"
        );
        assert_eq!(monitor.group(group).unwrap().readable_cpu(), None);
        assert!(
            monitor.groups.values().all(|g| g.readable_cpu().is_none()),
            "no group shows a partial sum"
        );

        // The next sample measures from the baseline.
        monitor.cpu_ticks = Some(CpuTicks::default());
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.summary().fresh.system_cpu);
        assert!(monitor.process(pid).unwrap().cpu.is_some());
        assert!(monitor.group(group).unwrap().readable_cpu().is_some());
    }

    #[test]
    fn a_view_that_reads_no_usage_leaves_processes_readable() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;

        // A view that needs only machine memory never reads proc_pid_rusage.
        monitor.refresh(Needs {
            system_memory: true,
            ..Needs::NONE
        });
        let me = monitor.process(pid).expect("own process");
        assert!(
            me.readable,
            "no read failed, so it is not marked unreadable"
        );
        assert_eq!(me.cpu, None);
        assert_eq!(me.memory, None);

        // Back in a view that reads usage, the first sample is a baseline;
        // memory is current at once and the process is no longer unreadable.
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert!(me.readable);
        assert_eq!(me.cpu, None, "the first read after the gap is a baseline");
        assert!(me.memory.is_some_and(|memory| memory > 0));
        // The process may share a group with other processes (for example
        // when launched from an app with a bundle identifier), so compare the
        // group's count with its own unreadable members rather than assuming
        // the group holds only this process.
        let group = monitor.group(me.group).expect("group exists");
        let unreadable = group
            .members
            .iter()
            .filter(|&&member| {
                monitor
                    .process(member)
                    .is_some_and(|process| !process.readable)
            })
            .count();
        assert_eq!(
            group.unreadable, unreadable,
            "own process is readable and the group counts only unreadable members"
        );

        // The next sample measures a real interval with a sane CPU figure.
        std::thread::sleep(std::time::Duration::from_millis(50));
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        let cpu = me.cpu.expect("CPU measured after the baseline");
        let cores = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1) as f32;
        assert!(
            cpu.is_finite() && (0.0..=100.0 * cores).contains(&cpu),
            "CPU {cpu}% is not a sane share of {cores} cores"
        );
        assert!(me.memory.is_some_and(|memory| memory > 0));
    }

    const DISK_NEEDS: Needs = Needs {
        disk: true,
        system_disk: true,
        ..Needs::NONE
    };

    #[test]
    fn disk_view_reads_only_disk_figures() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        // A view without usage first, so the first Disk sample is a baseline
        // for per-process rates.
        monitor.refresh(Needs {
            system_memory: true,
            ..Needs::NONE
        });
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("own process");
        assert!(me.bytes_read.is_some());
        assert!(me.bytes_written.is_some());
        assert_eq!(me.read_rate, None, "baseline sample shows no rate");
        assert_eq!(me.write_rate, None, "baseline sample shows no rate");
        assert_eq!(me.cpu, None);
        assert_eq!(me.cpu_time, None);
        assert_eq!(me.threads, None);
        assert_eq!(me.memory, None);
        assert_eq!(me.compressed, None);
        let summary = *monitor.summary();
        assert!(summary.disk.bytes_read.is_some());
        assert!(summary.disk.bytes_written.is_some());
        assert_eq!(summary.disk.read_rate, None);
        assert_eq!(summary.disk.write_rate, None);
        assert!(!summary.fresh.system_disk);
        let group = monitor.group(me.group).expect("own group");
        assert!(group.readable_bytes_written().is_some());
        assert_eq!(group.readable_write_rate(), None);

        // The next sample measures rates over the interval.
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert!(
            me.read_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );
        assert!(
            me.write_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );
        let summary = *monitor.summary();
        assert!(summary.disk.read_rate.is_some());
        assert!(summary.disk.write_rate.is_some());
        assert!(summary.fresh.system_disk);
        let group = monitor.group(me.group).expect("own group");
        assert!(group.readable_write_rate().is_some());
        assert!(group.readable_read_rate().is_some());

        // Other views do not show disk figures and do not read them.
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert_eq!(me.bytes_read, None);
        assert_eq!(me.bytes_written, None);
        assert_eq!(me.read_rate, None);
        assert_eq!(me.write_rate, None);
        assert!(me.memory.is_some() && me.cpu.is_some());
        assert!(!monitor.summary().fresh.system_disk);
    }

    #[test]
    fn switching_from_all_to_disk_takes_a_process_baseline() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(ALL_NEEDS);
        let me = monitor.process(pid).expect("own process");
        assert!(me.cpu.is_some() && me.memory.is_some());
        assert_eq!(me.bytes_read, None);
        assert_eq!(me.bytes_written, None);
        assert_eq!(me.read_rate, None);
        assert_eq!(me.write_rate, None);

        // All reads usage for CPU and memory, but not the disk counters;
        // the first Disk sample over a full interval is still a baseline.
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert!(me.bytes_read.is_some());
        assert!(me.bytes_written.is_some());
        assert_eq!(me.read_rate, None, "baseline sample shows no rate");
        assert_eq!(me.write_rate, None, "baseline sample shows no rate");
        let group = monitor.group(me.group).expect("own group");
        assert!(group.readable_bytes_written().is_some());
        assert_eq!(group.readable_read_rate(), None);
        assert_eq!(group.readable_write_rate(), None);

        // The next Disk sample measures rates from the baseline.
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert!(
            me.read_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );
        assert!(
            me.write_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );

        // Back in All the counters stop; returning to Disk is a baseline
        // again rather than a rate spanning the time All was shown.
        monitor.refresh(ALL_NEEDS);
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert_eq!(me.read_rate, None);
        assert_eq!(me.write_rate, None);
    }

    #[test]
    fn disk_rates_show_nothing_after_a_pause() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(DISK_NEEDS);
        assert_eq!(
            monitor.process(pid).unwrap().write_rate,
            None,
            "launching in Disk only sets the baseline"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        assert!(monitor.summary().fresh.system_disk);

        monitor.resume();
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("own process");
        assert_eq!(me.read_rate, None, "no average over the pause");
        assert_eq!(me.write_rate, None, "no average over the pause");
        assert!(me.bytes_read.is_some() && me.bytes_written.is_some());
        let summary = *monitor.summary();
        assert_eq!(summary.disk.read_rate, None);
        assert_eq!(summary.disk.write_rate, None);
        assert!(summary.disk.bytes_read.is_some());
        assert!(summary.disk.bytes_written.is_some());
        assert!(!summary.fresh.system_disk);
        let group = monitor.group(me.group).expect("own group");
        assert_eq!(group.readable_read_rate(), None);
        assert_eq!(group.readable_write_rate(), None);

        // The next sample measures from the baseline.
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("still tracked");
        assert!(
            me.read_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );
        assert!(
            me.write_rate
                .is_some_and(|rate| rate.is_finite() && rate >= 0.0)
        );
        assert!(monitor.summary().fresh.system_disk);
    }

    #[test]
    fn process_disk_rates_follow_written_bytes() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(DISK_NEEDS);
        monitor.refresh(DISK_NEEDS);
        let before = monitor
            .process(pid)
            .and_then(|process| process.bytes_written)
            .expect("cumulative written bytes");
        let folder = crate::test_folder::TestFolder::new();
        {
            use std::io::Write;
            let mut file = std::fs::File::create(folder.join("written")).expect("temp file");
            file.write_all(&[0x5a; 1024 * 1024]).expect("write");
            file.sync_all().expect("sync");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        monitor.refresh(DISK_NEEDS);
        let me = monitor.process(pid).expect("own process");
        let after = me.bytes_written.expect("cumulative written bytes");
        assert!(after > before, "bytes written grow after a file write");
        let rate = me.write_rate.expect("write rate after an interval");
        assert!(rate.is_finite() && rate > 0.0, "write rate {rate}");
        assert_eq!(bytes_per_second(5_000_000, 1_000_000_000), 5_000_000.0);
        assert_eq!(bytes_per_second(1024, 0), 0.0);
    }

    const ENERGY_NEEDS: Needs = Needs {
        energy: true,
        ..Needs::NONE
    };

    #[test]
    fn average_watts_needs_two_readings() {
        const SECOND: u64 = 1_000_000_000;
        // 3 J over 2 s.
        let (before, now) = (Some(5 * SECOND), Some(8 * SECOND));
        assert_eq!(average_watts(before, now, 2 * SECOND), Some(1.5));
        assert_eq!(average_watts(now, now, 2 * SECOND), Some(0.0));
        assert_eq!(average_watts(None, now, 2 * SECOND), None);
        assert_eq!(average_watts(before, None, 2 * SECOND), None);
        assert_eq!(average_watts(None, None, 2 * SECOND), None);
        assert_eq!(average_watts(before, now, 0), None);
        assert_eq!(average_watts(now, before, SECOND), None, "never negative");
    }

    /// Whether this machine counts energy; false on Intel Macs and some
    /// virtual machines, where every power figure must stay undisclosed.
    fn counts_energy() -> bool {
        let pid = std::process::id() as pid_t;
        sys::usage(pid, false, true).is_some_and(|usage| usage.energy_nj.is_some())
    }

    #[test]
    fn power_is_measured_only_between_two_energy_samples() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        let power = |monitor: &Monitor| monitor.process(pid).expect("own process").power;
        let disclosed = counts_energy();
        let interval = || std::thread::sleep(std::time::Duration::from_millis(20));

        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor), None, "launching only sets the baseline");
        assert!(
            monitor
                .groups
                .values()
                .all(|g| g.readable_power().is_none())
        );
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor).is_some(), disclosed);
        assert!(power(&monitor).is_none_or(|watts| (0.0..500.0).contains(&watts)));
        let me = monitor.process(pid).unwrap();
        assert!(me.cpu.is_none() && me.memory.is_none() && me.bytes_read.is_none());
        let kept = power(&monitor);
        monitor.refresh_keeping_rates(ENERGY_NEEDS);
        assert_eq!(power(&monitor), kept);

        monitor.resume();
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor), None, "no average over the pause");
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor).is_some(), disclosed);

        // Another view reads no energy, even right after this one.
        monitor.refresh_keeping_rates(ALL_NEEDS);
        assert_eq!(power(&monitor), None);
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor), None, "no average over the other view");
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor).is_some(), disclosed);

        // A reused pid is a new process: it starts from its own baseline.
        let process = monitor.processes.get_mut(&pid).unwrap();
        process.identity.unique_id += 1;
        process.energy_nj = Some(1);
        interval();
        monitor.refresh(ENERGY_NEEDS);
        assert_eq!(power(&monitor), None, "nothing from the old process");
    }

    #[test]
    fn machine_power_adds_up_the_readable_processes() {
        let mut monitor = fake_monitor();
        for (pid, power) in [(4, Some(0.5)), (6, Some(0.25)), (8, None)] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.energy_nj = Some(1);
            process.power = power;
        }
        let needs = Needs {
            system_power: true,
            ..ENERGY_NEEDS
        };
        monitor.sample_power(needs, false);
        assert_eq!(
            monitor.summary().power,
            PowerSummary {
                readable: 3,
                watts: Some(0.75)
            }
        );
        assert!(monitor.summary().fresh.includes(needs));
        monitor.sample_power(needs, true);
        assert_eq!(monitor.summary().power.watts, Some(0.75));
        assert!(!monitor.summary().fresh.system_power, "kept, not measured");

        for process in monitor.processes.values_mut() {
            process.power = None;
        }
        monitor.sample_power(needs, false);
        assert_eq!(monitor.summary().power.watts, None, "unknown is not 0 W");
        assert_eq!(monitor.summary().power.readable, 3);
        assert!(!monitor.summary().fresh.system_power);

        monitor.sample_power(Needs::NONE, false);
        assert_eq!(monitor.summary().power, PowerSummary::default());
        assert_eq!(monitor.summary().battery, None);
    }

    #[test]
    fn power_sums_readable_members_and_sorts_as_displayed() {
        let mut monitor = fake_monitor();
        for (pid, power) in [(4, 0.5), (6, 0.25), (8, 2.0), (9, 0.001), (10, 0.004)] {
            monitor.processes.get_mut(&pid).unwrap().power = Some(power);
        }
        monitor.processes.get_mut(&5).unwrap().readable = false;
        let figures = |id| {
            monitor
                .visible_group_figures(id, &Filter::default(), Hidden::default())
                .unwrap()
        };
        assert_eq!(figures(2).readable_power(), Some(0.75));
        assert_eq!(figures(2).unreadable, 1);
        assert_eq!(figures(1).readable_power(), None, "no member is measured");

        let sort = Sort {
            column: Column::Power,
            ascending: false,
        };
        let mut ids = Vec::new();
        monitor.visible_groups(sort, &Filter::default(), Hidden::default(), &mut ids);
        let names: Vec<_> = ids
            .iter()
            .map(|&id| monitor.group(id).unwrap().name.as_ref())
            .collect();
        // Brave Browser and node both read 0.00 W, so they keep name order.
        assert_eq!(
            names,
            ["Safari", "Terminal", "Brave Browser", "node", "macOS"]
        );
        let mut members = Vec::new();
        monitor.visible_members(2, sort, &Filter::default(), &mut members);
        assert_eq!(members[..2], [4, 6], "unmeasured members come last");
    }

    const GPU_NEEDS: Needs = Needs {
        gpu: true,
        system_gpu: true,
        ..Needs::NONE
    };

    const SECOND: u64 = 1_000_000_000;

    /// Percent and nanoseconds of the GPU that `pid` shows.
    fn gpu_of(monitor: &Monitor, pid: pid_t) -> (Option<f32>, Option<u64>) {
        let process = monitor.process(pid).unwrap();
        (process.gpu, process.gpu_time)
    }

    #[test]
    fn gpu_use_needs_two_readings_and_reads_zero_without_clients() {
        let mut monitor = fake_monitor();
        let first = gpu::tests::reading(&[(1, 4, 3 * SECOND)]);
        monitor.apply_gpu(Some(first.clone()), 10 * SECOND, false, false);
        assert_eq!(gpu_of(&monitor, 4), (None, Some(3 * SECOND)));
        assert_eq!(gpu_of(&monitor, 6), (None, Some(0)));
        assert_eq!(monitor.summary().gpu.processes, Some(1));
        assert_eq!(monitor.summary().gpu.usage, None, "only a baseline");

        // Two clients of one process, one of them just opened.
        let second = gpu::tests::reading(&[(1, 4, 3 * SECOND + SECOND / 2), (2, 4, SECOND / 2)]);
        monitor.apply_gpu(Some(second.clone()), 12 * SECOND, false, false);
        assert_eq!(gpu_of(&monitor, 4), (Some(50.0), Some(4 * SECOND)));
        assert_eq!(gpu_of(&monitor, 6), (Some(0.0), Some(0)));
        monitor.add_up();
        let group = &monitor.groups[&monitor.processes[&4].group];
        assert_eq!(group.readable_gpu(), Some(50.0));
        assert_eq!(group.readable_gpu_time(), Some(4 * SECOND));
        // The whole says the same as the rows, however brief its bursts.
        assert_eq!(monitor.summary().gpu.usage, Some(50.0));

        // A switch too soon to measure keeps the figure; a pause does not.
        monitor.apply_gpu(Some(second.clone()), 12 * SECOND + 1, false, true);
        assert_eq!(gpu_of(&monitor, 4).0, Some(50.0));
        assert_eq!(monitor.summary().gpu.usage, Some(50.0));
        let third = gpu::tests::reading(&[(1, 4, 90 * SECOND)]);
        monitor.apply_gpu(Some(third.clone()), 200 * SECOND, true, false);
        assert_eq!(gpu_of(&monitor, 4).0, None, "no average over the pause");
        assert_eq!(monitor.summary().gpu.usage, None);
    }

    #[test]
    fn an_unreadable_gpu_is_unknown_and_not_measured_over() {
        let mut monitor = fake_monitor();
        let reading = |time| gpu::tests::reading(&[(1, 4, time)]);
        monitor.apply_gpu(Some(reading(0)), 10 * SECOND, false, false);
        monitor.apply_gpu(None, 12 * SECOND, false, false);
        monitor.add_up();
        for pid in [4, 6] {
            assert_eq!(gpu_of(&monitor, pid), (None, None));
        }
        assert_eq!(monitor.summary().gpu, GpuSummary::default());
        for group in monitor.groups.values() {
            assert_eq!(group.readable_gpu(), None);
            assert_eq!(group.readable_gpu_time(), None);
            assert_eq!(group.unreadable, group.members.len());
        }
        monitor.apply_gpu(Some(reading(SECOND)), 14 * SECOND, false, false);
        assert_eq!(gpu_of(&monitor, 4), (None, Some(SECOND)));
    }

    #[test]
    fn a_reused_pid_takes_no_gpu_time_from_the_process_before() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(Needs::NONE);
        let first = gpu::tests::reading(&[(1, pid, 500 * SECOND)]);
        monitor.apply_gpu(Some(first.clone()), 10 * SECOND, false, false);
        monitor.processes.get_mut(&pid).unwrap().identity.unique_id += 1;
        monitor.refresh(Needs::NONE);
        monitor.reads_gpu_last = true;
        monitor.gpu_reading = Some((10 * SECOND, first));
        let second = gpu::tests::reading(&[(2, pid, SECOND)]);
        monitor.apply_gpu(Some(second.clone()), 12 * SECOND, false, false);
        assert_eq!(gpu_of(&monitor, pid), (Some(50.0), Some(SECOND)));
    }

    #[test]
    fn the_gpu_is_read_only_in_its_view() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(ALL_NEEDS);
        assert!(!monitor.reads_gpu_last && monitor.gpu_reading.is_none());
        assert_eq!(monitor.summary().gpu, GpuSummary::default());
        monitor.refresh(GPU_NEEDS);
        assert!(monitor.reads_gpu_last);
        assert_eq!(gpu_of(&monitor, pid).0, None, "only a baseline");
        let me = monitor.process(pid).unwrap();
        assert!(me.cpu.is_none() && me.memory.is_none());
        monitor.refresh(ALL_NEEDS);
        assert!(!monitor.reads_gpu_last && monitor.gpu_reading.is_none());
        assert_eq!(gpu_of(&monitor, pid), (None, None));
        assert_eq!(monitor.summary().gpu, GpuSummary::default());
        assert!(!monitor.summary().fresh.system_gpu);
    }

    #[test]
    fn gpu_columns_sort_as_displayed() {
        let mut monitor = fake_monitor();
        for (pid, gpu) in [(4, 0.0), (6, 0.04), (8, 61.0)] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.gpu = Some(gpu);
            process.gpu_time = Some(pid as u64);
        }
        let process = |pid| &monitor.processes[&pid];
        let sort = |column| Sort {
            column,
            ascending: false,
        };
        assert_eq!(compare_gpu(process(4).gpu, process(6).gpu), Ordering::Equal);
        assert_eq!(compare_gpu(None, Some(0.0)), Ordering::Less);
        for column in [Column::Gpu, Column::GpuTime] {
            let order = compare_processes(process(8), process(4), sort(column));
            assert_eq!(order, Ordering::Less, "the highest first");
        }
    }

    #[test]
    fn a_group_prevents_sleep_if_any_visible_member_does() {
        let mut monitor = fake_monitor();
        for process in monitor.processes.values_mut() {
            process.preventing_sleep = Some(false);
        }
        // Terminal's Apple member 4 and Brave Browser's 9 hold assertions.
        for pid in [4, 9] {
            monitor.processes.get_mut(&pid).unwrap().preventing_sleep = Some(true);
        }
        monitor.add_up();
        assert_eq!(monitor.group(2).unwrap().preventing_sleep, Some(true));
        assert_eq!(monitor.group(3).unwrap().preventing_sleep, Some(false));
        let group = |id, hidden| {
            monitor
                .visible_group_figures(id, &Filter::default(), hidden)
                .unwrap()
                .preventing_sleep
        };
        assert_eq!(group(2, Hidden::default()), Some(true));
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        assert_eq!(group(2, apple), Some(false), "its holder is hidden");

        let sort = Sort {
            column: Column::PreventingSleep,
            ascending: false,
        };
        let mut ids = Vec::new();
        monitor.visible_groups(sort, &Filter::default(), Hidden::default(), &mut ids);
        ids.truncate(2);
        ids.sort_unstable();
        assert_eq!(ids, [2, 4], "the ones preventing sleep come first");
        let mut members = Vec::new();
        monitor.visible_members(2, sort, &Filter::default(), &mut members);
        assert_eq!(members[0], 4);

        // Not read for a view that does not show it.
        monitor.sample_sleep(false);
        monitor.add_up();
        assert_eq!(monitor.process(4).unwrap().preventing_sleep, None);
        assert_eq!(monitor.group(2).unwrap().preventing_sleep, None);
    }

    #[test]
    fn sleep_is_known_for_processes_of_every_user() {
        let mut monitor = Monitor::new();
        monitor.refresh(Needs {
            sleep: true,
            ..Needs::NONE
        });
        let me = std::process::id() as pid_t;
        assert_eq!(monitor.process(me).unwrap().preventing_sleep, Some(false));
        // launchd belongs to root and never holds one itself.
        assert_eq!(monitor.process(1).unwrap().preventing_sleep, Some(false));
    }

    #[test]
    fn keeping_rates_keeps_cpu_figures_and_machine_shares() {
        let mut monitor = Monitor::new();
        let pid = std::process::id() as pid_t;
        monitor.refresh(ALL_NEEDS);
        let cpu = monitor.process(pid).unwrap().cpu;
        let shares = (
            monitor.summary().cpu_user,
            monitor.summary().cpu_system,
            monitor.summary().cpu_idle,
        );
        assert!(cpu.is_some());
        assert!(shares.0 + shares.1 + shares.2 > 0.0);

        monitor.refresh_keeping_rates(ALL_NEEDS);
        assert_eq!(monitor.process(pid).unwrap().cpu, cpu);
        assert_eq!(
            (
                monitor.summary().cpu_user,
                monitor.summary().cpu_system,
                monitor.summary().cpu_idle,
            ),
            shares
        );
        assert!(
            !monitor.summary().fresh.system_cpu,
            "kept shares are not a fresh CPU interval"
        );
        assert!(monitor.summary().fresh.system_memory);

        // The next normal sample measures a fresh interval from the kept
        // counters, with a fresh CPU figure and machine shares.
        std::thread::sleep(std::time::Duration::from_millis(50));
        monitor.cpu_ticks = Some(CpuTicks::default());
        monitor.refresh(ALL_NEEDS);
        assert!(monitor.summary().fresh.system_cpu);
        assert!(monitor.process(pid).unwrap().cpu.is_some());
        let total =
            monitor.summary().cpu_user + monitor.summary().cpu_system + monitor.summary().cpu_idle;
        assert!((total - 100.0).abs() < 0.5);
    }

    #[test]
    fn cpu_shares_restart_after_the_figure_was_not_sampled() {
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        let shares = (
            monitor.summary().cpu_user,
            monitor.summary().cpu_system,
            monitor.summary().cpu_idle,
        );

        assert!(
            monitor.summary().fresh.system_cpu,
            "first sample covers since boot"
        );

        // Switch to Memory view: machine CPU figures are no longer read.
        let memory_view = Needs {
            memory: true,
            system_memory: true,
            ..Needs::NONE
        };
        monitor.refresh(memory_view);
        assert!(!monitor.summary().fresh.system_cpu);
        assert!(monitor.summary().fresh.system_memory);
        assert!(!monitor.summary().fresh.system_cpu);

        // Back to CPU: the first sample is a baseline, so the old shares
        // stay instead of averaging the time in between.
        monitor.refresh(ALL_NEEDS);
        assert_eq!(
            (
                monitor.summary().cpu_user,
                monitor.summary().cpu_system,
                monitor.summary().cpu_idle,
            ),
            shares
        );
        assert!(!monitor.summary().fresh.system_cpu);
        // The next sample measures a fresh interval. Resetting the stored
        // baseline ticks makes the test independent of the clock's tick rate.
        monitor.cpu_ticks = Some(CpuTicks::default());
        monitor.refresh(ALL_NEEDS);
        let total =
            monitor.summary().cpu_user + monitor.summary().cpu_system + monitor.summary().cpu_idle;
        assert!((total - 100.0).abs() < 0.5);
        assert!(monitor.summary().fresh.system_cpu);
    }

    #[test]
    fn visible_lists_follow_filter_and_sort() {
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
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

        // The new columns sort groups too, unreadable ones last.
        monitor.refresh(Needs {
            cpu_time: true,
            threads: true,
            compressed: true,
            ..ALL_NEEDS
        });
        for column in [Column::CpuTime, Column::Threads, Column::CompressedMemory] {
            let sort = Sort {
                column,
                ascending: false,
            };
            monitor.visible_groups(sort, &Filter::default(), Hidden::default(), &mut groups);
            let value = |id: &GroupId| {
                let group = monitor.group(*id).unwrap();
                match column {
                    Column::CpuTime => group.readable_cpu_time(),
                    Column::Threads => group.readable_threads(),
                    Column::CompressedMemory => group.readable_compressed(),
                    _ => unreachable!(),
                }
                .unwrap_or(0)
            };
            assert!(
                groups.windows(2).all(|w| value(&w[0]) >= value(&w[1])),
                "{column:?} not sorted"
            );
        }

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

    fn add_group(monitor: &mut Monitor, id: GroupId, key: Key, members: &[pid_t]) {
        let name = key.name().into();
        monitor.groups.insert(
            id,
            TrackedGroup {
                id,
                shown_name: shown_name(&key, &name),
                name,
                key,
                members: members.to_vec(),
                only_extensions: false,
                cpu: 0.0,
                cpu_time: 0,
                threads: 0,
                memory: 0,
                compressed: 0,
                bytes_read: 0,
                bytes_written: 0,
                read_rate: 0.0,
                write_rate: 0.0,
                network_sent: 0,
                network_received: 0,
                network_sent_rate: 0.0,
                network_received_rate: 0.0,
                power: 0.0,
                gpu: 0.0,
                gpu_time: 0,
                preventing_sleep: None,
                unreadable: 0,
                measured: 0,
                memory_readable: 0,
                cpu_time_readable: 0,
                threads_readable: 0,
                compressed_readable: 0,
                bytes_read_readable: 0,
                bytes_written_readable: 0,
                read_rate_measured: 0,
                write_rate_measured: 0,
                network_readable: 0,
                network_rate_readable: 0,
                power_measured: 0,
                gpu_measured: 0,
                gpu_time_readable: 0,
                lowest_pid: 0,
            },
        );
    }

    fn add_process(
        monitor: &mut Monitor,
        pid: pid_t,
        group: GroupId,
        path: &str,
        cpu: Option<f32>,
        memory: Option<u64>,
    ) {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let known = known::find(pid, &name, Some(path));
        monitor.processes.insert(
            pid,
            TrackedProcess {
                pid,
                uid: 501,
                name,
                running: None,
                helper: None,
                path: Some(path.to_owned()),
                known,
                group,
                project: None,
                holder: None,
                held: Vec::new(),
                repository: None,
                branch: None,
                folder_read: false,
                identity: Identity {
                    unique_id: pid as u64,
                    version: 1,
                },
                check_at: None,
                cpu,
                cpu_time: None,
                threads: None,
                memory,
                args: None,
                bundle_id: None,
                starter_app: None,
                started_ns: 0,
                abandoned: false,
                compressed: None,
                bytes_read: None,
                bytes_written: None,
                read_rate: None,
                write_rate: None,
                network_sent: None,
                network_received: None,
                network_sent_rate: None,
                network_received_rate: None,
                network_readable: true,
                network_sent_prev: 0,
                network_received_prev: 0,
                network_seen: false,
                cpu_ns: 0,
                disk_bytes_read: 0,
                disk_bytes_written: 0,
                power: None,
                gpu: None,
                gpu_time: None,
                gpu_ledger: Ledger::default(),
                preventing_sleep: None,
                energy_nj: None,
                readable: memory.is_some(),
                seen: 0,
                ppid: 0,
                parent_identity: None,
                strings_read: false,
                abandoned_checked: 0,
                descriptors_ruled_out: false,
            },
        );
    }

    fn fake_monitor() -> Monitor {
        let mut monitor = Monitor::default();
        let groups: [(GroupId, Key, &[pid_t]); 5] = [
            (1, Key::System, &[1, 2, 3]),
            (
                2,
                Key::App("/Applications/Terminal.app".to_owned()),
                &[4, 5, 6, 7],
            ),
            (
                3,
                Key::App("/System/Applications/Safari.app".to_owned()),
                &[8],
            ),
            (
                4,
                Key::App("/Applications/Brave Browser.app".to_owned()),
                &[9],
            ),
            (5, Key::Other("node".to_owned()), &[10]),
        ];
        for (id, key, members) in groups {
            add_group(&mut monitor, id, key, members);
        }
        let signatures = [
            ("/Applications/Terminal.app", Signature::Apple),
            (
                "/Applications/Terminal.app/Contents/MacOS/Terminal",
                Signature::Apple,
            ),
            ("/bin/zsh", Signature::Apple),
            ("/Users/me/build/tool", Signature::Unsigned),
            (
                "/opt/homebrew/bin/cargo",
                Signature::DeveloperId {
                    name: "Homebrew".to_owned(),
                    team: "HOME123456".to_owned(),
                },
            ),
            ("/System/Applications/Safari.app", Signature::Apple),
            (
                "/System/Applications/Safari.app/Contents/MacOS/Safari",
                Signature::Apple,
            ),
            (
                "/Applications/Brave Browser.app",
                Signature::DeveloperId {
                    name: "Brave Software, Inc.".to_owned(),
                    team: "KL8N8XSYF4".to_owned(),
                },
            ),
            (
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                Signature::DeveloperId {
                    name: "Brave Software, Inc.".to_owned(),
                    team: "KL8N8XSYF4".to_owned(),
                },
            ),
            (
                "/opt/homebrew/bin/node",
                Signature::DeveloperId {
                    name: "Node".to_owned(),
                    team: "NODE123456".to_owned(),
                },
            ),
        ];
        {
            let mut cache = monitor.signatures.borrow_mut();
            for (path, signature) in signatures {
                cache.insert(path, signature);
            }
        }
        add_process(&mut monitor, 1, 1, "/usr/libexec/logd", Some(0.5), None);
        add_process(&mut monitor, 2, 1, "/bin/ls", Some(0.5), Some(50));
        add_process(&mut monitor, 3, 1, "/usr/sbin/sysctl", Some(0.5), Some(50));
        add_process(
            &mut monitor,
            4,
            2,
            "/Applications/Terminal.app/Contents/MacOS/Terminal",
            Some(1.0),
            Some(100),
        );
        add_process(&mut monitor, 5, 2, "/bin/zsh", Some(2.0), Some(200));
        add_process(
            &mut monitor,
            6,
            2,
            "/Users/me/build/tool",
            Some(4.0),
            Some(400),
        );
        add_process(
            &mut monitor,
            7,
            2,
            "/opt/homebrew/bin/cargo",
            Some(8.0),
            Some(800),
        );
        add_process(
            &mut monitor,
            8,
            3,
            "/System/Applications/Safari.app/Contents/MacOS/Safari",
            Some(1.0),
            Some(1000),
        );
        add_process(
            &mut monitor,
            9,
            4,
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            Some(1.0),
            Some(2000),
        );
        add_process(
            &mut monitor,
            10,
            5,
            "/opt/homebrew/bin/node",
            Some(1.0),
            Some(3000),
        );
        monitor
    }

    fn visible_names(monitor: &Monitor, filter: &Filter, hidden: Hidden) -> Vec<String> {
        let mut ids = Vec::new();
        monitor.visible_groups(Sort::default(), filter, hidden, &mut ids);
        ids.into_iter()
            .map(|id| monitor.group(id).unwrap().name.to_string())
            .collect()
    }

    #[test]
    fn hide_options_hide_exactly_their_groups() {
        let monitor = fake_monitor();
        let all = visible_names(&monitor, &Filter::default(), Hidden::default());
        assert_eq!(all.len(), 5);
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
        assert_eq!(names.len(), 4);
        assert_eq!(
            monitor.hidden_counts(macos),
            HiddenCounts {
                processes: 3,
                apps: 0
            }
        );

        // Hide Apple Apps hides the Apple-signed app with only Apple
        // processes, but keeps an Apple app group visible through the
        // unsigned and Developer ID processes started from it.
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        let names = visible_names(&monitor, &Filter::default(), apple);
        assert!(!names.contains(&"Safari".to_owned()));
        assert!(names.contains(&"Terminal".to_owned()));
        assert!(names.contains(&"Brave Browser".to_owned()));
        assert!(names.contains(&"macOS".to_owned()));
        assert_eq!(names.len(), 4);

        let terminal = monitor
            .visible_group_figures(2, &Filter::default(), apple)
            .expect("Terminal stays visible with its non-Apple processes");
        assert_eq!(terminal.members, 2);
        assert_eq!(terminal.cpu, 12.0);
        assert_eq!(terminal.memory, 1200);
        assert_eq!(terminal.readable_cpu(), Some(12.0));
        assert_eq!(terminal.readable_memory(), Some(1200));
        let mut members = Vec::new();
        monitor.visible_members_with_hidden(
            2,
            Sort {
                column: Column::Pid,
                ascending: true,
            },
            &Filter::default(),
            apple,
            &mut members,
        );
        assert_eq!(members, [6, 7]);
        assert_eq!(monitor.process(6).unwrap().name, "tool");
        assert_eq!(monitor.process(7).unwrap().name, "cargo");
        assert!(
            monitor
                .visible_group_figures(3, &Filter::default(), apple)
                .is_none(),
            "Safari has only Apple-signed members and is hidden"
        );
        assert_eq!(
            monitor.hidden_counts(apple),
            HiddenCounts {
                processes: 3,
                apps: 1
            }
        );

        let both = Hidden {
            macos: true,
            apple: true,
        };
        let names = visible_names(&monitor, &Filter::default(), both);
        assert_eq!(names.len(), 3);
        assert!(!names.contains(&"macOS".to_owned()));
        assert!(!names.contains(&"Safari".to_owned()));
        assert!(names.contains(&"Terminal".to_owned()));
        assert_eq!(
            monitor.hidden_counts(both),
            HiddenCounts {
                processes: 6,
                apps: 1
            }
        );
    }

    #[test]
    fn new_columns_sum_and_sort_by_visible_members() {
        let mut monitor = fake_monitor();
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        // Hidden Apple members of Terminal (4, 5) have huge figures; its
        // visible members (6, 7) add up to 300, 5 threads and 300 bytes.
        // Brave Browser (9) is second with 500, 9 and 500. If sorting saw
        // the hidden members, Terminal would sort above Brave.
        for (pid, cpu_time, threads, compressed) in [
            (4, 10_000, 100, 10_000),
            (5, 10_000, 100, 10_000),
            (6, 100, 2, 100),
            (7, 200, 3, 200),
            (9, 500, 9, 500),
        ] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.cpu_time = Some(cpu_time);
            process.threads = Some(threads);
            process.compressed = Some(compressed);
        }
        let terminal = monitor
            .visible_group_figures(2, &Filter::default(), apple)
            .unwrap();
        assert_eq!(terminal.readable_cpu_time(), Some(300));
        assert_eq!(terminal.readable_threads(), Some(5));
        assert_eq!(terminal.readable_compressed(), Some(300));
        for column in [Column::CpuTime, Column::Threads, Column::CompressedMemory] {
            let mut groups = Vec::new();
            monitor.visible_groups(
                Sort {
                    column,
                    ascending: false,
                },
                &Filter::default(),
                apple,
                &mut groups,
            );
            let names: Vec<_> = groups
                .iter()
                .map(|&id| monitor.group(id).unwrap().name.as_ref())
                .collect();
            assert_eq!(&names[..2], ["Brave Browser", "Terminal"], "{column:?}");
            let values: Vec<_> = groups
                .iter()
                .map(|&id| {
                    let figures = monitor
                        .visible_group_figures(id, &Filter::default(), apple)
                        .unwrap();
                    match column {
                        Column::CpuTime => figures.readable_cpu_time(),
                        Column::Threads => figures.readable_threads(),
                        Column::CompressedMemory => figures.readable_compressed(),
                        _ => unreachable!(),
                    }
                    .unwrap_or(0)
                })
                .collect();
            assert!(
                values.windows(2).all(|pair| pair[0] >= pair[1]),
                "{column:?}: {values:?}"
            );
        }
    }

    /// Two of Apple's apps with one name in Spanish, and an app of another
    /// developer.
    pub(crate) fn monitor_with_finder_names() -> Monitor {
        let read = |bundle: &str| match bundle {
            "/System/Applications/FindMy.app" | "/System/Applications/Seek.app" => {
                "Buscar.app".to_owned()
            }
            other => panic!("asked for {other}"),
        };
        app_names::with(read, || {
            let mut monitor = Monitor::default();
            for (id, bundle) in [
                (1, "/System/Applications/FindMy.app"),
                (2, "/Applications/Calc.app"),
                (3, "/System/Applications/Seek.app"),
            ] {
                let pid = id as pid_t;
                add_group(&mut monitor, id, Key::App(bundle.to_owned()), &[pid]);
                let path = format!("{bundle}/Contents/MacOS/main");
                add_process(&mut monitor, pid, id, &path, Some(1.0), Some(100));
                let group = monitor.groups.get_mut(&id).unwrap();
                (group.memory, group.memory_readable) = (100, 1);
            }
            monitor
        })
    }

    #[test]
    fn groups_go_by_the_name_shown_and_are_found_by_either() {
        let monitor = monitor_with_finder_names();
        let names = |id| {
            let group = monitor.group(id).unwrap();
            (&*group.name, &*group.shown_name)
        };
        assert_eq!(names(1), ("FindMy", "Buscar"));
        assert_eq!(names(2), ("Calc", "Calc"));

        let by_name = Sort {
            column: Column::Name,
            ascending: true,
        };
        let shown = |text: &str| {
            let (mut groups, mut top) = (Vec::new(), Vec::new());
            let (filter, all) = (Filter::new(text), Hidden::default());
            monitor.visible_groups(by_name, &filter, all, &mut groups);
            monitor.visible_top(None, "Widgets", by_name, &filter, all, &mut top);
            let same: Vec<_> = groups.iter().map(|&id| TopRow::Group(id)).collect();
            assert_eq!(top, same);
            for &id in &groups {
                assert!(monitor.group_name_matches(id, &filter));
                let mut members = Vec::new();
                monitor.visible_members(id, by_name, &filter, &mut members);
                assert_eq!(members, [id as pid_t], "{text}");
            }
            groups
        };
        // By the file it would be Calc, FindMy, Seek. The two of one name stay
        // apart, by path, and in a fixed order.
        assert_eq!(shown(""), [1, 3, 2]);
        assert_eq!(shown("buscar"), [1, 3]);
        assert_eq!(shown("findmy"), [1]);
        assert_eq!(shown("seek"), [3]);

        let apps = monitor.visible_group_cpu(Hidden::default(), |process| process.cpu);
        let app = apps.iter().find(|app| app.id == 1).unwrap();
        assert_eq!(&*app.name, "Buscar");
    }

    #[test]
    fn a_refresh_asks_for_no_name_again() {
        use std::sync::{Arc, Mutex};
        let orphan = test_support::spawn_orphan(Some("com.apple.Chess"), Stdio::ClosedPipes);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let read = move |bundle: &str| {
            log.lock().unwrap().push(bundle.to_owned());
            "Ajedrez".to_owned()
        };
        app_names::with(read, || {
            let mut monitor = Monitor::new();
            for _ in 0..3 {
                monitor.refresh(ALL_NEEDS);
                let process = monitor.process(orphan.pid).expect("orphan tracked");
                let group = monitor.group(process.group).expect("its group exists");
                assert_eq!((&*group.name, &*group.shown_name), ("Chess", "Ajedrez"));
                let reason = process.abandoned_reason(sys::now_ns()).expect("abandoned");
                assert!(reason.starts_with("Started by Ajedrez, "), "{reason}");
            }
        });
        let asked = asked.lock().unwrap();
        let chess = asked.iter().filter(|path| path.ends_with("/Chess.app"));
        assert_eq!(chess.count(), 1);
    }

    #[test]
    fn disk_columns_sum_visible_members_and_sort() {
        let mut monitor = fake_monitor();
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        // Hidden Apple members of Terminal (4, 5) have huge disk figures;
        // visible members (6, 7) add up to 300 written, 100 read, 30.0 used
        // and 5.0 read per second. Brave Browser (9) has 500, 400, 25.0 and
        // 6.0. If sorting or sums saw the hidden members, Terminal would sort
        // above Brave on every column.
        for (pid, written, read, write_rate, read_rate) in [
            (4, 10_000, 10_000, 1_000.0, 1_000.0),
            (5, 10_000, 10_000, 1_000.0, 1_000.0),
            (6, 100, 40, 10.0, 2.0),
            (7, 200, 60, 20.0, 3.0),
            (9, 500, 400, 25.0, 6.0),
        ] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.bytes_written = Some(written);
            process.bytes_read = Some(read);
            process.write_rate = Some(write_rate);
            process.read_rate = Some(read_rate);
        }
        let terminal = monitor
            .visible_group_figures(2, &Filter::default(), apple)
            .expect("Terminal stays visible");
        assert_eq!(terminal.readable_bytes_written(), Some(300));
        assert_eq!(terminal.readable_bytes_read(), Some(100));
        assert_eq!(terminal.readable_write_rate(), Some(30.0));
        assert_eq!(terminal.readable_read_rate(), Some(5.0));
        let brave = monitor
            .visible_group_figures(4, &Filter::default(), apple)
            .expect("Brave Browser stays visible");
        assert_eq!(brave.readable_bytes_written(), Some(500));
        assert_eq!(brave.readable_bytes_read(), Some(400));
        assert_eq!(brave.readable_write_rate(), Some(25.0));
        assert_eq!(brave.readable_read_rate(), Some(6.0));

        for (column, expected) in [
            (Column::BytesWritten, ["Brave Browser", "Terminal"]),
            (Column::BytesRead, ["Brave Browser", "Terminal"]),
            (Column::WriteRate, ["Terminal", "Brave Browser"]),
            (Column::ReadRate, ["Brave Browser", "Terminal"]),
        ] {
            let mut groups = Vec::new();
            monitor.visible_groups(
                Sort {
                    column,
                    ascending: false,
                },
                &Filter::default(),
                apple,
                &mut groups,
            );
            let names: Vec<_> = groups
                .iter()
                .map(|&id| monitor.group(id).unwrap().name.as_ref())
                .collect();
            assert_eq!(&names[..2], expected, "{column:?}");
            let values: Vec<_> = groups
                .iter()
                .map(|&id| {
                    let figures = monitor
                        .visible_group_figures(id, &Filter::default(), apple)
                        .unwrap();
                    match column {
                        Column::BytesWritten => figures.readable_bytes_written().map(|v| v as f32),
                        Column::BytesRead => figures.readable_bytes_read().map(|v| v as f32),
                        Column::WriteRate => figures.readable_write_rate(),
                        Column::ReadRate => figures.readable_read_rate(),
                        _ => unreachable!(),
                    }
                    .unwrap_or(-1.0)
                })
                .collect();
            assert!(
                values.windows(2).all(|pair| pair[0] >= pair[1]),
                "{column:?}: {values:?}"
            );
        }

        let mut members = Vec::new();
        monitor.visible_members_with_hidden(
            2,
            Sort {
                column: Column::WriteRate,
                ascending: false,
            },
            &Filter::default(),
            apple,
            &mut members,
        );
        assert_eq!(members, [7, 6]);
    }

    #[test]
    fn search_sees_only_visible_members() {
        let monitor = fake_monitor();
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        assert_eq!(
            visible_names(&monitor, &Filter::new("node"), apple),
            ["node"]
        );
        assert!(
            visible_names(&monitor, &Filter::new("zsh"), apple).is_empty(),
            "a match among hidden members does not keep the group up"
        );
        assert_eq!(
            visible_names(&monitor, &Filter::new("tool"), apple),
            ["Terminal"]
        );
        let figures = monitor
            .visible_group_figures(2, &Filter::new("tool"), apple)
            .expect("partial groups show visible matches");
        let unfiltered = monitor
            .visible_group_figures(2, &Filter::default(), apple)
            .unwrap();
        assert!(
            unfiltered.members > 1,
            "the fixture needs a non-matching member"
        );
        assert_eq!(
            (figures.members, figures.cpu, figures.memory),
            (unfiltered.members, unfiltered.cpu, unfiltered.memory),
            "a search does not change a group's totals"
        );
    }

    #[test]
    fn a_running_name_is_searched_and_sorted_beside_the_executable() {
        let mut monitor = fake_monitor();
        monitor.processes.get_mut(&7).unwrap().running = Some("a-server.mjs".to_owned());
        let by_name = Sort {
            column: Column::Name,
            ascending: true,
        };
        for text in ["A-Server", "cargo"] {
            let mut members = Vec::new();
            monitor.visible_members(2, by_name, &Filter::new(text), &mut members);
            assert_eq!(members, [7], "{text}");
        }
        let mut members = Vec::new();
        monitor.visible_members(2, by_name, &Filter::default(), &mut members);
        assert_eq!(members[0], 7, "sorted by the name shown");
        // Commands that need the executable keep getting it.
        assert_eq!(monitor.process(7).unwrap().name, "cargo");
        assert_eq!(monitor.process(7).unwrap().display_name(), "a-server.mjs");
        assert_eq!(monitor.process(6).unwrap().display_name(), "tool");
    }

    #[test]
    fn a_web_search_never_sends_the_script() {
        let mut monitor = fake_monitor();
        let process = monitor.processes.get_mut(&7).unwrap();
        process.running = Some("hunter2.mjs".to_owned());
        assert_eq!(process.display_name(), "hunter2.mjs");
        assert_eq!(process.web_search_name(), "cargo");
    }

    #[test]
    fn arguments_are_read_for_interpreters_inside_bundles() {
        let python = "/opt/python/Resources/Python.app/Contents/MacOS/Python";
        assert!(needs_strings("Python", Some(python), 40));
        let app = "/Applications/Acme.app/Contents/MacOS/Acme";
        assert!(!needs_strings("Acme", Some(app), 40));
        assert!(needs_strings("Acme", Some(app), 1));
        assert!(needs_strings("tool", Some("/opt/bin/tool"), 40));
        assert!(needs_strings("tool", None, 40));
    }

    #[test]
    fn arguments_are_read_for_the_helpers_of_an_app() {
        for path in [
            "/Applications/Acme.app/Contents/MacOS/Acme Helper (Beta)",
            "/Applications/Acme.app/Contents/Frameworks/Engine.framework/Helpers/EngineProcess.app/Contents/MacOS/EngineProcess",
        ] {
            let name = path.rsplit('/').next().unwrap();
            assert!(needs_strings(name, Some(path), 40), "{path}");
        }
        for path in [
            "/Applications/Acme.app/Contents/MacOS/Acme",
            "/Applications/Acme.app/Contents/Resources/bin/tool",
            "/Applications/Acme.app/Contents/XPCServices/Sync.xpc/Contents/MacOS/Sync",
        ] {
            let name = path.rsplit('/').next().unwrap();
            assert!(!needs_strings(name, Some(path), 40), "{path}");
        }
    }

    /// A helper of an invented app that says in its environment that Finder
    /// started it, with nothing at the other end of its input and output.
    #[test]
    fn a_role_names_a_helper_without_moving_it_or_marking_it_abandoned() {
        let folder = crate::test_folder::TestFolder::new();
        let bundle = folder.join("Acme.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        let helper = bundle.join("Contents/MacOS/Acme Helper");
        std::fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
        let mut child = crate::test_support::spawn(
            std::process::Command::new(&helper)
                .args(["--exact", "test_support::sleeper", "--ignored"])
                .args(["--test-threads=1", "--"])
                .args(["--type=gpu-process", "--token=hunter2"])
                .env("__CFBundleIdentifier", "com.apple.finder")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped()),
        );
        let output = child.stdout.as_ref().unwrap().as_raw_fd();
        let started = test_support::wait_for_test_started(output, "test_support::sleeper");
        drop((child.stdin.take(), child.stdout.take(), child.stderr.take()));
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        monitor.refresh(Needs::NONE);
        let ended = child.try_wait();
        let _ = child.kill();
        let _ = child.wait();
        assert!(started, "the helper did not start");
        assert!(matches!(ended, Ok(None)), "the helper ended: {ended:?}");
        let process = monitor.process(pid).unwrap();
        assert_eq!(process.display_name(), "Acme Helper (GPU)");
        assert_eq!(process.web_search_name(), "Acme Helper");
        assert!(process.strings_read, "nothing reads them again");
        assert!(!process.abandoned);
        let group = monitor.group(process.group).unwrap();
        assert_eq!((group.kind(), &*group.name), (Kind::App, "Acme"));
    }

    #[test]
    fn only_the_same_file_started_inside_an_app_is_its_helper() {
        const ACME: &str = "/Applications/Acme.app/Contents/MacOS/Acme";
        let mut monitor = fake_monitor();
        let app = |bundle: &str| Key::App(bundle.to_owned());
        add_group(&mut monitor, 20, app("/Applications/Acme.app"), &[]);
        add_group(&mut monitor, 21, app("/Applications/Lamps.app"), &[]);
        for (pid, group, path) in [
            (30, 20, ACME),
            (31, 20, ACME),
            // Opened on its own.
            (32, 20, ACME),
            // Another file, and one of the app's group outside its bundle.
            (33, 20, "/Applications/Acme.app/Contents/MacOS/tool"),
            (34, 20, "/opt/bin/tool"),
            (35, 20, "/opt/bin/tool"),
            // In another group, or in no app.
            (36, 21, ACME),
            (37, 5, "/opt/bin/tool"),
            (38, 5, "/opt/bin/tool"),
            // Another process has had its parent's pid since.
            (39, 20, ACME),
        ] {
            add_process(&mut monitor, pid, group, path, None, None);
        }
        for (pid, parent) in [
            (31, 30),
            (33, 30),
            (34, 30),
            (35, 34),
            (36, 30),
            (38, 37),
            (39, 30),
        ] {
            start_from(&mut monitor, pid, parent);
        }
        let reused = Identity {
            unique_id: 3,
            version: 1,
        };
        monitor.processes.get_mut(&39).unwrap().parent_identity = Some(reused);
        // Again when a parent changes, which leaves the rest as they are.
        for pid in (30..40).chain(30..40) {
            monitor.name_helper(pid);
        }
        let shown = |pid| monitor.processes[&pid].display_name();
        assert_eq!(shown(31), "Acme (Helper)");
        for pid in [30, 32, 36, 39] {
            assert_eq!(shown(pid), "Acme", "{pid}");
        }
        for pid in [33, 34, 35, 37, 38] {
            assert_eq!(shown(pid), "tool", "{pid}");
        }
        // Both names find it, and the web only hears of the executable.
        let process = &monitor.processes[&31];
        assert!(Filter::new("(helper)").matches_process(process));
        assert!(Filter::new("acme").matches_process(process));
        assert_eq!(process.web_search_name(), "Acme");
        // One that says its role already keeps it.
        let process = monitor.processes.get_mut(&31).unwrap();
        process.helper = None;
        process.running = Some("Acme (GPU)".to_owned());
        monitor.name_helper(31);
        assert_eq!(monitor.processes[&31].display_name(), "Acme (GPU)");
    }

    /// An invented app whose executable is named after a channel and starts
    /// itself. The second one is a helper only while the first is there.
    #[test]
    fn a_helper_takes_the_name_of_its_app_when_its_parent_exits() {
        let folder = crate::test_folder::TestFolder::new();
        let programs = folder.join("Acme.app/Contents/MacOS");
        std::fs::create_dir_all(&programs).unwrap();
        let program = programs.join("stable");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut first = crate::test_support::spawn(
            std::process::Command::new(&program)
                .args(["--exact", "test_support::starts_itself", "--ignored"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
        // Closing it ends the second one, also when this test panics.
        let input = first.stdin.take();
        let first_pid = first.id() as pid_t;
        let mut monitor = Monitor::new();
        let mut names_when = |ready: &dyn Fn(&Monitor) -> Option<pid_t>| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                monitor.refresh(Needs::NONE);
                if let Some(second) = ready(&monitor) {
                    let name = |pid| Some(monitor.process(pid)?.display_name().to_owned());
                    return Some((second, name(first_pid), name(second)));
                }
                if std::time::Instant::now() > deadline {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let together = names_when(&|monitor| {
            let second = monitor.processes().find(|other| other.ppid == first_pid)?;
            Some(second.pid)
        });
        let _ = first.kill();
        let _ = first.wait();
        let alone = together.as_ref().and_then(|&(second, ..)| {
            names_when(&|monitor| (monitor.process(second)?.ppid != first_pid).then_some(second))
        });
        drop(input);
        let (_, app, helper) = together.expect("the app started itself");
        assert_eq!(app.as_deref(), Some("Acme"));
        assert_eq!(helper.as_deref(), Some("Acme (Helper)"));
        let (_, app, helper) = alone.expect("the second one outlived the first");
        assert_eq!(app, None);
        assert_eq!(helper.as_deref(), Some("Acme"));
    }

    /// A copy of this program at `path` of an invented app.
    fn copy_in_app(folder: &std::path::Path, path: &str) -> std::path::PathBuf {
        let program = folder.join("Acme.app/Contents").join(path);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        program
    }

    fn exit(monitor: &mut Monitor, pid: pid_t) {
        let another = Identity {
            unique_id: 0,
            version: 0,
        };
        monitor.forget(pid, another);
    }

    /// Makes `monitor` believe that it read `pid`, just started, in the middle
    /// of an `exec`: it has the identity that `exec` left and, as it is, what
    /// was read before. It is due for its check. No process can be stopped there.
    fn misread(monitor: &mut Monitor, pid: pid_t) {
        let process = monitor.processes.get_mut(&pid).unwrap();
        process.identity = sys::identity(pid).unwrap();
        process.check_at = Some(0);
    }

    #[test]
    fn a_process_seen_before_its_exec_gets_its_own_name_and_group() {
        let folder = crate::test_folder::TestFolder::new();
        let program = copy_in_app(&folder, "Frameworks/Acme Helper");
        let own_name = std::env::current_exe().unwrap();
        let own_name = own_name.file_name().unwrap().to_str().unwrap();
        // Whether its version is read before `exec` changes it, or after.
        let seen = [false, true].map(|late| {
            let mut command = std::process::Command::new(&program);
            command
                .args(["--exact", "test_support::waits_for_input_to_close"])
                .args(["--ignored", "--", "--type=gpu-process"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let held = crate::test_support::spawn_held(command);
            let pid = held.pid;
            let mut monitor = Monitor::new();
            monitor.refresh(Needs::NONE);
            let seen = |monitor: &Monitor| {
                let process = monitor.process(pid)?;
                let bundle = monitor.group(process.group)?.key.bundle();
                Some((
                    process.display_name().to_owned(),
                    process.path.clone(),
                    bundle.is_some_and(|bundle| bundle.ends_with("/Acme.app")),
                ))
            };
            let before = seen(&monitor);
            let due = monitor.processes[&pid].check_at;
            let read_at = monitor.sampled_at;
            let mut child = held.release();
            if late {
                misread(&mut monitor, pid);
            }
            monitor.refresh(Needs::NONE);
            let after = seen(&monitor);
            let path = sys::path(pid);
            let _ = child.kill();
            let _ = child.wait();
            (
                late,
                before,
                after,
                path,
                due.is_some_and(|due| due >= read_at + SETTLE_NS),
            )
        });
        for (late, before, after, path, due) in seen {
            assert!(due, "it has the path of its parent");
            let (name, _, in_app) = before.expect("it was listed before its exec");
            assert_eq!((&*name, in_app), (own_name, false), "late: {late}");
            let expected = ("Acme Helper (GPU)".to_owned(), path, true);
            assert_eq!(after, Some(expected), "late: {late}");
        }
    }

    #[test]
    fn arguments_of_the_parent_are_not_kept_but_rewritten_ones_change_nothing() {
        let folder = crate::test_folder::TestFolder::new();
        let script = folder.join("night.sh");
        std::fs::write(&script, "read -r _\n").unwrap();
        let mut child = crate::test_support::spawn(
            std::process::Command::new("/bin/bash")
                .arg(&script)
                .stdin(std::process::Stdio::piped()),
        );
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        let mut shown_after = |args: Option<Vec<String>>| {
            monitor.refresh(Needs::NONE);
            misread(&mut monitor, pid);
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.running = Some("day.sh".to_owned());
            process.args = args;
            monitor.refresh(Needs::NONE);
            monitor.processes[&pid].display_name().to_owned()
        };
        let parents = sys::process_strings(std::process::id() as pid_t).unwrap();
        let from_parent = shown_after(Some(parents.args));
        let unread = shown_after(None);
        let rewritten = shown_after(Some(vec!["day.sh".to_owned()]));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(from_parent, "night.sh");
        assert_eq!(unread, "night.sh");
        assert_eq!(rewritten, "day.sh");
    }

    #[test]
    fn correcting_a_process_corrects_the_ones_it_started() {
        let folder = crate::test_folder::TestFolder::new();
        let program = copy_in_app(&folder, "MacOS/Acme");
        let mut first = crate::test_support::spawn(
            std::process::Command::new(&program)
                .args(["--exact", "test_support::starts_itself", "--ignored"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
        let pid = first.id() as pid_t;
        let mut monitor = Monitor::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let second = loop {
            monitor.refresh(Needs::NONE);
            let second = monitor
                .processes()
                .find(|other| other.ppid == pid && other.display_name() == "Acme (Helper)");
            if second.is_some() || std::time::Instant::now() > deadline {
                break second.map(|second| second.pid);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let names = second.map(|second| {
            misread(&mut monitor, pid);
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.path = Some("/opt/bin/tool".to_owned());
            process.name = "tool".to_owned();
            monitor.name_helper(second);
            let name = |monitor: &Monitor, pid| monitor.processes[&pid].display_name().to_owned();
            let before = name(&monitor, second);
            monitor.refresh(Needs::NONE);
            (before, name(&monitor, pid), name(&monitor, second))
        });
        // Closing its input ends the second one, which ends the first.
        drop(first.stdin.take());
        let _ = first.wait();
        let (before, first, second) = names.expect("the app started itself");
        assert_eq!(before, "Acme");
        assert_eq!((&*first, &*second), ("Acme", "Acme (Helper)"));
    }

    #[test]
    fn only_a_process_that_looks_like_the_one_before_it_is_checked() {
        const ACME: &str = "/opt/bin/acme";
        let mut monitor = fake_monitor();
        for (pid, path) in [(30, ACME), (31, ACME), (32, "/opt/bin/tool"), (33, ACME)] {
            add_process(&mut monitor, pid, 5, path, None, None);
        }
        for (pid, parent) in [(31, 30), (32, 30), (33, 99)] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.ppid = parent;
            process.args = Some(Vec::new());
        }
        assert!(monitor.may_be_misread(31), "the path of its parent");
        assert!(!monitor.may_be_misread(32));
        assert!(monitor.may_be_misread(33), "its parent is unknown");
        monitor.processes.get_mut(&32).unwrap().args = None;
        assert!(monitor.may_be_misread(32), "its arguments were not read");
        monitor.processes.get_mut(&32).unwrap().path = None;
        monitor.processes.get_mut(&32).unwrap().args = Some(Vec::new());
        assert!(monitor.may_be_misread(32), "its path was not read");
        add_process(&mut monitor, 1, 5, "/sbin/launchd", None, None);
        add_process(&mut monitor, 40, 5, "/usr/libexec/xpcproxy", None, None);
        monitor.processes.get_mut(&40).unwrap().ppid = 1;
        monitor.uid = 777;
        assert!(
            monitor.may_be_misread(40),
            "of another user, started by launchd"
        );
    }

    /// Its own path, not its parent's, is the one it could have been read with.
    #[test]
    fn a_process_that_runs_another_program_is_checked() {
        let mut child = crate::test_support::spawn(
            std::process::Command::new("/bin/cat").stdin(std::process::Stdio::piped()),
        );
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        let before = monitor.processes[&pid].check_at;
        // As it was before an `exec`.
        monitor.processes.get_mut(&pid).unwrap().identity.version -= 1;
        monitor.refresh(Needs::NONE);
        let after = monitor.processes[&pid].check_at;
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(before, None);
        assert!(after.is_some());
    }

    #[test]
    fn a_new_process_is_read_again_only_once_and_not_too_soon() {
        let mut child = crate::test_support::spawn(
            std::process::Command::new("/bin/cat").stdin(std::process::Stdio::piped()),
        );
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        let settled = monitor.processes[&pid].check_at;
        // From here on it does, so that only having been corrected spares it
        // another check.
        let own = std::process::id() as pid_t;
        let parent = monitor.processes.get_mut(&own).unwrap();
        parent.path = Some("/bin/cat".to_owned());
        parent.check_at = None;
        // Whether a refresh notices that the path is wrong.
        let mut corrects = |check_at: Option<u64>| {
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.path = Some("/opt/bin/tool".to_owned());
            if check_at.is_some() {
                process.check_at = check_at;
            }
            monitor.refresh(Needs::NONE);
            monitor.processes[&pid].path.as_deref() == Some("/bin/cat")
        };
        let early = corrects(Some(u64::MAX));
        let on_time = corrects(Some(0));
        // A misreading that was corrected is not checked again.
        let again = corrects(None);
        let after_wrong = monitor.processes[&pid].check_at;
        // Nor is one that was right.
        monitor.processes.get_mut(&pid).unwrap().path = Some("/bin/cat".to_owned());
        misread(&mut monitor, pid);
        monitor.refresh(Needs::NONE);
        let after_right = monitor.processes[&pid].check_at;
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(settled, None, "it does not have the path of its parent");
        assert_eq!((early, on_time, again), (false, true, false));
        assert_eq!((after_wrong, after_right), (None, None));
    }

    #[test]
    fn a_script_names_its_shell_without_moving_its_group() {
        let folder = crate::test_folder::TestFolder::new();
        let script = folder.join("nightly-report.sh");
        std::fs::write(&script, "read -r _\n").unwrap();
        let mut child = crate::test_support::spawn(
            std::process::Command::new("/bin/sh")
                .args([script.as_os_str(), "--password=hunter2".as_ref()])
                .stdin(std::process::Stdio::piped()),
        );
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        // `/bin/sh` hands over to another shell with `exec`: wait for it.
        let mut shown = String::new();
        for _ in 0..50 {
            monitor.refresh(Needs::NONE);
            shown = monitor.process(pid).unwrap().display_name().to_owned();
            if shown == "nightly-report.sh" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let executable = monitor.process(pid).unwrap().name.clone();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(shown, "nightly-report.sh");
        assert!(naming::is_interpreter(&executable), "{executable}");
    }

    fn work_in(monitor: &mut Monitor, pid: pid_t, folder: &str) {
        let repository = Repository {
            key: format!("{folder}/.git"),
            folder: folder.to_owned(),
            name: folder.rsplit('/').next().unwrap().to_owned(),
        };
        let worktree = Worktree::new(folder, Some(repository.key.clone()));
        let work = (Rc::new(repository), Rc::new(worktree));
        monitor.processes.get_mut(&pid).unwrap().repository = Some(work);
    }

    fn project_of(monitor: &Monitor, pid: pid_t) -> Option<&str> {
        let id = monitor.process(pid)?.project?;
        Some(&monitor.project(id)?.name)
    }

    /// Terminal (4) started zsh (5), which started tool (6) in a project and
    /// cargo (7) from it.
    fn project_monitor() -> Monitor {
        let mut monitor = fake_monitor();
        for (pid, ppid) in [(4, 1), (5, 4), (6, 5), (7, 6)] {
            monitor.processes.get_mut(&pid).unwrap().ppid = ppid;
        }
        work_in(&mut monitor, 6, "/w/shop");
        monitor.assign_projects();
        monitor
    }

    const HIGHEST_CPU: Sort = Sort {
        column: Column::Cpu,
        ascending: false,
    };

    fn children(monitor: &Monitor, sort: Sort, filter: &str, hidden: Hidden) -> Vec<Member> {
        let mut out = Vec::new();
        monitor.visible_children(2, sort, &Filter::new(filter), hidden, &mut out);
        out
    }

    #[test]
    fn a_process_without_a_project_takes_its_nearest_ancestors() {
        let mut monitor = project_monitor();
        assert_eq!(project_of(&monitor, 5), None, "a parent does not inherit");
        assert_eq!(project_of(&monitor, 7), Some("shop"));
        work_in(&mut monitor, 5, "/w/blog");
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 5), Some("blog"));
        assert_eq!(project_of(&monitor, 7), Some("shop"), "the nearest");
        // Its own folder wins.
        work_in(&mut monitor, 7, "/w/blog");
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 7), Some("blog"));
        // Rows that stay keep their id; empty ones go.
        let blog = monitor.process(7).unwrap().project.unwrap();
        work_in(&mut monitor, 6, "/w/blog");
        monitor.assign_projects();
        assert_eq!(monitor.process(6).unwrap().project, Some(blog));
        let repositories = monitor.projects.values();
        assert_eq!(repositories.filter_map(|row| row.repository()).count(), 1);
    }

    #[test]
    fn the_app_itself_is_never_in_a_project() {
        let mut monitor = fake_monitor();
        for (pid, ppid) in [(4, 5000), (5, 4), (6, 5), (7, 6)] {
            monitor.processes.get_mut(&pid).unwrap().ppid = ppid;
        }
        // Started from a project's folder, it does not pass it on either.
        work_in(&mut monitor, 4, "/w/shop");
        monitor.assign_projects();
        for pid in 4..=7 {
            assert_eq!(project_of(&monitor, pid), None, "{pid}");
        }
    }

    #[test]
    fn only_apps_have_projects_and_none_spans_two() {
        let mut monitor = project_monitor();
        for pid in [2, 9, 10] {
            work_in(&mut monitor, pid, "/w/shop");
        }
        // Not the browser itself, but a tool it started.
        monitor.processes.get_mut(&9).unwrap().path = Some("/opt/tool".to_owned());
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 2), Some("Other"), "an area of macOS");
        assert_eq!(project_of(&monitor, 10), None, "a program outside apps");
        assert_eq!(project_of(&monitor, 9), Some("shop"));
        assert_ne!(
            monitor.process(9).unwrap().project,
            monitor.process(6).unwrap().project
        );
    }

    /// The macOS group of `fake_monitor` with processes of three areas: two
    /// unknown, one of them unreadable, and one that started another.
    fn macos_monitor() -> Monitor {
        let mut monitor = fake_monitor();
        let more = [
            (20, "/usr/sbin/mDNSResponder", Some(100)),
            (21, "/usr/sbin/mDNSResponderHelper", None),
            (22, "/usr/libexec/nobody-knows-this", None),
        ];
        for (pid, path, memory) in more {
            add_process(&mut monitor, pid, 1, path, memory.map(|_| 2.0), memory);
            monitor.groups.get_mut(&1).unwrap().members.push(pid);
        }
        monitor.processes.get_mut(&21).unwrap().ppid = 20;
        let parent = monitor.process(20).unwrap().identity;
        monitor.processes.get_mut(&21).unwrap().parent_identity = Some(parent);
        monitor.assign_projects();
        monitor.add_up();
        monitor
    }

    fn areas(monitor: &Monitor, sort: Sort, filter: &str) -> Vec<(Area, GroupFigures)> {
        let filter = Filter::new(filter);
        let mut rows = Vec::new();
        monitor.visible_children(1, sort, &filter, Hidden::default(), &mut rows);
        rows.iter()
            .map(|&row| {
                let Member::Project(id) = row else {
                    panic!("a macOS process outside its area: {row:?}");
                };
                let area = monitor.project(id).unwrap().area().unwrap();
                let figures = monitor
                    .visible_project_figures(id, &filter, Hidden::default())
                    .unwrap();
                (area, figures)
            })
            .collect()
    }

    #[test]
    fn areas_add_up_to_the_macos_group() {
        let monitor = macos_monitor();
        let rows = areas(&monitor, HIGHEST_CPU, "");
        let group = monitor
            .visible_group_figures(1, &Filter::default(), Hidden::default())
            .unwrap();
        assert_eq!(group.members, 6);
        let total = |figure: fn(&GroupFigures) -> f64| -> f64 {
            rows.iter().map(|(_, figures)| figure(figures)).sum()
        };
        assert_eq!(total(|area| area.members as f64), group.members as f64);
        assert_eq!(
            total(|area| area.unreadable as f64),
            group.unreadable as f64
        );
        assert_eq!(
            total(|area| area.readable_memory().unwrap_or(0) as f64),
            group.readable_memory().unwrap() as f64
        );
        assert_eq!(
            total(|area| f64::from(area.readable_cpu().unwrap_or(0.0))),
            f64::from(group.readable_cpu().unwrap())
        );
        // An area with nothing readable shows no figure, not zero.
        let monitor = {
            let mut monitor = monitor;
            monitor.processes.get_mut(&20).unwrap().memory = None;
            monitor
        };
        let rows = areas(&monitor, HIGHEST_CPU, "");
        let network = rows.iter().find(|(area, _)| *area == Area::Network);
        assert_eq!(network.unwrap().1.readable_memory(), None);
    }

    #[test]
    fn areas_sort_and_are_found_by_their_name_in_the_windows_language() {
        let monitor = macos_monitor();
        let order = |sort| -> Vec<Area> {
            let rows = areas(&monitor, sort, "");
            rows.into_iter().map(|(area, _)| area).collect()
        };
        assert_eq!(order(HIGHEST_CPU)[0], Area::Network);
        let by_name = Sort {
            column: Column::Name,
            ascending: true,
        };
        assert_eq!(
            order(by_name),
            [Area::Diagnostics, Area::Network, Area::Other]
        );
        let found = areas(&monitor, HIGHEST_CPU, "network");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.members, 2, "every process of the area");
        assert!(areas(&monitor, HIGHEST_CPU, "diagnóstico").is_empty());

        let spanish = lang::with(Lang::Es, macos_monitor);
        let found = areas(&spanish, HIGHEST_CPU, "diagnóstico");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Area::Diagnostics);
        assert!(areas(&spanish, HIGHEST_CPU, "network").is_empty());
    }

    #[test]
    fn other_comes_last_in_every_order() {
        let mut monitor = macos_monitor();
        for (cpu, memory) in [(90.0, 1 << 40), (0.0, 0)] {
            let other = monitor.processes.get_mut(&22).unwrap();
            (other.cpu, other.memory) = (Some(cpu), Some(memory));
            for column in [
                Column::Name,
                Column::Cpu,
                Column::CpuTime,
                Column::Threads,
                Column::Memory,
                Column::CompressedMemory,
                Column::BytesWritten,
                Column::BytesRead,
                Column::WriteRate,
                Column::ReadRate,
                Column::SentBytes,
                Column::ReceivedBytes,
                Column::SentRate,
                Column::ReceivedRate,
                Column::Power,
                Column::PreventingSleep,
                Column::Gpu,
                Column::GpuTime,
                Column::Processes,
                Column::Pid,
            ] {
                for ascending in [true, false] {
                    let rows = areas(&monitor, Sort { column, ascending }, "");
                    let last = rows.last().unwrap().0;
                    assert_eq!(last, Area::Other, "{column:?} {ascending}");
                }
            }
        }
    }

    #[test]
    fn areas_keep_their_rows_and_do_not_fold_processes() {
        let mut monitor = macos_monitor();
        let network = monitor.process(20).unwrap().project;
        assert_eq!(monitor.process(21).unwrap().project, network);
        assert_eq!(monitor.process(21).unwrap().holder, None);
        assert!(monitor.process(20).unwrap().held.is_empty());
        monitor.assign_projects();
        assert_eq!(monitor.process(20).unwrap().project, network);
    }

    #[test]
    fn another_program_with_a_system_name_has_no_explanation() {
        let mut monitor = macos_monitor();
        add_process(&mut monitor, 30, 5, "/opt/tools/mDNSResponder", None, None);
        // Even counted with macOS, only the file says whose it is.
        add_process(&mut monitor, 31, 1, "/opt/tools/mDNSResponder", None, None);
        monitor.assign_projects();
        assert!(monitor.process(20).unwrap().known.is_some());
        assert!(monitor.process(30).unwrap().known.is_none());
        assert_eq!(monitor.process(30).unwrap().project, None);
        assert!(monitor.process(31).unwrap().known.is_none());
        let other = monitor.process(31).unwrap().project.unwrap();
        assert_eq!(monitor.project(other).unwrap().area(), Some(Area::Other));
    }

    /// A monitor that has just found processes that run the files at `paths`,
    /// the first of them responsible for all, with pids from 50.
    fn just_found(paths: &[&str]) -> Monitor {
        let mut monitor = Monitor::default();
        for (pid, &path) in (50..).zip(paths) {
            monitor.fresh.push(Process {
                pid,
                ppid: 1,
                uid: 501,
                name: path.rsplit('/').next().unwrap().to_owned(),
                path: Some(path.to_owned()),
                responsible: Some(50),
                bundle_id: None,
                memory: None,
                cpu: None,
            });
            monitor.fresh_state.push(Fresh {
                running: None,
                identity: Identity {
                    unique_id: pid as u64,
                    version: 1,
                },
                check_at: None,
                ran_exec: false,
                cpu_ns: 0,
                cpu_time: None,
                threads: None,
                compressed: None,
                bytes_read: None,
                bytes_written: None,
                read_rate: None,
                write_rate: None,
                disk_bytes_read: 0,
                disk_bytes_written: 0,
                energy_nj: None,
                readable: true,
                ppid: 1,
                started_ns: 0,
                args: None,
                bundle_id: None,
                starter_app: None,
                strings_read: true,
            });
        }
        monitor.adopt_fresh();
        monitor.assign_projects();
        monitor
    }

    /// What `pid` does, checking that it is in the app and has no area.
    fn explained_in(monitor: &Monitor, app: &str, pid: pid_t) -> Option<&'static str> {
        let process = monitor.process(pid).unwrap();
        assert_eq!(monitor.groups[&process.group].key.bundle(), Some(app));
        assert_eq!(process.project, None, "{pid} has an area");
        process.known.map(|known| known.name)
    }

    #[test]
    fn apples_services_are_explained_inside_an_app_without_an_area() {
        const APP: &str = "/Applications/Lamps.app";
        let monitor = just_found(&[
            "/Applications/Lamps.app/Contents/MacOS/Lamps",
            "/System/Library/Frameworks/VideoToolbox.framework/Versions/A/XPCServices/VTDecoderXPCService.xpc/Contents/MacOS/VTDecoderXPCService",
            // The app's own copy of the name, and a service without a sentence.
            "/Applications/Lamps.app/Contents/MacOS/VTDecoderXPCService",
            "/usr/libexec/nobody-knows-this",
        ]);
        let explained = |pid| explained_in(&monitor, APP, pid);
        assert_eq!(explained(50), None);
        assert_eq!(explained(51), Some("VTDecoderXPCService"));
        assert_eq!(explained(52), None);
        assert_eq!(explained(53), None);
    }

    #[test]
    fn a_widget_of_an_apple_app_is_explained_by_its_kind_without_an_area() {
        const WIDGET: &str = "com.apple.widgetkit-extension";
        let inside = |folder: &std::path::Path| {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect::<Vec<_>>()
        };
        // Any widget will do: which apps have one changes with macOS.
        let (app, widget) = inside("/System/Applications".as_ref())
            .into_iter()
            .flat_map(|app| {
                let extensions = inside(&app.join("Contents/PlugIns"));
                extensions
                    .into_iter()
                    .map(move |found| (app.clone(), found))
            })
            .find(|(_, extension)| {
                known::declared_point(&extension.join("Contents")).as_deref() == Some(WIDGET)
            })
            .expect("an Apple app with a widget");
        let app = app.to_str().unwrap();
        let program = inside(&widget.join("Contents/MacOS")).remove(0);
        let monitor = just_found(&[
            &format!("{app}/Contents/MacOS/Lamps"),
            program.to_str().unwrap(),
        ]);
        assert_eq!(explained_in(&monitor, app, 50), None);
        assert_eq!(explained_in(&monitor, app, 51), Some(WIDGET));
    }

    #[test]
    fn project_rows_add_up_and_come_first() {
        let mut monitor = project_monitor();
        let shop = monitor.process(6).unwrap().project.unwrap();
        let none = Hidden::default();
        let rows = children(&monitor, HIGHEST_CPU, "", none);
        assert_eq!(
            rows,
            [
                Member::Project(shop),
                Member::Process(5),
                Member::Process(4)
            ]
        );
        let everything = Filter::default();
        let project = monitor
            .visible_project_figures(shop, &everything, none)
            .unwrap();
        assert_eq!((project.members, project.cpu), (2, 12.0));
        let group = monitor.visible_group_figures(2, &everything, none).unwrap();
        assert_eq!((group.members, group.cpu), (4, 15.0));
        assert_eq!(group.memory, project.memory + 100 + 200);

        // Undisclosed figures show nothing, as for a group.
        for pid in [6, 7] {
            monitor.processes.get_mut(&pid).unwrap().cpu = None;
        }
        let project = monitor
            .visible_project_figures(shop, &everything, none)
            .unwrap();
        assert_eq!(project.readable_cpu(), None);
    }

    const EVERY_COLUMN: [Column; 20] = [
        Column::Name,
        Column::Cpu,
        Column::CpuTime,
        Column::Threads,
        Column::Memory,
        Column::CompressedMemory,
        Column::BytesWritten,
        Column::BytesRead,
        Column::WriteRate,
        Column::ReadRate,
        Column::SentBytes,
        Column::ReceivedBytes,
        Column::SentRate,
        Column::ReceivedRate,
        Column::Power,
        Column::PreventingSleep,
        Column::Gpu,
        Column::GpuTime,
        Column::Processes,
        Column::Pid,
    ];

    #[test]
    fn projects_come_first_in_every_order() {
        // `shop` holds cargo (8 % CPU) and `blog` tool (4 %).
        let mut monitor = project_monitor();
        work_in(&mut monitor, 6, "/w/blog");
        work_in(&mut monitor, 7, "/w/shop");
        monitor.assign_projects();
        let shop = Member::Project(monitor.process(7).unwrap().project.unwrap());
        let blog = Member::Project(monitor.process(6).unwrap().project.unwrap());
        for column in EVERY_COLUMN {
            for ascending in [true, false] {
                let sort = Sort { column, ascending };
                let rows = children(&monitor, sort, "", Hidden::default());
                assert_eq!(rows.len(), 4, "{sort:?}");
                let projects = rows
                    .iter()
                    .take_while(|row| matches!(row, Member::Project(_)))
                    .count();
                assert_eq!(projects, 2, "{sort:?}");
            }
        }
        // Reversing the sort reverses each block.
        let (terminal, zsh) = (Member::Process(4), Member::Process(5));
        for (column, highest, lowest) in [
            (
                Column::Cpu,
                [shop, blog, zsh, terminal],
                [blog, shop, terminal, zsh],
            ),
            (
                Column::Name,
                [shop, blog, zsh, terminal],
                [blog, shop, terminal, zsh],
            ),
            (
                Column::Pid,
                [shop, blog, zsh, terminal],
                [blog, shop, terminal, zsh],
            ),
        ] {
            for (ascending, wanted) in [(false, highest), (true, lowest)] {
                let sort = Sort { column, ascending };
                assert_eq!(
                    children(&monitor, sort, "", Hidden::default()),
                    wanted,
                    "{sort:?}"
                );
            }
        }
    }

    #[test]
    fn search_and_hiding_reach_into_projects() {
        let mut monitor = project_monitor();
        work_in(&mut monitor, 5, "/w/blog");
        monitor.assign_projects();
        let shop = monitor.process(6).unwrap().project.unwrap();
        let members = |filter: &str, hidden| {
            let mut out = Vec::new();
            let filter = Filter::new(filter);
            monitor.visible_project_members(shop, HIGHEST_CPU, &filter, hidden, &mut out);
            out
        };
        let none = Hidden::default();
        // By the project's name, all of it; by a process's, only that one.
        for (text, shown) in [("shop", vec![7, 6]), ("cargo", vec![7])] {
            assert_eq!(members(text, none), shown, "{text}");
            let rows = children(&monitor, HIGHEST_CPU, text, none);
            assert_eq!(rows, [Member::Project(shop)], "{text}");
        }
        assert!(monitor.project_name_matches(shop, &Filter::new("SHOP")));
        assert!(!monitor.project_name_matches(shop, &Filter::new("cargo")));
        assert!(monitor.project_name_matches(shop, &Filter::new("terminal")));
        // `blog` holds only Apple's shell.
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        let rows = children(&monitor, HIGHEST_CPU, "", apple);
        assert_eq!(rows, [Member::Project(shop)]);
    }

    #[test]
    fn an_ancestor_in_another_app_passes_no_project_on() {
        let mut monitor = fake_monitor();
        // A tool of the browser started a shell of the terminal.
        for (pid, ppid) in [(9, 8), (4, 1), (5, 9), (6, 5)] {
            monitor.processes.get_mut(&pid).unwrap().ppid = ppid;
        }
        monitor.processes.get_mut(&9).unwrap().path = Some("/opt/tool".to_owned());
        work_in(&mut monitor, 9, "/w/shop");
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 9), Some("shop"));
        assert_eq!(project_of(&monitor, 5), None);
        assert_eq!(project_of(&monitor, 6), None);
    }

    #[test]
    fn a_project_goes_with_its_last_process() {
        let mut monitor = project_monitor();
        monitor.projects_stale = false;
        let shop = monitor.process(6).unwrap().project.unwrap();
        work_in(&mut monitor, 7, "/w/shop");
        for (gone, left) in [(6, true), (7, false)] {
            monitor.processes.get_mut(&gone).unwrap().seen = u64::MAX;
            monitor.drop_exited();
            monitor.update_projects();
            assert_eq!(monitor.project(shop).is_some(), left, "{gone}");
        }
    }

    #[test]
    fn a_process_can_be_found_where_the_table_shows_it() {
        let mut monitor = folding_monitor();
        let shop = monitor.process(6).unwrap().project.unwrap();
        let none = Hidden::default();
        let place = |monitor: &Monitor, pid, text| monitor.place(pid, &Filter::new(text), none);
        assert_eq!(place(&monitor, 6, ""), Some((shop, None)));
        assert_eq!(place(&monitor, 12, ""), Some((shop, Some(6))));
        assert_eq!(place(&monitor, 4, ""), None, "outside projects");
        // Hidden by a search, or shown for what it holds.
        assert_eq!(place(&monitor, 13, "cargo"), None);
        assert_eq!(place(&monitor, 6, "cargo"), Some((shop, None)));
        monitor.processes.get_mut(&7).unwrap().parent_identity = None;
        monitor.assign_projects();
        assert_eq!(place(&monitor, 7, ""), Some((shop, None)));
    }

    /// Makes `parent` the verified parent of `pid`.
    fn start_from(monitor: &mut Monitor, pid: pid_t, parent: pid_t) {
        let identity = monitor.processes[&parent].identity;
        let process = monitor.processes.get_mut(&pid).unwrap();
        process.ppid = parent;
        process.parent_identity = Some(identity);
    }

    /// Terminal (4) started zsh (5), which started tool (6), all but the first
    /// in `shop`. The tool started cargo (7) and a shell (12), and that one git
    /// (13).
    fn folding_monitor() -> Monitor {
        let mut monitor = fake_monitor();
        for (pid, path, cpu) in [
            (12, "/bin/bash", Some(0.5)),
            (13, "/opt/homebrew/bin/git", None),
        ] {
            add_process(&mut monitor, pid, 2, path, cpu, cpu.map(|_| 10));
            monitor.groups.get_mut(&2).unwrap().members.push(pid);
        }
        for (pid, parent) in [(5, 4), (6, 5), (7, 6), (12, 6), (13, 12)] {
            start_from(&mut monitor, pid, parent);
        }
        for pid in [5, 6, 7, 12, 13] {
            work_in(&mut monitor, pid, "/w/shop");
        }
        monitor.assign_projects();
        monitor
    }

    /// The rows of the project of process 6, each with those folded in it,
    /// the busiest first.
    fn rows_of(monitor: &Monitor, filter: &str, hidden: Hidden) -> Vec<(pid_t, Vec<pid_t>)> {
        let filter = Filter::new(filter);
        let shop = monitor.process(6).unwrap().project.unwrap();
        let mut rows = Vec::new();
        monitor.visible_project_members(shop, HIGHEST_CPU, &filter, hidden, &mut rows);
        rows.into_iter()
            .map(|pid| {
                let mut held = Vec::new();
                monitor.visible_held(pid, HIGHEST_CPU, &filter, hidden, &mut held);
                (pid, held)
            })
            .collect()
    }

    #[test]
    fn a_tool_holds_all_it_started_and_a_shell_nothing() {
        let mut monitor = folding_monitor();
        let none = Hidden::default();
        // The shell above the tool stands beside it; the one below is held,
        // with what it started.
        let folded = vec![(6, vec![7, 12, 13]), (5, vec![])];
        assert_eq!(rows_of(&monitor, "", none), folded);
        assert!(monitor.holds_others(6, none) && !monitor.holds_others(5, none));
        // So does any other shell, also one that is itself a script.
        for (name, running) in [("nu", None), ("python3.12", Some("xonsh"))] {
            let shell = monitor.processes.get_mut(&5).unwrap();
            (shell.name, shell.running) = (name.to_owned(), running.map(str::to_owned));
            monitor.assign_projects();
            assert_eq!(rows_of(&monitor, "", none), folded, "{name}");
        }
        // A shell that runs a script is a tool like any other.
        monitor.processes.get_mut(&5).unwrap().running = Some("dev.sh".to_owned());
        monitor.assign_projects();
        assert_eq!(rows_of(&monitor, "", none), [(5, vec![7, 6, 12, 13])]);
    }

    #[test]
    fn a_row_adds_up_what_it_holds() {
        let mut monitor = folding_monitor();
        let none = Hidden::default();
        let everything = Filter::default();
        let shop = monitor.process(6).unwrap().project.unwrap();
        let row = monitor.visible_held_figures(6, none).unwrap();
        // git's figures are not disclosed.
        assert_eq!((row.members, row.unreadable), (4, 1));
        assert_eq!((row.cpu, row.memory), (12.5, 1210));
        let project = monitor.visible_project_figures(shop, &everything, none);
        let project = project.unwrap();
        assert_eq!((project.members, project.cpu), (5, 14.5));
        for pid in [6, 7, 12] {
            monitor.processes.get_mut(&pid).unwrap().cpu = None;
        }
        let row = monitor.visible_held_figures(6, none).unwrap();
        assert_eq!(row.readable_cpu(), None);
        assert_eq!(row.readable_memory(), Some(1210));
    }

    #[test]
    fn rows_that_hold_others_sort_by_their_total() {
        let mut monitor = folding_monitor();
        // Alone the shell is busier than the tool, but not than its total.
        monitor.processes.get_mut(&5).unwrap().cpu = Some(5.0);
        let shop = monitor.process(6).unwrap().project.unwrap();
        for (column, wanted) in [
            (Column::Cpu, [6, 5]),
            (Column::Processes, [6, 5]),
            (Column::Pid, [6, 5]),
            (Column::Name, [5, 6]),
        ] {
            for ascending in [false, true] {
                let mut rows = Vec::new();
                let sort = Sort { column, ascending };
                let everything = Filter::default();
                let none = Hidden::default();
                monitor.visible_project_members(shop, sort, &everything, none, &mut rows);
                if ascending {
                    rows.reverse();
                }
                assert_eq!(rows, wanted, "{sort:?}");
            }
        }
    }

    #[test]
    fn what_an_exited_parent_held_gets_its_own_rows() {
        let mut monitor = folding_monitor();
        for process in monitor.processes.values_mut() {
            process.seen = u64::from(process.pid != 6);
        }
        monitor.generation = 1;
        monitor.drop_exited();
        // As the kernel reports it, launchd takes them.
        for pid in [7, 12] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            (process.ppid, process.parent_identity) = (1, None);
        }
        monitor.assign_projects();
        assert!(
            [7, 12, 13]
                .iter()
                .all(|pid| monitor.processes[pid].holder.is_none())
        );
        assert_eq!(monitor.process(7).unwrap().held, []);
    }

    #[test]
    fn a_reused_pid_holds_nothing_of_the_process_before() {
        let none = Hidden::default();
        let mut monitor = folding_monitor();
        // Another program under the pid of the tool.
        monitor.processes.get_mut(&6).unwrap().identity.unique_id = 99;
        monitor.assign_projects();
        assert_eq!(
            rows_of(&monitor, "", none),
            [
                (7, vec![]),
                (6, vec![]),
                (5, vec![]),
                (12, vec![]),
                (13, vec![])
            ]
        );
        // Read too late, the newcomer passes for the parent; but it is younger.
        let identity = monitor.processes[&6].identity;
        monitor.processes.get_mut(&7).unwrap().parent_identity = Some(identity);
        monitor.assign_projects();
        assert_eq!(monitor.process(7).unwrap().holder, None);
    }

    #[test]
    fn a_parent_in_another_project_holds_nothing_here() {
        let mut monitor = folding_monitor();
        work_in(&mut monitor, 12, "/w/blog");
        monitor.assign_projects();
        // git is in `shop`, but reached only through `blog`.
        assert_eq!(monitor.process(12).unwrap().holder, None);
        assert_eq!(monitor.process(13).unwrap().holder, None);
        assert_eq!(
            rows_of(&monitor, "", Hidden::default()),
            [(6, vec![7]), (5, vec![]), (13, vec![])]
        );
    }

    #[test]
    fn processes_outside_projects_are_never_folded() {
        let mut monitor = folding_monitor();
        for process in monitor.processes.values_mut() {
            process.repository = None;
        }
        monitor.assign_projects();
        let folded =
            |process: &TrackedProcess| process.holder.is_some() || !process.held.is_empty();
        assert!(!monitor.processes().any(folded));
        assert_eq!(
            children(&monitor, HIGHEST_CPU, "", Hidden::default()).len(),
            6
        );
    }

    #[test]
    fn a_cycle_of_parents_loses_no_process() {
        let mut monitor = folding_monitor();
        for (pid, parent) in [(6, 13), (13, 12), (12, 6)] {
            start_from(&mut monitor, pid, parent);
        }
        monitor.assign_projects();
        let rows = rows_of(&monitor, "", Hidden::default());
        let mut shown: Vec<pid_t> = rows
            .into_iter()
            .flat_map(|(pid, held)| [vec![pid], held].concat())
            .collect();
        shown.sort_unstable();
        assert_eq!(shown, [5, 6, 7, 12, 13]);
    }

    #[test]
    fn a_search_reaches_folded_processes() {
        let monitor = folding_monitor();
        let none = Hidden::default();
        // The tool is there only for what it holds, and is to be opened.
        assert_eq!(rows_of(&monitor, "cargo", none), [(6, vec![7])]);
        assert!(!monitor.process_name_matches(6, &Filter::new("cargo")));
        // Found by its own name, it brings all it holds.
        assert_eq!(rows_of(&monitor, "tool", none), [(6, vec![7, 12, 13])]);
        assert!(monitor.process_name_matches(6, &Filter::new("tool")));
        assert_eq!(rows_of(&monitor, "shop", none).len(), 2);
        // Its total does not depend on the search.
        assert_eq!(monitor.visible_held_figures(6, none).unwrap().members, 4);
    }

    #[test]
    fn hiding_a_row_does_not_hide_what_it_holds() {
        let monitor = folding_monitor();
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        for path in ["/bin/bash", "/opt/homebrew/bin/git"] {
            let signature = match path {
                "/bin/bash" => Signature::Apple,
                _ => Signature::Unsigned,
            };
            monitor.signatures.borrow_mut().insert(path, signature);
        }
        assert_eq!(rows_of(&monitor, "", apple), [(6, vec![7, 13])]);
        let tool = "/Users/me/build/tool";
        monitor
            .signatures
            .borrow_mut()
            .insert(tool, Signature::Apple);
        assert_eq!(rows_of(&monitor, "", apple), [(7, vec![]), (13, vec![])]);
        assert!(!monitor.holds_others(6, apple));
    }

    #[test]
    fn projects_with_one_name_are_told_apart() {
        let mut monitor = project_monitor();
        work_in(&mut monitor, 7, "/other/shop");
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 6), Some("shop (w)"));
        assert_eq!(project_of(&monitor, 7), Some("shop (other)"));
        work_in(&mut monitor, 7, "/w/shop");
        monitor.assign_projects();
        assert_eq!(project_of(&monitor, 6), Some("shop"));
    }

    #[test]
    fn a_process_that_changes_folder_moves_within_a_few_samples() {
        let folder = crate::test_folder::TestFolder::new();
        let root = folder.canonicalize().unwrap();
        for name in ["one", "two"] {
            std::fs::create_dir_all(root.join(name).join(".git")).unwrap();
            std::fs::write(root.join(name).join(".git/HEAD"), "").unwrap();
        }
        let mut child = crate::test_support::spawn(
            std::process::Command::new("/bin/bash")
                .args(["-c", "read -r _; cd ../two; read -r _"])
                .current_dir(root.join("one"))
                .stdin(std::process::Stdio::piped()),
        );
        let pid = child.id() as pid_t;
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        // The test may run outside any app: put the shell in one.
        monitor.forget(pid, sys::identity(pid).unwrap());
        let app = GroupId::MAX;
        add_group(&mut monitor, app, Key::App("/A.app".to_owned()), &[pid]);
        monitor.by_key.insert(Key::App("/A.app".to_owned()), app);
        add_process(&mut monitor, pid, app, "/bin/bash", None, None);
        {
            let uid = monitor.uid;
            let process = monitor.processes.get_mut(&pid).unwrap();
            process.identity = sys::identity(pid).unwrap();
            process.uid = uid;
        }
        monitor.refresh(Needs::NONE);
        let first = project_of(&monitor, pid).map(str::to_owned);
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        for _ in 0..FOLDER_RECHECK_SAMPLES {
            monitor.refresh(Needs::NONE);
        }
        let second = project_of(&monitor, pid).map(str::to_owned);
        // Without its folder it stays where it was, also once the answers
        // remembered are forgotten.
        let _ = std::fs::remove_dir_all(&root);
        monitor.finder = Finder::new(None);
        for _ in 0..FOLDER_RECHECK_SAMPLES {
            monitor.refresh(Needs::NONE);
        }
        let deleted = project_of(&monitor, pid).map(str::to_owned);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(first.as_deref(), Some("one"));
        assert_eq!(second.as_deref(), Some("two"));
        assert_eq!(deleted.as_deref(), Some("two"));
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
        add_group(&mut monitor, 1, Key::App("/bin/ls".to_owned()), &[1]);
        add_process(&mut monitor, 1, 1, "/bin/zsh", Some(0.0), Some(1));
        let hidden = Hidden {
            macos: false,
            apple: true,
        };
        let mut groups = Vec::new();
        monitor.visible_groups(Sort::default(), &Filter::default(), hidden, &mut groups);
        assert!(groups.is_empty());
        assert_eq!(monitor.signatures.borrow().len(), 2);
        monitor.visible_groups(Sort::default(), &Filter::default(), hidden, &mut groups);
        monitor.hidden_counts(hidden);
        assert_eq!(monitor.signatures.borrow().len(), 2, "still read only once");
    }

    #[test]
    fn an_unread_signature_is_not_taken_for_apples() {
        let mut monitor = Monitor::default();
        for (id, app) in [(1, "One"), (2, "Two")] {
            let bundle = format!("/Applications/{app}.app");
            let program = format!("{bundle}/Contents/MacOS/{app}");
            add_group(&mut monitor, id, Key::App(bundle.clone()), &[id as pid_t]);
            add_process(&mut monitor, id as pid_t, id, &program, Some(0.0), Some(1));
            let cache = monitor.signatures.get_mut();
            // The app of one is unread, and the program of the other.
            cache.insert(&bundle, (id == 2).then_some(Signature::Apple));
            cache.insert(&program, (id == 1).then_some(Signature::Apple));
        }
        let hidden = Hidden {
            macos: false,
            apple: true,
        };
        let mut groups = Vec::new();
        monitor.visible_groups(Sort::default(), &Filter::default(), hidden, &mut groups);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn refresh_forgets_signatures_for_paths_no_longer_used() {
        let mut monitor = Monitor::new();
        monitor.refresh(ALL_NEEDS);
        let own = std::process::id() as pid_t;
        let own_path = monitor
            .process(own)
            .and_then(|process| process.path.clone())
            .expect("own executable path");
        {
            let mut cache = monitor.signatures.borrow_mut();
            cache.insert(&own_path, Signature::Apple);
            cache.insert("/Applications/Gone.app", Signature::Apple);
            assert_eq!(cache.len(), 2);
        }
        monitor.refresh(ALL_NEEDS);
        assert_eq!(monitor.signatures.borrow().len(), 1);
        assert!(
            monitor.signature(&own_path) == Some(Signature::Apple),
            "kept the answer for a path still in use"
        );
    }

    #[test]
    fn a_branch_shows_only_beside_another_worktree() {
        let folder = crate::test_folder::TestFolder::new();
        let root = folder.canonicalize().unwrap();
        let mut monitor = folding_monitor();
        monitor.generation = 1;
        let checked_out = |name: &str, branch: &str| {
            let git_dir = root.join(name);
            std::fs::create_dir_all(&git_dir).unwrap();
            std::fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
            let git_dir = Some(git_dir.to_str().unwrap().to_owned());
            Rc::new(Worktree::new(&format!("/w/{name}"), git_dir))
        };
        let (one, two) = (checked_out("one", "main"), checked_out("two", "fix"));
        let settle = |monitor: &mut Monitor, places: &[(pid_t, &Rc<Worktree>)]| {
            for (pid, worktree) in places {
                let process = monitor.processes.get_mut(pid).unwrap();
                process.repository.as_mut().unwrap().1 = Rc::clone(worktree);
            }
            monitor.assign_projects();
            monitor.update_branches();
        };
        let none = Hidden::default();
        settle(
            &mut monitor,
            &[(5, &one), (6, &one), (7, &one), (12, &one), (13, &one)],
        );
        assert!(
            monitor
                .processes()
                .all(|process| process.branch().is_none())
        );

        // The tool and what it started work in another; git in the first.
        settle(&mut monitor, &[(6, &two), (7, &two), (12, &two)]);
        let shown = |monitor: &Monitor| {
            [4, 5, 6, 7, 13].map(|pid| monitor.shown_branch(pid, none).map(str::to_owned))
        };
        let (main, fix) = (Some("main".to_owned()), Some("fix".to_owned()));
        assert_eq!(shown(&monitor), [None, main.clone(), fix, None, main]);
        // A search finds it, and never goes to the web with it.
        assert_eq!(rows_of(&monitor, "fix", none), [(6, vec![7, 12, 13])]);
        assert_eq!(
            rows_of(&monitor, "main", none),
            [(6, vec![13]), (5, vec![])]
        );
        assert_eq!(monitor.process(6).unwrap().web_search_name(), "tool");

        settle(&mut monitor, &[(6, &one), (7, &one), (12, &one)]);
        assert_eq!(shown(&monitor), [const { None }; 5]);
    }

    #[test]
    fn equal_names_sort_by_branch() {
        let mut monitor = folding_monitor();
        for (pid, branch) in [(5, "b"), (12, "a")] {
            let process = monitor.processes.get_mut(&pid).unwrap();
            (process.name, process.branch) = ("zsh".to_owned(), Some(branch.into()));
        }
        let by_name = |ascending| {
            let sort = Sort {
                column: Column::Name,
                ascending,
            };
            let (a, b) = (&monitor.processes[&12], &monitor.processes[&5]);
            compare_processes(a, b, sort)
        };
        assert_eq!(by_name(true), Ordering::Less);
        assert_eq!(by_name(false), Ordering::Greater);
    }

    const LAMPS_WIDGET: &str =
        "/Applications/Lamps.app/Contents/PlugIns/LampsWidget.appex/Contents/MacOS/LampsWidget";
    const EXTENSIONS: &str = "Widgets and Extensions";

    /// [`fake_monitor`] with two apps that are not open: Lamps (6: 20, 21), and
    /// Maps, of Apple (7: 22).
    fn extensions_monitor() -> Monitor {
        let mut monitor = fake_monitor();
        let lamps = "/Applications/Lamps.app";
        let maps = "/System/Applications/Maps.app";
        let maps_widget = "/System/Applications/Maps.app/Contents/PlugIns/MapsWidget.appex/Contents/MacOS/MapsWidget";
        add_group(&mut monitor, 6, Key::App(lamps.to_owned()), &[20, 21]);
        add_group(&mut monitor, 7, Key::App(maps.to_owned()), &[22]);
        add_process(&mut monitor, 20, 6, LAMPS_WIDGET, Some(1.5), Some(1500));
        let service =
            "/System/Library/Frameworks/Web.framework/XPCServices/Web.xpc/Contents/MacOS/Web";
        add_process(&mut monitor, 21, 6, service, None, None);
        add_process(&mut monitor, 22, 7, maps_widget, Some(0.5), Some(800));
        {
            let mut cache = monitor.signatures.borrow_mut();
            for path in [lamps, LAMPS_WIDGET] {
                cache.insert(path, Signature::Unsigned);
            }
            for path in [service, maps, maps_widget] {
                cache.insert(path, Signature::Apple);
            }
        }
        monitor.projects_stale = true;
        monitor.find_extension_apps();
        monitor
    }

    fn top(monitor: &Monitor, sort: Sort, filter: &str, hidden: Hidden) -> Vec<TopRow> {
        let mut rows = Vec::new();
        let filter = Filter::new(filter);
        monitor.visible_top(None, EXTENSIONS, sort, &filter, hidden, &mut rows);
        rows
    }

    fn inside(monitor: &Monitor, sort: Sort, filter: &str, hidden: Hidden) -> Vec<GroupId> {
        let mut apps = Vec::new();
        monitor.visible_extension_apps(sort, &Filter::new(filter), hidden, &mut apps);
        apps
    }

    #[test]
    fn apps_with_only_extensions_share_one_row_with_their_sums() {
        let monitor = extensions_monitor();
        let all = Hidden::default();
        let rows = top(&monitor, Sort::default(), "", all);
        assert_eq!(rows.len(), 6);
        assert!(!rows.contains(&TopRow::Group(6)) && !rows.contains(&TopRow::Group(7)));
        assert_eq!(inside(&monitor, Sort::default(), "", all), [6, 7]);

        let figures = monitor.extension_figures(all).unwrap();
        assert_eq!((figures.members, figures.unreadable), (3, 1));
        assert_eq!(figures.readable_cpu(), Some(2.0));
        assert_eq!(figures.readable_memory(), Some(2300));
        // What is not about the window's table stays as it was.
        assert_eq!(monitor.app_count(), 5);
        let mut groups = Vec::new();
        monitor.visible_groups(Sort::default(), &Filter::default(), all, &mut groups);
        assert_eq!(groups.len(), 7);

        let none = fake_monitor();
        assert!(!top(&none, Sort::default(), "", all).contains(&TopRow::Extensions));
        assert!(!top(&none, Sort::default(), "widgets", all).contains(&TopRow::Extensions));
        assert!(none.extension_figures(all).is_none());
    }

    #[test]
    fn the_row_of_extensions_is_sorted_by_what_it_shows() {
        let monitor = extensions_monitor();
        let position = |column, ascending| {
            let rows = top(&monitor, Sort { column, ascending }, "", Hidden::default());
            rows.iter().position(|&row| row == TopRow::Extensions)
        };
        // 2300 of memory: after node, with 3000, and before Terminal, 1500.
        assert_eq!(position(Column::Memory, false), Some(1));
        assert_eq!(position(Column::Memory, true), Some(4));
        // Brave Browser, macOS, node, Safari, Terminal and this one.
        assert_eq!(position(Column::Name, true), Some(5));
        assert_eq!(position(Column::Name, false), Some(0));
        // Three processes, as macOS, and four in Terminal.
        assert_eq!(position(Column::Processes, false), Some(2));
        let by_name = Sort {
            column: Column::Name,
            ascending: false,
        };
        assert_eq!(inside(&monitor, by_name, "", Hidden::default()), [7, 6]);
    }

    #[test]
    fn a_search_finds_an_app_in_the_row_of_extensions_by_either_name() {
        const APP: &str = "/System/Applications/FindMy.app";
        let mut monitor = fake_monitor();
        app_names::with(
            |_| "Buscar".to_owned(),
            || add_group(&mut monitor, 8, Key::App(APP.to_owned()), &[30]),
        );
        // Its process has neither name.
        let widget = format!("{APP}/Contents/PlugIns/People.appex/Contents/MacOS/People");
        add_process(&mut monitor, 30, 8, &widget, Some(0.5), Some(800));
        monitor.projects_stale = true;
        monitor.find_extension_apps();
        let (sort, all) = (Sort::default(), Hidden::default());
        for text in ["buscar", "findmy"] {
            assert_eq!(top(&monitor, sort, text, all), [TopRow::Extensions]);
            assert_eq!(inside(&monitor, sort, text, all), [8], "{text}");
        }
        assert!(top(&monitor, sort, "lamps", all).is_empty());
    }

    #[test]
    fn a_search_finds_the_row_of_extensions_by_its_name_or_its_apps() {
        let monitor = extensions_monitor();
        let search = |text| top(&monitor, Sort::default(), text, Hidden::default());
        let found = |text| inside(&monitor, Sort::default(), text, Hidden::default());
        assert_eq!(search("lamps"), [TopRow::Extensions]);
        assert_eq!(found("lamps"), [6]);
        assert_eq!(search("22"), [TopRow::Extensions]);
        assert_eq!(found("22"), [7]);
        assert_eq!(search("and ext"), [TopRow::Extensions]);
        assert_eq!(search("brave"), [TopRow::Group(4)]);
        // Its sums do not depend on the search.
        assert_eq!(
            monitor
                .extension_figures(Hidden::default())
                .unwrap()
                .members,
            3
        );
    }

    #[test]
    fn hiding_apples_apps_leaves_them_out_of_the_row_of_extensions() {
        let mut monitor = extensions_monitor();
        let apple = Hidden {
            macos: false,
            apple: true,
        };
        assert_eq!(inside(&monitor, Sort::default(), "", apple), [6]);
        let figures = monitor.extension_figures(apple).unwrap();
        assert_eq!(figures.readable_memory(), Some(1500));
        assert_eq!(monitor.hidden_counts(apple).apps, 2, "Safari and Maps");
        // Hidden rows stay hidden, also when the row is found by its name.
        assert_eq!(top(&monitor, Sort::default(), "maps", apple), []);

        exit(&mut monitor, 20);
        exit(&mut monitor, 21);
        monitor.drop_empty_groups();
        monitor.find_extension_apps();
        for filter in ["", "widgets"] {
            let rows = top(&monitor, Sort::default(), filter, apple);
            assert!(!rows.contains(&TopRow::Extensions), "{filter}");
        }
    }

    #[test]
    fn an_app_keeps_its_group_when_it_opens_and_closes() {
        let mut monitor = extensions_monitor();
        let main = "/Applications/Lamps.app/Contents/MacOS/Lamps";
        add_process(&mut monitor, 23, 6, main, Some(1.0), Some(100));
        monitor.groups.get_mut(&6).unwrap().members.push(23);
        monitor.projects_stale = true;
        monitor.find_extension_apps();
        let all = Hidden::default();
        assert!(top(&monitor, Sort::default(), "", all).contains(&TopRow::Group(6)));
        assert_eq!(inside(&monitor, Sort::default(), "", all), [7]);
        assert_eq!(
            monitor
                .visible_group_figures(6, &Filter::default(), all)
                .unwrap()
                .members,
            3,
            "with its extensions"
        );

        exit(&mut monitor, 23);
        monitor.find_extension_apps();
        assert!(!top(&monitor, Sort::default(), "", all).contains(&TopRow::Group(6)));
        assert_eq!(inside(&monitor, Sort::default(), "", all), [6, 7]);
    }

    #[test]
    fn the_table_has_a_row_for_what_a_search_leaves_in() {
        let monitor = folding_monitor();
        let shows = |pid, filter: &str| monitor.shows(pid, &Filter::new(filter), Hidden::default());
        assert!(shows(4, "") && shows(4, "terminal"));
        assert!(!shows(4, "cargo"));
        assert!(!shows(999, ""));
    }
}
