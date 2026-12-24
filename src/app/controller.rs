//! The one object AppKit talks to: application, window, toolbar and outline
//! delegate, outline data source, and target of the menu actions.
//!
//! Refreshing works in three steps that keep the table's own state (selection,
//! expanded rows, scroll position) intact:
//! 1. [`Monitor::refresh`] takes a sample;
//! 2. [`outline::sync`] turns the old row order into the new one with
//!    removals, moves and insertions;
//! 3. [`Controller::update_cells`] rewrites the text of rows that are loaded
//!    and whose displayed figures changed.
//!
//! That happens only while the window can be seen. The rest of the time a slow
//! timer reads just the counters behind the graphs ([`Sampler`]).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};

use monirust::background::Sampler;
use monirust::busiest::{Reader, Usage};
use monirust::containers::{self as engine, Entry, Figures, Machine, Tracker};
use monirust::disk;
use monirust::format::{Cpu, CpuTime, MISSING, Memory, Power, Rate};
use monirust::group::Kind;
use monirust::history::Timeline;
use monirust::known::Known;
use monirust::lang::Text;
use monirust::monitor::{
    Filter, GroupFigures, GroupId, Hidden, Member, Monitor, Needs, Sort, Summary, TopRow,
};
use monirust::peaks::{Moment, Top};
use monirust::sys::{self, Identity, MemoryStats};
use monirust::texts;
use monirust::views::{self, Counts, View};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationDelegate, NSApplicationTerminateReply,
    NSBezelStyle, NSButton, NSCellImagePosition, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSControlTextEditingDelegate, NSFont, NSFontWeightRegular, NSImage,
    NSMenu, NSMenuItem, NSMenuItemValidation, NSMenuToolbarItem, NSOutlineView,
    NSOutlineViewDataSource, NSOutlineViewDelegate, NSSearchField, NSSearchToolbarItem,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTableCellView, NSTableColumn, NSTableRowView,
    NSToolbar, NSToolbarDelegate, NSToolbarFlexibleSpaceItemIdentifier, NSToolbarItem,
    NSToolbarItemValidation, NSView, NSWindow, NSWindowDelegate, NSWindowOcclusionState,
    NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSInteger, NSLocale, NSNotification, NSNumber,
    NSObjectNSDelayedPerforming, NSPoint, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSSortDescriptor, NSString, NSTimer, NSUserDefaults, ns_string,
};

use super::cells::Col;
use super::clean_up;
use super::containers;
use super::ignored;
use super::info;
use super::lang::{self, ns};
use super::menu_bar::MenuBar;
use super::outline::{self, Tree};
use super::prefs;
use super::quit;
use super::reopen;
use super::rows::Row;
use super::updater;
use super::web;
use super::whats_new;
use super::window::{self, Ui};

/// Seconds between samples while the window is visible.
const INTERVAL: f64 = 2.0;
/// Seconds between samples of the graphs' counters while the window cannot
/// be seen.
const HIDDEN_INTERVAL: f64 = 10.0;
/// How late macOS may fire them, to batch the wake-ups with others. The
/// graphs count real elapsed time, so a late sample loses nothing.
const HIDDEN_TOLERANCE: f64 = 5.0;
/// Time between the baseline sample on becoming visible and the next one.
const RESUME_DELAY: f64 = 0.2;
/// `NSUserDefaults` keys of the two remembered visibility options.
const HIDE_MACOS_KEY: &str = "HideMacOSProcesses";
const HIDE_APPLE_KEY: &str = "HideAppleApps";
/// A view switch samples at once; when the last sample is younger than this
/// (half [`INTERVAL`], in nanoseconds), CPU rates keep their previous values.
const MIN_RATE_INTERVAL_NS: u64 = 1_000_000_000;

/// What a loaded row currently displays, so unchanged rows are skipped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    /// For process rows; a new process under the same pid needs every
    /// column rewritten, not only the figures.
    identity: Option<Identity>,
    cpu: Option<Cpu>,
    cpu_time: Option<CpuTime>,
    threads: Option<u64>,
    memory: Option<Memory>,
    compressed: Option<Memory>,
    bytes_written: Option<Memory>,
    bytes_read: Option<Memory>,
    write_rate: Option<Rate>,
    read_rate: Option<Rate>,
    sent_bytes: Option<Memory>,
    received_bytes: Option<Memory>,
    sent_rate: Option<Rate>,
    received_rate: Option<Rate>,
    power: Option<Power>,
    preventing_sleep: Option<bool>,
    gpu: Option<Cpu>,
    gpu_time: Option<CpuTime>,
    count: usize,
    /// A change adds or removes the "Abandoned" mark on the name.
    abandoned: bool,
    /// The age shown in an abandoned row's tooltip, rounded down to the unit
    /// it is shown in, so the cell is rewritten only when the text changes.
    abandoned_age: Option<u64>,
    /// Changes with a project's name, which can gain or lose its folder, and
    /// with a process's own or its branch: a helper stops being one when the
    /// process that started it exits.
    name: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum IconKey {
    Group(GroupId),
    /// One shared icon for projects.
    Project,
    /// One shared icon for the areas of macOS.
    Area,
    /// One shared icon for command-line programs.
    Executable,
    /// That of the row of apps with only extensions running.
    Extensions,
}

pub struct State {
    pub monitor: Monitor,
    /// OrbStack's containers, as last read.
    pub containers: Tracker,
    /// The process that runs them, if OrbStack is running.
    machine: Option<Machine>,
    view_index: usize,
    sort: Sort,
    filter: Filter,
    /// The filter that leaves nothing out.
    everything: Filter,
    pub hidden: Hidden,
    shown: HashMap<Row, Shown>,
    icons: HashMap<IconKey, Retained<NSImage>>,
    /// Outline state saved by a view switch while the window was hidden;
    /// put back after the next refresh when it becomes visible.
    pending_outline: Option<OutlineState>,
    decimal: char,
    /// Last labels and figures written to each panel of the current bar.
    summary_text: Vec<String>,
    summary_labels: Vec<String>,
    // Buffers reused on every refresh.
    text: String,
    rows: Vec<(NSInteger, Row)>,
}

impl State {
    /// Called when the window stops being sampled in full.
    fn pause(&mut self) {
        self.monitor.stop_network();
        self.containers.pause();
    }

    /// Filters by `text`. Unless OrbStack's row is open, what was read of its
    /// containers is old and not to be found.
    fn search(&mut self, text: &str, containers_open: bool) {
        if !containers_open {
            self.containers.close();
        }
        self.filter = Filter::new(text);
    }

    pub(super) fn new() -> Self {
        let decimal = NSLocale::currentLocale()
            .decimalSeparator()
            .to_string()
            .chars()
            .next()
            .unwrap_or('.');
        let defaults = NSUserDefaults::standardUserDefaults();
        let hidden = Hidden {
            macos: defaults.boolForKey(&NSString::from_str(HIDE_MACOS_KEY)),
            apple: defaults.boolForKey(&NSString::from_str(HIDE_APPLE_KEY)),
        };
        let mut monitor = Monitor::new();
        monitor.set_ignored(ignored::load(&defaults));
        State {
            monitor,
            containers: containers::tracker(),
            machine: None,
            view_index: 0,
            sort: Sort::default(),
            filter: Filter::default(),
            everything: Filter::default(),
            hidden,
            shown: HashMap::new(),
            icons: HashMap::new(),
            pending_outline: None,
            decimal,
            summary_text: Vec::new(),
            summary_labels: Vec::new(),
            text: String::new(),
            rows: Vec::new(),
        }
    }

    pub fn exists(&self, row: Row) -> bool {
        exists(&self.monitor, &self.containers, self.machine, row)
    }

    /// OrbStack's virtual machine.
    pub fn machine(&self) -> Option<Machine> {
        self.machine
    }

    /// The same, if the rows of its containers take the place of its process.
    fn open_machine(&self) -> Option<Machine> {
        self.machine.filter(|_| self.containers.is_live())
    }

    /// Whether the search finds containers in group `id`.
    fn finds_containers(&self, id: GroupId) -> bool {
        self.open_machine()
            .is_some_and(|machine| machine.group == id)
            && self.containers.any_matches(&self.filter)
    }

    /// The group that `row` is or is in, if it is about apps or processes.
    fn group_of(&self, row: Row) -> Option<GroupId> {
        match row {
            Row::Group(id) => Some(id),
            Row::Project(id) => Some(self.monitor.project(id)?.group),
            Row::Process(pid) | Row::Holder(pid) => Some(self.monitor.process(pid)?.group),
            Row::Extensions | Row::Stack(_) | Row::Container(_) | Row::Machine(_) => None,
        }
    }

    /// Whether `row` is, or is in, an app of which only extensions are running.
    fn in_extensions(&self, row: Row) -> bool {
        self.group_of(row)
            .and_then(|id| self.monitor.group(id))
            .is_some_and(|group| group.only_extensions)
    }

    /// What the search asks of `row`: nothing if it is in the row of the apps
    /// with only extensions running and that one is found by its own name.
    fn filter_of(&self, row: Row) -> &Filter {
        if self.filter.matches(texts::EXTENSIONS.get()) && self.in_extensions(row) {
            &self.everything
        } else {
            &self.filter
        }
    }

    /// Whether the table has `row`, of an app, a project or a process, in
    /// sight or not.
    fn shows(&self, row: Row) -> bool {
        let filter = self.filter_of(row);
        match row {
            Row::Process(pid) | Row::Holder(pid) => self.monitor.shows(pid, filter, self.hidden),
            _ => self.figures(row).is_some(),
        }
    }

    pub fn is_searching(&self) -> bool {
        !self.filter.is_empty()
    }

    /// Fills `rows` with those under OrbStack's: its containers, its other
    /// processes and, always last, what is left of its virtual machine.
    fn machine_rows(&self, machine: Machine, rows: &mut Vec<Row>) {
        let everything = Filter::default();
        let own_name = self.monitor.group_name_matches(machine.group, &self.filter);
        let filter = if own_name { &everything } else { &self.filter };
        let entries = self.containers.entries(self.sort, filter);
        rows.extend(entries.into_iter().map(|entry| match entry {
            Entry::Stack(id) => Row::Stack(id),
            Entry::Container(id) => Row::Container(id),
        }));
        let mut members = Vec::new();
        self.monitor.visible_children(
            machine.group,
            self.sort,
            &self.filter,
            self.hidden,
            &mut members,
        );
        let mut rest = filter.matches(texts::VIRTUAL_MACHINE.get());
        for member in members {
            match member {
                Member::Project(id) => rows.push(Row::Project(id)),
                Member::Process(pid) if pid == machine.pid => rest = true,
                Member::Process(pid) => rows.push(Row::Process(pid)),
            }
        }
        if rest {
            rows.push(Row::Machine(machine.group));
        }
    }

    /// Figures of a row about containers.
    fn container_figures(&self, row: Row) -> Figures {
        match row {
            Row::Stack(id) => self.containers.stack_figures(id),
            Row::Container(id) => self
                .containers
                .container(id)
                .map_or_else(Figures::default, engine::container_figures),
            _ => {
                let machine = self.machine.and_then(|m| self.monitor.process(m.pid));
                let (cpu, memory) = machine.map_or((None, None), |m| (m.cpu, m.memory));
                self.containers.rest(cpu, memory)
            }
        }
    }

    /// Fills `rows` with what the outline should show under `parent`, or at
    /// the top level.
    fn wanted_rows(&self, parent: Option<Row>, rows: &mut Vec<Row>) {
        let (monitor, sort, hidden) = (&self.monitor, self.sort, self.hidden);
        let filter = parent.map_or(&self.filter, |parent| self.filter_of(parent));
        rows.clear();
        match parent {
            None => {
                let mut top = Vec::new();
                let also = self
                    .machine
                    .map(|machine| machine.group)
                    .filter(|&id| self.finds_containers(id));
                let extensions = texts::EXTENSIONS.get();
                monitor.visible_top(also, extensions, sort, filter, hidden, &mut top);
                rows.extend(top.into_iter().map(|row| match row {
                    TopRow::Group(id) => Row::Group(id),
                    TopRow::Extensions => Row::Extensions,
                }));
            }
            Some(Row::Extensions) => {
                let filter = if filter.matches(texts::EXTENSIONS.get()) {
                    &self.everything
                } else {
                    filter
                };
                let mut apps = Vec::new();
                monitor.visible_extension_apps(sort, filter, hidden, &mut apps);
                rows.extend(apps.into_iter().map(Row::Group));
            }
            Some(Row::Group(id)) => {
                if let Some(machine) = self.open_machine().filter(|m| m.group == id) {
                    self.machine_rows(machine, rows);
                    return;
                }
                let mut members = Vec::new();
                monitor.visible_children(id, sort, filter, hidden, &mut members);
                rows.extend(members.into_iter().map(|member| match member {
                    Member::Project(id) => Row::Project(id),
                    Member::Process(pid) => Row::Process(pid),
                }));
            }
            Some(Row::Project(id)) => {
                let mut pids = Vec::new();
                monitor.visible_project_members(id, sort, filter, hidden, &mut pids);
                rows.extend(pids.into_iter().map(|pid| {
                    if monitor.holds_others(pid, hidden) {
                        Row::Holder(pid)
                    } else {
                        Row::Process(pid)
                    }
                }));
            }
            Some(Row::Holder(pid)) => {
                let mut pids = Vec::new();
                monitor.visible_held(pid, sort, filter, hidden, &mut pids);
                rows.extend(pids.into_iter().map(Row::Process));
            }
            Some(Row::Stack(id)) => {
                let everything = Filter::default();
                let own_name = self
                    .machine
                    .is_some_and(|machine| monitor.group_name_matches(machine.group, filter));
                let filter = if own_name { &everything } else { filter };
                let entries = self.containers.stack_entries(id, sort, filter);
                rows.extend(entries.into_iter().map(Row::Container));
            }
            Some(Row::Process(_) | Row::Container(_) | Row::Machine(_)) => {}
        }
    }

    /// Whether the search shows `row` only for some of what it holds.
    fn shown_partly(&self, row: Row) -> bool {
        let filter = self.filter_of(row);
        !match row {
            Row::Extensions => filter.matches(texts::EXTENSIONS.get()),
            Row::Group(id) => self.monitor.group_name_matches(id, filter),
            Row::Project(id) => self.monitor.project_name_matches(id, filter),
            Row::Holder(pid) => self.monitor.process_name_matches(pid, filter),
            Row::Stack(id) => {
                self.containers.stack_matches(id, &self.filter)
                    || self.machine.is_some_and(|machine| {
                        self.monitor.group_name_matches(machine.group, &self.filter)
                    })
            }
            Row::Process(_) | Row::Container(_) | Row::Machine(_) => true,
        }
    }

    /// Figures of a row that sums others.
    fn figures(&self, row: Row) -> Option<GroupFigures> {
        let filter = self.filter_of(row);
        match row {
            Row::Extensions => self.monitor.extension_figures(self.hidden),
            Row::Group(id) if self.finds_containers(id) => {
                self.monitor
                    .visible_group_figures(id, &Filter::default(), self.hidden)
            }
            Row::Group(id) => self.monitor.visible_group_figures(id, filter, self.hidden),
            Row::Project(id) => self
                .monitor
                .visible_project_figures(id, filter, self.hidden),
            Row::Holder(pid) => self.monitor.visible_held_figures(pid, self.hidden),
            Row::Process(_) | Row::Stack(_) | Row::Container(_) | Row::Machine(_) => None,
        }
    }

    fn tooltip(&self, row: Row) -> Option<String> {
        let own = match row {
            Row::Process(pid) | Row::Holder(pid) => {
                let process = self.monitor.process(pid)?;
                process
                    .abandoned_reason(sys::now_ns())
                    .or_else(|| process_tooltip(process.known, process.path.as_deref()))
            }
            Row::Project(id) => self
                .monitor
                .project(id)?
                .repository()
                .map(|repository| repository.folder.clone()),
            Row::Stack(id) => {
                let compose = &self.containers.stack(id)?.compose;
                let lines = [Some(&compose.project), compose.folder.as_ref()];
                Some(
                    lines
                        .into_iter()
                        .flatten()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            Row::Container(id) => {
                let reading = &self.containers.container(id)?.reading;
                Some(format!("{}\n{}", reading.name, reading.image))
            }
            Row::Machine(_) => Some(texts::VIRTUAL_MACHINE_IS.to_string()),
            Row::Extensions => Some(texts::EXTENSIONS_ARE.to_string()),
            Row::Group(_) => None,
        };
        if !row.opens() || matches!(row, Row::Stack(_)) {
            return own;
        }
        let note = if self.view().needs().network && !self.monitor.network_available() {
            Some(texts::NETWORK_UNAVAILABLE.to_string())
        } else {
            self.figures(row)
                .filter(|figures| figures.unreadable > 0)
                .map(|figures| {
                    let text = if self.view().needs().gpu {
                        texts::gpu_figures_left_out
                    } else {
                        texts::figures_left_out
                    };
                    text(figures.unreadable, figures.members)
                })
        };
        match (own, note) {
            (Some(own), Some(note)) => Some(format!("{own}\n{note}")),
            (own, note) => own.or(note),
        }
    }

    fn view(&self) -> &'static View {
        &views::VIEWS[self.view_index]
    }

    fn reset_summary(&mut self) {
        let count = self.view().panels.len();
        self.summary_text = vec![String::new(); count];
        self.summary_labels = vec![String::new(); count];
    }

    fn shown(&self, row: Row) -> Shown {
        let shown = self.shown_figures(row);
        let Some(process) = row.pid().and_then(|pid| self.monitor.process(pid)) else {
            return shown;
        };
        Shown {
            identity: Some(process.identity),
            abandoned: process.abandoned,
            abandoned_age: process.abandoned.then(|| {
                shown_age(sys::now_ns().saturating_sub(process.started_ns) / 1_000_000_000)
            }),
            name: hash(&(
                process.display_name(),
                // Its tooltip.
                &process.path,
                self.monitor.shown_branch(process.pid, self.hidden),
            )),
            ..shown
        }
    }

    fn shown_figures(&self, row: Row) -> Shown {
        match row {
            Row::Stack(_) | Row::Container(_) | Row::Machine(_) => {
                let figures = self.container_figures(row);
                Shown {
                    cpu: figures.cpu.map(Cpu::new),
                    memory: figures.memory.map(Memory::new),
                    count: figures.count,
                    name: match row {
                        Row::Stack(id) => hash(&self.containers.stack(id).map(|s| &s.name)),
                        Row::Container(id) => hash(&self.containers.container(id).map(|c| &c.name)),
                        _ => 0,
                    },
                    ..Shown::default()
                }
            }
            Row::Extensions | Row::Group(_) | Row::Project(_) | Row::Holder(_) => {
                match self.figures(row) {
                    Some(figures) => Shown {
                        cpu: figures.readable_cpu().map(Cpu::new),
                        cpu_time: figures.readable_cpu_time().map(CpuTime::new),
                        threads: figures.readable_threads(),
                        memory: figures.readable_memory().map(Memory::new),
                        compressed: figures.readable_compressed().map(Memory::new),
                        bytes_written: figures.readable_bytes_written().map(Memory::new),
                        bytes_read: figures.readable_bytes_read().map(Memory::new),
                        write_rate: figures.readable_write_rate().map(Rate::new),
                        read_rate: figures.readable_read_rate().map(Rate::new),
                        sent_bytes: figures.readable_network_sent().map(Memory::new),
                        received_bytes: figures.readable_network_received().map(Memory::new),
                        sent_rate: figures.readable_network_sent_rate().map(Rate::new),
                        received_rate: figures.readable_network_received_rate().map(Rate::new),
                        power: figures.readable_power().map(Power::new),
                        preventing_sleep: figures.preventing_sleep,
                        gpu: figures.readable_gpu().map(Cpu::new),
                        gpu_time: figures.readable_gpu_time().map(CpuTime::new),
                        count: figures.members,
                        name: match row {
                            Row::Project(id) => {
                                hash(&self.monitor.project(id).map(|project| &project.name))
                            }
                            _ => 0,
                        },
                        ..Shown::default()
                    },
                    None => Shown::default(),
                }
            }
            Row::Process(pid) => match self.monitor.process(pid) {
                Some(process) => Shown {
                    cpu: process.cpu.map(Cpu::new),
                    cpu_time: process.cpu_time.map(CpuTime::new),
                    threads: process.threads.map(u64::from),
                    memory: process.memory.map(Memory::new),
                    compressed: process.compressed.map(Memory::new),
                    bytes_written: process.bytes_written.map(Memory::new),
                    bytes_read: process.bytes_read.map(Memory::new),
                    write_rate: process.write_rate.map(Rate::new),
                    read_rate: process.read_rate.map(Rate::new),
                    sent_bytes: process.network_sent.map(Memory::new),
                    received_bytes: process.network_received.map(Memory::new),
                    sent_rate: process.network_sent_rate.map(Rate::new),
                    received_rate: process.network_received_rate.map(Rate::new),
                    power: process.power.map(Power::new),
                    preventing_sleep: process.preventing_sleep,
                    gpu: process.gpu.map(Cpu::new),
                    gpu_time: process.gpu_time.map(CpuTime::new),
                    ..Shown::default()
                },
                None => Shown::default(),
            },
        }
    }

    /// Writes the text of `col` for `row` into `self.text`; returns whether
    /// it is the placeholder for an undisclosed figure.
    fn write_text(&mut self, row: Row, col: Col) -> bool {
        self.text.clear();
        let shown = self.shown(row);
        let decimal = self.decimal;
        let out = &mut self.text;
        match col {
            Col::Name => match row {
                Row::Extensions => out.push_str(texts::EXTENSIONS.get()),
                Row::Group(id) => {
                    if let Some(group) = self.monitor.group(id) {
                        out.push_str(&group.shown_name);
                    }
                }
                Row::Project(id) => {
                    if let Some(project) = self.monitor.project(id) {
                        out.push_str(&project.name);
                    }
                }
                Row::Stack(id) => {
                    if let Some(stack) = self.containers.stack(id) {
                        out.push_str(&stack.name);
                    }
                }
                Row::Container(id) => {
                    if let Some(container) = self.containers.container(id) {
                        out.push_str(&container.name);
                    }
                }
                Row::Machine(_) => out.push_str(texts::VIRTUAL_MACHINE.get()),
                Row::Process(pid) | Row::Holder(pid) => {
                    if let Some(process) = self.monitor.process(pid) {
                        out.push_str(process.display_name());
                        if let Some(branch) = self.monitor.shown_branch(pid, self.hidden) {
                            out.push_str(" — ");
                            out.push_str(branch);
                        }
                        if process.abandoned {
                            out.push_str(texts::ABANDONED_MARK.get());
                        }
                    }
                }
            },
            Col::Cpu => match shown.cpu {
                Some(cpu) => cpu.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Memory => match shown.memory {
                Some(memory) => memory.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::CpuTime => match shown.cpu_time {
                Some(time) => time.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Threads => match shown.threads {
                Some(threads) => {
                    let _ = write!(out, "{threads}");
                }
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::CompressedMemory => match shown.compressed {
                Some(memory) => memory.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::BytesWritten => match shown.bytes_written {
                Some(bytes) => bytes.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::BytesRead => match shown.bytes_read {
                Some(bytes) => bytes.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::WriteRate => match shown.write_rate {
                Some(rate) => rate.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::ReadRate => match shown.read_rate {
                Some(rate) => rate.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::SentBytes => match shown.sent_bytes {
                Some(bytes) => bytes.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::ReceivedBytes => match shown.received_bytes {
                Some(bytes) => bytes.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::SentRate => match shown.sent_rate {
                Some(rate) => rate.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::ReceivedRate => match shown.received_rate {
                Some(rate) => rate.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Power => match shown.power {
                Some(power) => power.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Gpu => match shown.gpu {
                Some(gpu) => gpu.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::GpuTime => match shown.gpu_time {
                Some(time) => time.write(out, decimal),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::PreventingSleep => match shown.preventing_sleep {
                Some(prevents) => out.push_str(if prevents { texts::YES } else { texts::NO }.get()),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Count => {
                if row.opens() {
                    let _ = write!(out, "{}", shown.count);
                }
            }
            Col::Pid => {
                if let Some(pid) = row.pid() {
                    let _ = write!(out, "{pid}");
                }
            }
        }
        false
    }

    /// Formats a memory figure with this system's decimal separator, or "—".
    pub fn memory_text(&self, bytes: Option<u64>) -> String {
        let mut out = String::new();
        match bytes {
            Some(bytes) => Memory::new(bytes).write(&mut out, self.decimal),
            None => out.push_str(MISSING),
        }
        out
    }

    fn icon(&mut self, row: Row) -> Option<Retained<NSImage>> {
        let id = match row {
            Row::Group(id) => id,
            Row::Extensions | Row::Project(_) | Row::Stack(_) => {
                let area = match row {
                    Row::Project(id) => self.monitor.project(id)?.area(),
                    _ => None,
                };
                let (key, symbol, description) = match (row, area) {
                    (Row::Extensions, _) => (
                        IconKey::Extensions,
                        ns_string!("puzzlepiece.extension"),
                        texts::APP_GROUP,
                    ),
                    (_, Some(_)) => (IconKey::Area, ns_string!("square.grid.2x2"), texts::AREA),
                    (_, None) => (IconKey::Project, ns_string!("folder"), texts::PROJECT),
                };
                if let Some(icon) = self.icons.get(&key) {
                    return Some(icon.clone());
                }
                let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    symbol,
                    Some(&ns(description)),
                )?;
                self.icons.insert(key, icon.clone());
                return Some(icon);
            }
            Row::Process(_) | Row::Holder(_) | Row::Container(_) | Row::Machine(_) => {
                return None;
            }
        };
        let group = self.monitor.group(id)?;
        let key = match group.kind() {
            Kind::Other => IconKey::Executable,
            Kind::App | Kind::System => IconKey::Group(id),
        };
        if let Some(icon) = self.icons.get(&key) {
            return Some(icon.clone());
        }
        let icon = match (group.kind(), group.key.bundle()) {
            (Kind::App, Some(bundle)) => app_icon(bundle),
            (Kind::System, _) => NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("apple.logo"),
                Some(ns_string!("macOS")),
            )?,
            #[expect(clippy::disallowed_methods, reason = "a program of macOS")]
            _ => NSWorkspace::sharedWorkspace().iconForFile(ns_string!("/bin/sh")),
        };
        icon.setSize(NSSize::new(16.0, 16.0));
        self.icons.insert(key, icon.clone());
        Some(icon)
    }

    /// Drops cached objects of rows that no longer exist.
    fn prune(&mut self) {
        let (monitor, containers, machine) = (&self.monitor, &self.containers, self.machine);
        let exists = |row: &Row| exists(monitor, containers, machine, *row);
        self.shown.retain(|row, _| exists(row));
        self.icons.retain(|key, _| match *key {
            IconKey::Group(id) => monitor.group(id).is_some(),
            IconKey::Executable | IconKey::Project | IconKey::Area | IconKey::Extensions => true,
        });
    }
}

/// Whether `row` still stands for something.
fn exists(monitor: &Monitor, containers: &Tracker, machine: Option<Machine>, row: Row) -> bool {
    match row {
        Row::Extensions => monitor.groups().any(|group| group.only_extensions),
        Row::Group(id) => monitor.group(id).is_some(),
        Row::Project(id) => monitor.project(id).is_some(),
        Row::Process(pid) | Row::Holder(pid) => monitor.process(pid).is_some(),
        Row::Stack(id) => machine.is_some() && containers.stack(id).is_some(),
        Row::Container(id) => machine.is_some() && containers.container(id).is_some(),
        Row::Machine(id) => machine.is_some_and(|machine| machine.group == id),
    }
}

pub struct Ivars {
    state: RefCell<State>,
    /// The rows the outline shows.
    tree: RefCell<Tree>,
    ui: OnceCell<Ui>,
    search: OnceCell<Retained<NSSearchField>>,
    filter_item: OnceCell<Retained<NSToolbarItem>>,
    views: OnceCell<Retained<NSSegmentedControl>>,
    updater: updater::Runtime,
    containers: containers::Runtime,
    /// The only timer: every [`INTERVAL`] while the window can be seen, every
    /// [`HIDDEN_INTERVAL`] while [`Self::background`] is set.
    timer: RefCell<Option<Retained<NSTimer>>>,
    /// Samples the graphs' counters; set only while the window cannot be seen.
    background: RefCell<Option<Sampler>>,
    /// Time the history graphs have recorded so far.
    timeline: Cell<Timeline>,
    /// Whether what was ticked in the clean-up sheet is being quit.
    cleaning_up: Cell<bool>,
    /// The app that is quitting to be opened again, if any.
    pending_reopen: RefCell<Option<reopen::Pending>>,
    abandoned_item: RefCell<Option<Retained<NSToolbarItem>>>,
    abandoned_button: RefCell<Option<Retained<NSButton>>>,
    /// True while the view's columns are being replaced, so delegate
    /// callbacks and notifications of the change do not persist half a view.
    syncing_view: Cell<bool>,
    /// The information sheet attached to the window, if open.
    info: RefCell<Option<info::Sheet>>,
    /// The menu bar item, while the user has it on.
    menu_bar: RefCell<Option<Retained<MenuBar>>>,
    /// Whether the window was closed and the menu bar item keeps the app
    /// running. AppKit does not tell it apart from a minimised or hidden one.
    closed: Cell<bool>,
    /// The app picked in the menu of that item while the window was out of
    /// sight, until its rows are in the order of new figures.
    to_reveal: Cell<Option<GroupId>>,
    /// Counters for the `MONIRUST_DEBUG` log: samples taken, and outline
    /// steps and rewritten rows in the last refresh.
    samples: Cell<u64>,
    steps: Cell<usize>,
    rewritten: Cell<usize>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `Controller`
    // does not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct Controller;

    /// Actions, reached through the responder chain or as explicit targets.
    impl Controller {
        #[unsafe(method(tick:))]
        fn tick(&self, _sender: Option<&AnyObject>) {
            // The regular timer: this is the only refresh that adds a point
            // to the history graphs.
            if self.sampling() {
                self.refresh_from_timer();
            }
        }

        #[unsafe(method(hiddenTick:))]
        fn hidden_tick(&self, _sender: Option<&AnyObject>) {
            // A safety net: should no notification have said that the window
            // can be seen again, it does not stay frozen past this tick.
            if self.window_visible() {
                self.resume_sampling();
            } else {
                self.record_hidden();
            }
        }

        #[unsafe(method(refreshDelayed:))]
        fn refresh_delayed(&self, _sender: Option<&AnyObject>) {
            // Out-of-cadence refresh (after resume, a view switch or quitting
            // a process): updates figures without adding graph history, and
            // does nothing if the window was hidden in the meantime.
            if self.sampling() {
                self.refresh();
                // This order is by CPUs just measured, not by none.
                if let Some(id) = self.ivars().to_reveal.take() {
                    outline::reveal(self, Row::Group(id));
                }
            }
        }

        #[unsafe(method(search:))]
        fn search(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|sender| sender.downcast_ref::<NSSearchField>())
            else {
                return;
            };
            self.apply_search(&field.stringValue().to_string());
        }

        #[unsafe(method(focusSearch:))]
        fn focus_search(&self, _sender: Option<&AnyObject>) {
            if self.is_closed() {
                self.bring_back();
            }
            if let (Some(ui), Some(search)) = (self.ivars().ui.get(), self.ivars().search.get()) {
                ui.window.makeFirstResponder(Some(search));
            }
        }

        #[unsafe(method(quitProcess:))]
        fn quit_process(&self, _sender: Option<&AnyObject>) {
            quit::confirm(self);
        }

        #[unsafe(method(quitAndReopen:))]
        fn quit_and_reopen(&self, _sender: Option<&AnyObject>) {
            reopen::confirm(self);
        }

        #[unsafe(method(stopContainers:))]
        fn stop_containers(&self, _sender: Option<&AnyObject>) {
            containers::confirm(self);
        }

        #[unsafe(method(checkReopen:))]
        fn check_reopen(&self, _sender: Option<&AnyObject>) {
            reopen::check(self);
        }

        #[unsafe(method(selectView:))]
        fn select_view(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else {
                return;
            };
            let index = if let Some(control) = sender.downcast_ref::<NSSegmentedControl>() {
                control.selectedSegment()
            } else if let Some(item) = sender.downcast_ref::<NSMenuItem>() {
                item.tag()
            } else if let Some(item) = sender.downcast_ref::<NSToolbarItem>() {
                item.tag()
            } else {
                return;
            };
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            if index < views::VIEWS.len() {
                self.set_view(index);
            }
        }

        #[unsafe(method(toggleHideMacOS:))]
        fn toggle_hide_macos(&self, _sender: Option<&AnyObject>) {
            self.toggle_hidden(|hidden| hidden.macos = !hidden.macos);
        }

        #[unsafe(method(toggleHideApple:))]
        fn toggle_hide_apple(&self, _sender: Option<&AnyObject>) {
            self.toggle_hidden(|hidden| hidden.apple = !hidden.apple);
        }

        #[unsafe(method(toggleMenuBarItem:))]
        fn toggle_menu_bar_item(&self, _sender: Option<&AnyObject>) {
            let on = !self.keeps_running();
            prefs::save_shows_menu_bar(&NSUserDefaults::standardUserDefaults(), on);
            self.set_menu_bar(on, true);
        }

        #[unsafe(method(searchWeb:))]
        fn search_web(&self, _sender: Option<&AnyObject>) {
            web::open_target(self);
        }

        #[unsafe(method(cleanUp:))]
        fn clean_up(&self, _sender: Option<&AnyObject>) {
            clean_up::open(self);
        }

        #[unsafe(method(toggleNeverAbandoned:))]
        fn toggle_never_abandoned(&self, _sender: Option<&AnyObject>) {
            let Some(pid) = self.target_row().and_then(Row::pid) else {
                return;
            };
            let keys = {
                let mut guard = self.ivars().state.borrow_mut();
                if guard.monitor.toggle_ignored(pid).is_none() {
                    return;
                }
                guard.monitor.ignored_keys()
            };
            ignored::save(&NSUserDefaults::standardUserDefaults(), &keys);
            self.refresh();
        }

        #[unsafe(method(showQuitFailure:))]
        fn show_quit_failure(&self, message: &NSString) {
            quit::show_failure(self, message);
        }

        #[unsafe(method(getInfo:))]
        fn get_info(&self, sender: Option<&AnyObject>) {
            let from_outline = sender
                .and_then(|sender| sender.downcast_ref::<NSOutlineView>())
                .is_some();
            if from_outline {
                info::open_double_click(self);
            } else {
                info::open_selected(self);
            }
        }

        #[unsafe(method(getInfoClicked:))]
        fn get_info_clicked(&self, _sender: Option<&AnyObject>) {
            info::open_clicked(self);
        }

        #[unsafe(method(showInFinder:))]
        fn show_in_finder(&self, _sender: Option<&AnyObject>) {
            info::show_in_finder(self);
        }

        #[unsafe(method(copyInfo:))]
        fn copy_info(&self, _sender: Option<&AnyObject>) {
            info::copy(self);
        }

        #[unsafe(method(searchWebFromInfo:))]
        fn search_web_from_info(&self, _sender: Option<&AnyObject>) {
            info::search_web(self);
        }

        #[unsafe(method(quitFromInfo:))]
        fn quit_from_info(&self, _sender: Option<&AnyObject>) {
            info::quit(self);
        }

        #[unsafe(method(closeInfo:))]
        fn close_info(&self, _sender: Option<&AnyObject>) {
            info::close(self);
        }

        #[unsafe(method(whatsNew:))]
        fn whats_new(&self, _sender: Option<&AnyObject>) {
            whats_new::show(self);
        }

        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, _sender: Option<&AnyObject>) {
            updater::check_manually(self);
        }

        #[unsafe(method(toggleAutomaticUpdates:))]
        fn toggle_automatic_updates(&self, sender: Option<&AnyObject>) {
            updater::toggle_automatic(sender);
        }

        #[unsafe(method(chooseLanguage:))]
        fn choose_language(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|sender| sender.downcast_ref::<NSMenuItem>()) {
                lang::choose(self, item.tag());
            }
        }

        #[unsafe(method(showUpdate:))]
        fn show_update(&self, _sender: Option<&AnyObject>) {
            updater::show_available(self);
        }
    }

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSApplicationDelegate for Controller {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            // Read before building the window, which can save its frame on a
            // first install too.
            let previous_install = whats_new::previous_install();
            let mtm = self.mtm();
            prefs::migrate_legacy_columns();
            let index = prefs::selected_view();
            self.build_window(index, true);
            // Show the window before the first refresh, so any source that
            // exists only while the window is visible sees it as visible.
            let ui = self.ui();
            ui.window.makeKeyAndOrderFront(None);
            self.refresh();
            self.start_timer();
            let needs = views::VIEWS[index].needs();
            if needs.system_disk || needs.energy || needs.gpu {
                // The first machine disk, energy or GPU sample only sets the
                // baseline; take a fresh interval shortly after so rates
                // appear at once.
                self.refresh_after(RESUME_DELAY);
            }
            NSApplication::sharedApplication(mtm).activate();
            if prefs::shows_menu_bar(&NSUserDefaults::standardUserDefaults()) {
                self.set_menu_bar(true, true);
            }
            whats_new::show_on_update(self, previous_install);
            updater::check_at_launch(self);
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            !self.keeps_running()
        }

        /// The Dock icon was clicked, or the app opened again.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            let closed = self.is_closed();
            if closed {
                self.bring_back();
            }
            !closed
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn supports_secure_restorable_state(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if containers::may_quit(self) {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            self.ivars().state.borrow_mut().monitor.stop_network();
            self.persist_columns();
            self.updater().shutdown();
        }

        #[unsafe(method(applicationDidHide:))]
        fn did_hide(&self, _notification: &NSNotification) {
            self.pause_sampling();
        }

        #[unsafe(method(applicationDidUnhide:))]
        fn did_unhide(&self, _notification: &NSNotification) {
            self.resume_sampling();
        }
    }

    unsafe impl NSWindowDelegate for Controller {
        // Without the menu bar item closing the window quits, and by then
        // there is none to ask in. With it the window comes back, but not in
        // the middle of what a sheet is asking.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            if self.keeps_running() {
                sender.attachedSheet().is_none()
            } else {
                containers::may_quit(self)
            }
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            if self.keeps_running() {
                self.ivars().closed.set(true);
                self.pause_sampling();
            }
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn occlusion_changed(&self, _notification: &NSNotification) {
            if self.window_visible() {
                self.resume_sampling();
            } else {
                self.pause_sampling();
            }
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            if let Some(ui) = self.ivars().ui.get() {
                window::layout_summary(ui);
            }
        }

        #[unsafe(method(windowDidMiniaturize:))]
        fn window_did_miniaturize(&self, _notification: &NSNotification) {
            self.pause_sampling();
        }

        #[unsafe(method(windowDidDeminiaturize:))]
        fn window_did_deminiaturize(&self, _notification: &NSNotification) {
            self.resume_sampling();
        }

        #[unsafe(method(windowDidEndLiveResize:))]
        fn did_end_live_resize(&self, _notification: &NSNotification) {
            self.persist_columns();
        }
    }

    unsafe impl NSOutlineViewDataSource for Controller {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(
            &self,
            _outline: &NSOutlineView,
            item: Option<&AnyObject>,
        ) -> NSInteger {
            outline::number_of_children(self, item) as NSInteger
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            _outline: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<NSNumber> {
            outline::child(self, index as usize, item)
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_expandable(&self, _outline: &NSOutlineView, item: &AnyObject) -> bool {
            Row::from_item(item).is_some_and(Row::opens)
        }

        #[unsafe(method(outlineView:sortDescriptorsDidChange:))]
        fn sort_changed(&self, outline: &NSOutlineView, _old: &NSArray<NSSortDescriptor>) {
            if self.ivars().syncing_view.get() {
                return;
            }
            let Some(descriptor) = outline.sortDescriptors().firstObject() else {
                return;
            };
            let Some(col) = descriptor.key().and_then(|key| Col::from_identifier(&key)) else {
                return;
            };
            let sort = Sort {
                column: col.sort_column(),
                ascending: descriptor.ascending(),
            };
            {
                let mut state = self.ivars().state.borrow_mut();
                state.sort = sort;
                let key = state.view().key;
                prefs::save_sort(key, sort);
            }
            autoreleasepool(|_| {
                self.sync_rows();
                self.update_cells();
            });
        }
    }

    unsafe impl NSControlTextEditingDelegate for Controller {}

    unsafe impl NSOutlineViewDelegate for Controller {
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn view_for(
            &self,
            outline: &NSOutlineView,
            column: Option<&NSTableColumn>,
            item: &AnyObject,
        ) -> Option<Retained<NSView>> {
            self.cell_view(outline, column, item)
        }

        #[unsafe(method(outlineViewItemDidExpand:))]
        fn item_did_expand(&self, notification: &NSNotification) {
            if let Some(row) = outline::row_of(notification) {
                outline::did_expand(self, row);
                containers::did_expand(self, row);
            }
        }

        #[unsafe(method(outlineViewItemDidCollapse:))]
        fn item_did_collapse(&self, notification: &NSNotification) {
            if let Some(row) = outline::row_of(notification) {
                outline::did_collapse(self, row);
            }
        }

        #[unsafe(method(outlineViewColumnDidResize:))]
        fn column_did_resize(&self, _notification: &NSNotification) {
            // During a live window resize the Name column absorbs every frame,
            // so wait for `windowDidEndLiveResize:` to save its final width.
            if !self.window_in_live_resize() {
                self.persist_columns();
            }
        }

        #[unsafe(method(outlineViewColumnDidMove:))]
        fn column_did_move(&self, _notification: &NSNotification) {
            if !self.window_in_live_resize() {
                self.persist_columns();
            }
        }
    }

    unsafe impl NSToolbarDelegate for Controller {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(
            &self,
            _toolbar: &NSToolbar,
            identifier: &NSString,
            _will_insert: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            let mtm = self.mtm();
            if identifier.isEqualToString(ns_string!("quit")) {
                let item =
                    NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), identifier);
                item.setLabel(&ns(texts::QUIT));
                item.setPaletteLabel(&ns(texts::QUIT_PROCESS));
                item.setToolTip(Some(&ns(texts::QUIT_TOOLTIP)));
                item.setImage(
                    NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        ns_string!("xmark.octagon"),
                        Some(&ns(texts::QUIT_PROCESS)),
                    )
                    .as_deref(),
                );
                item.setBordered(true);
                // SAFETY: `quitProcess:` takes a sender, as actions do.
                unsafe {
                    item.setTarget(Some(self));
                    item.setAction(Some(sel!(quitProcess:)));
                }
                Some(item)
            } else if identifier.isEqualToString(ns_string!("quitAbandoned")) {
                let count = {
                    let state = self.state();
                    state.monitor.abandoned_count(state.hidden)
                };
                let item =
                    NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), identifier);
                item.setLabel(&ns(texts::clean_up_label(count)));
                item.setPaletteLabel(&ns(texts::CLEAN_UP));
                item.setToolTip(Some(&NSString::from_str(&texts::clean_up_tooltip(count))));
                let button = self.make_abandoned_button(count);
                item.setView(Some(&button));
                item.setEnabled(!self.is_cleaning_up());
                *self.ivars().abandoned_button.borrow_mut() = Some(button);
                *self.ivars().abandoned_item.borrow_mut() = Some(item.clone());
                Some(item)
            } else if identifier.isEqualToString(ns_string!("views")) {
                let titles: Vec<Retained<NSString>> =
                    views::VIEWS.iter().map(|view| ns(view.title)).collect();
                let titles = NSArray::from_retained_slice(&titles);
                // SAFETY: `selectView:` takes the segmented control as its sender.
                let control = unsafe {
                    NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                        &titles,
                        NSSegmentSwitchTracking::SelectOne,
                        Some(self),
                        Some(sel!(selectView:)),
                        mtm,
                    )
                };
                control.setSelectedSegment(self.state().view_index as NSInteger);
                window::fit_segments(&control);
                control.setToolTip(Some(&ns(texts::SWITCH_VIEW)));
                control.setAccessibilityLabel(Some(&ns(texts::VIEW)));
                let item =
                    NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), identifier);
                item.setLabel(&ns(texts::VIEW));
                item.setPaletteLabel(&ns(texts::VIEW));
                item.setToolTip(Some(&ns(texts::SWITCH_VIEW)));
                item.setView(Some(&control));
                // A plain toolbar item has one menu form for the overflow
                // menu: a View submenu whose entries carry each view index,
                // so `selectView:` and menu validation work as in the View
                // menu.
                let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(texts::VIEW));
                for (index, view) in views::VIEWS.iter().enumerate() {
                    let menu_item = filter_menu_item(mtm, view.title, sel!(selectView:));
                    menu_item.setTag(index as NSInteger);
                    // SAFETY: the controller outlives the menu item.
                    unsafe { menu_item.setTarget(Some(self)) };
                    submenu.addItem(&menu_item);
                }
                let menu_form = NSMenuItem::new(mtm);
                menu_form.setTitle(&ns(texts::VIEW));
                menu_form.setSubmenu(Some(&submenu));
                item.setMenuFormRepresentation(Some(&menu_form));
                let _ = self.ivars().views.set(control);
                Some(item)
            } else if identifier.isEqualToString(ns_string!("update")) {
                Some(updater::toolbar_item(self, mtm))
            } else if identifier.isEqualToString(ns_string!("search")) {
                let item = NSSearchToolbarItem::initWithItemIdentifier(
                    NSSearchToolbarItem::alloc(mtm),
                    identifier,
                );
                item.setPreferredWidthForSearchField(SEARCH_WIDTH);
                let field = item.searchField();
                // The item's preferred width is only a hint: the toolbar
                // stretches the field to the room it is given. A constraint
                // keeps it compact however wide the window gets.
                field
                    .widthAnchor()
                    .constraintEqualToConstant(SEARCH_WIDTH)
                    .setActive(true);
                field.setPlaceholderString(Some(&ns(texts::SEARCH)));
                // SAFETY: `search:` takes the field as its sender.
                unsafe {
                    field.setTarget(Some(self));
                    field.setAction(Some(sel!(search:)));
                }
                let _ = self.ivars().search.set(field);
                Some(Retained::into_super(item))
            } else if identifier.isEqualToString(ns_string!("filter")) {
                let menu_item = NSMenuToolbarItem::initWithItemIdentifier(
                    NSMenuToolbarItem::alloc(mtm),
                    identifier,
                );
                let menu = NSMenu::new(mtm);
                let hide_macos = filter_menu_item(mtm, texts::HIDE_MACOS, sel!(toggleHideMacOS:));
                let hide_apple = filter_menu_item(mtm, texts::HIDE_APPLE, sel!(toggleHideApple:));
                // SAFETY: the controller outlives the toolbar item.
                unsafe {
                    hide_macos.setTarget(Some(self));
                    hide_apple.setTarget(Some(self));
                }
                menu.addItem(&hide_macos);
                menu.addItem(&hide_apple);
                menu_item.setMenu(&menu);
                let item: Retained<NSToolbarItem> = Retained::into_super(menu_item);
                item.setLabel(&ns(texts::FILTER));
                item.setPaletteLabel(&ns(texts::FILTER));
                item.setBordered(true);
                self.configure_filter_item(&item);
                let _ = self.ivars().filter_item.set(item.clone());
                Some(item)
            } else {
                None
            }
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSString>> {
            default_toolbar_items()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSString>> {
            allowed_toolbar_items()
        }
    }

    unsafe impl NSMenuItemValidation for Controller {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            if item.action() == Some(sel!(toggleAutomaticUpdates:)) {
                item.setState(updater::automatic_menu_state());
            }
            match item.action() {
                Some(action) if action == sel!(selectView:) => {
                    let current = self.state().view_index as NSInteger;
                    item.setState(if item.tag() == current {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(action) if action == sel!(chooseLanguage:) => {
                    item.setState(lang::menu_state(item.tag()));
                    lang::can_choose(self)
                }
                Some(action) if action == sel!(toggleHideMacOS:) => {
                    let hidden = self.state().hidden.macos;
                    item.setState(if hidden {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(action) if action == sel!(toggleHideApple:) => {
                    let hidden = self.state().hidden.apple;
                    item.setState(if hidden {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(action) if action == sel!(toggleMenuBarItem:) => {
                    item.setState(if self.keeps_running() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(action) if action == sel!(getInfo:) => info::can_open_selected(self),
                Some(action) if action == sel!(getInfoClicked:) => info::can_open_clicked(self),
                Some(action) if action == sel!(quitProcess:) => quit::can_quit(self),
                Some(action) if action == sel!(quitAndReopen:) => reopen::can_reopen(self),
                Some(action) if action == sel!(stopContainers:) => containers::validate(self, item),
                Some(action) if action == sel!(searchWeb:) => {
                    let name = self.target_row().and_then(|row| web::row_name(self, row));
                    match name {
                        Some(name) => {
                            item.setTitle(&NSString::from_str(&web::title(&name)));
                            true
                        }
                        None => {
                            item.setTitle(&ns(texts::SEARCH_WEB));
                            false
                        }
                    }
                }
                Some(action) if action == sel!(cleanUp:) => clean_up::can_open(self),
                Some(action) if action == sel!(toggleNeverAbandoned:) => {
                    let state = self.target_row().and_then(Row::pid).and_then(|pid| {
                        let mut guard = self.ivars().state.borrow_mut();
                        guard.monitor.ignored_state(pid)
                    });
                    match state {
                        Some(ignored) => {
                            item.setState(if ignored {
                                NSControlStateValueOn
                            } else {
                                NSControlStateValueOff
                            });
                            item.setHidden(false);
                            true
                        }
                        None => {
                            item.setHidden(true);
                            false
                        }
                    }
                }
                Some(action) if action == sel!(whatsNew:) || action == sel!(checkForUpdates:) => {
                    self.ui().window.attachedSheet().is_none()
                }
                _ => true,
            }
        }
    }

    unsafe impl NSToolbarItemValidation for Controller {
        #[unsafe(method(validateToolbarItem:))]
        fn validate_toolbar_item(&self, item: &NSToolbarItem) -> bool {
            match item.action() {
                Some(action) if action == sel!(quitProcess:) => quit::can_quit(self),
                Some(action) if action == sel!(cleanUp:) => clean_up::can_open(self),
                _ => true,
            }
        }
    }
);

impl Controller {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            state: RefCell::new(State::new()),
            tree: RefCell::default(),
            ui: OnceCell::new(),
            search: OnceCell::new(),
            filter_item: OnceCell::new(),
            views: OnceCell::new(),
            updater: updater::Runtime::new(),
            containers: containers::Runtime::default(),
            timer: RefCell::new(None),
            background: RefCell::new(None),
            timeline: Cell::new(Timeline::default()),
            cleaning_up: Cell::new(false),
            pending_reopen: RefCell::new(None),
            abandoned_item: RefCell::new(None),
            abandoned_button: RefCell::new(None),
            syncing_view: Cell::new(false),
            info: RefCell::new(None),
            menu_bar: RefCell::new(None),
            closed: Cell::new(false),
            to_reveal: Cell::new(None),
            samples: Cell::new(0),
            steps: Cell::new(0),
            rewritten: Cell::new(0),
        });
        // SAFETY: NSObject's `init` has this signature.
        unsafe { msg_send![super(this), init] }
    }

    /// Builds the window on the view at `index`, without showing it.
    /// `remember_frame` is for [`window::build`]; the tests leave nothing
    /// behind.
    pub fn build_window(&self, index: usize, remember_frame: bool) {
        let view = &views::VIEWS[index];
        let sort = prefs::load_sort(view);
        {
            let mut state = self.ivars().state.borrow_mut();
            state.view_index = index;
            state.sort = sort;
            state.reset_summary();
        }
        let ui = window::build(self, view, sort, remember_frame, self.mtm());
        let _ = self.ivars().ui.set(ui);
    }

    pub fn ui(&self) -> &Ui {
        self.ivars().ui.get().expect("window is built at launch")
    }

    pub fn state(&self) -> std::cell::Ref<'_, State> {
        self.ivars().state.borrow()
    }

    pub fn updater(&self) -> &updater::Runtime {
        &self.ivars().updater
    }

    pub(super) fn containers(&self) -> &containers::Runtime {
        &self.ivars().containers
    }

    /// Whether containers are on show: their row is open in a window that can
    /// be seen.
    pub(super) fn shows_containers(&self) -> bool {
        let machine = self.state().machine;
        let open = machine.is_some_and(|machine| {
            let row = Row::Group(machine.group);
            self.ivars().tree.borrow().shows_open(row)
        });
        containers::on_show(self.sampling(), self.window_visible(), open)
    }

    /// Whether the user has their row open, also while a search hides it.
    pub(super) fn has_containers_open(&self) -> bool {
        let machine = self.state().machine;
        machine.is_some_and(|machine| {
            let row = Row::Group(machine.group);
            self.ivars().tree.borrow().is_open(row)
        })
    }

    /// Whether the current view shows a figure that containers have.
    pub(super) fn shows_container_figures(&self) -> bool {
        let needs = self.state().view().needs();
        needs.cpu || needs.memory
    }

    pub(super) fn update_containers(&self, update: impl FnOnce(&mut Tracker)) {
        update(&mut self.ivars().state.borrow_mut().containers);
    }

    /// Brings the table in line after a reading of the containers. `opened`
    /// says whether their rows are new.
    pub(super) fn show_containers(&self, opened: bool) {
        self.sync_rows();
        if opened && self.state().is_searching() {
            self.expand_search_matches();
        }
        self.update_cells();
        info::update(self);
    }

    /// Locale decimal separator used for figures.
    pub(super) fn decimal(&self) -> char {
        self.ivars().state.borrow().decimal
    }

    /// Runs `f` on the information sheet slot, if any.
    pub(super) fn info_mut<R>(&self, f: impl FnOnce(&mut Option<info::Sheet>) -> R) -> R {
        f(&mut self.ivars().info.borrow_mut())
    }

    /// The right-click menu of the table.
    pub fn context_menu(&self, mtm: MainThreadMarker) -> Retained<NSMenu> {
        let menu = NSMenu::new(mtm);
        // SAFETY: `getInfoClicked:` takes a sender, as actions do.
        let get_info = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::GET_INFO),
                Some(sel!(getInfoClicked:)),
                ns_string!(""),
            )
        };
        // SAFETY: `searchWeb:` takes a sender, as actions do.
        let search = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::SEARCH_WEB),
                Some(sel!(searchWeb:)),
                ns_string!(""),
            )
        };
        // SAFETY: the controller outlives the menu.
        unsafe {
            get_info.setTarget(Some(self));
            search.setTarget(Some(self));
        }
        menu.addItem(&get_info);
        menu.addItem(&search);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        // SAFETY: `quitProcess:` takes a sender, as actions do.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::QUIT_PROCESS_MENU),
                Some(sel!(quitProcess:)),
                ns_string!(""),
            )
        };
        // SAFETY: the controller outlives the menu.
        unsafe { item.setTarget(Some(self)) };
        menu.addItem(&item);
        // SAFETY: `quitAndReopen:` takes a sender, as actions do.
        let reopen = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::QUIT_AND_REOPEN_MENU),
                Some(sel!(quitAndReopen:)),
                ns_string!(""),
            )
        };
        // SAFETY: as above.
        unsafe { reopen.setTarget(Some(self)) };
        menu.addItem(&reopen);
        // SAFETY: `stopContainers:` takes a sender, as actions do.
        let stop = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::STOP_CONTAINERS_MENU),
                Some(sel!(stopContainers:)),
                ns_string!(""),
            )
        };
        // SAFETY: as above.
        unsafe { stop.setTarget(Some(self)) };
        menu.addItem(&stop);
        let never = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(texts::NEVER_ABANDONED),
                Some(sel!(toggleNeverAbandoned:)),
                ns_string!(""),
            )
        };
        // SAFETY: as above.
        unsafe { never.setTarget(Some(self)) };
        menu.addItem(&never);
        menu
    }

    pub(super) fn pending_reopen(&self) -> &RefCell<Option<reopen::Pending>> {
        &self.ivars().pending_reopen
    }

    pub(super) fn is_cleaning_up(&self) -> bool {
        self.ivars().cleaning_up.get()
    }

    pub(super) fn set_cleaning_up(&self, cleaning_up: bool) {
        self.ivars().cleaning_up.set(cleaning_up);
        self.update_abandoned_toolbar();
    }

    /// Samples and brings the window up to date without adding graph
    /// history (used on launch, resume, hide toggles, view switches and
    /// delayed refreshes).
    pub fn refresh(&self) {
        self.refresh_sample(false, false);
    }

    /// Samples from the regular timer and appends one point to each graph.
    pub fn refresh_from_timer(&self) {
        self.refresh_sample(true, false);
    }

    /// Samples at once for a change in what is shown: a view switch or an
    /// opened information sheet. When the last sample is younger than half
    /// the refresh interval, measuring new rates over a few milliseconds would
    /// make % CPU and the machine CPU shares jump, so they keep their previous
    /// values and the next timer sample measures a full interval. A full
    /// sample restarts the timer so the next tick measures a whole interval
    /// instead of what is left of it. It only samples and refreshes the UI;
    /// it does not append history.
    pub(super) fn refresh_for_display_change(&self) {
        if !self.sampling() {
            // Becoming visible refreshes everything.
            return;
        }
        let keep_rates = self
            .state()
            .monitor
            .since_last_sample_ns()
            .is_some_and(|age| age < MIN_RATE_INTERVAL_NS);
        self.refresh_sample(false, keep_rates);
        if !keep_rates {
            self.stop_timer();
            self.start_timer();
        }
    }

    /// Figures to sample: the current view's, plus what an open information
    /// sheet still shows live (none after it shows an exit).
    fn refresh_needs(&self) -> Needs {
        let needs = self.state().view().needs();
        let sheet = self
            .ivars()
            .info
            .borrow()
            .as_ref()
            .and_then(info::Sheet::live_needs);
        sheet.map_or(needs, |sheet_needs| needs.union(sheet_needs))
    }

    fn refresh_sample(&self, record_history: bool, keep_rates: bool) {
        autoreleasepool(|_| {
            let started = std::time::Instant::now();
            self.ivars().steps.set(0);
            self.ivars().rewritten.set(0);
            let needs = self.refresh_needs();
            {
                let mut state = self.ivars().state.borrow_mut();
                if keep_rates {
                    state.monitor.refresh_keeping_rates(needs);
                } else {
                    state.monitor.refresh(needs);
                }
                state.machine = engine::machine(&state.monitor);
            }
            let sampled = started.elapsed();
            self.update_containers(Tracker::show_kept);
            self.sync_rows();
            self.update_cells();
            self.update_summary(record_history);
            self.update_abandoned_toolbar();
            info::update(self);
            containers::refresh(self);
            if let Some(menu_bar) = self.menu_bar() {
                menu_bar.window_sampled(self);
            }
            self.ivars().state.borrow_mut().prune();
            let state = self.state();
            self.ivars()
                .tree
                .borrow_mut()
                // Open or not, that row comes back as it was left.
                .prune(|row| row == Row::Extensions || state.exists(row));
            drop(state);
            let samples = self.ivars().samples.get() + 1;
            self.ivars().samples.set(samples);
            if std::env::var_os("MONIRUST_DEBUG").is_some() {
                let state = self.state();
                eprintln!(
                    "sample {samples}: {} processes, {} groups, {} row steps, {} rows rewritten, \
                     sampled in {sampled:?}, total {:?}",
                    state.monitor.process_count(),
                    state.monitor.group_count(),
                    self.ivars().steps.get(),
                    self.ivars().rewritten.get(),
                    started.elapsed()
                );
            }
        });
    }

    fn make_abandoned_button(&self, count: usize) -> Retained<NSButton> {
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("xmark.octagon.fill"),
            Some(&ns(texts::CLEAN_UP)),
        )
        .expect("SF Symbol xmark.octagon.fill");
        image.setSize(NSSize::new(16.0, 16.0));
        let button = unsafe {
            NSButton::buttonWithTitle_image_target_action(
                &NSString::from_str(&count.to_string()),
                &image,
                Some(self),
                Some(sel!(cleanUp:)),
                self.mtm(),
            )
        };
        button.setBezelStyle(NSBezelStyle::Toolbar);
        button.setImagePosition(NSCellImagePosition::ImageLeading);
        let size = NSFont::systemFontSize();
        // SAFETY: reading an AppKit constant.
        let weight = unsafe { NSFontWeightRegular };
        button.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
            size, weight,
        )));
        button.setToolTip(Some(&NSString::from_str(&texts::clean_up_tooltip(count))));
        button.setEnabled(!self.is_cleaning_up());
        button.sizeToFit();
        button
    }

    fn update_abandoned_toolbar(&self) {
        let count = {
            let state = self.state();
            state.monitor.abandoned_count(state.hidden)
        };
        let Some(toolbar) = self.ui().window.toolbar() else {
            return;
        };
        let pending = self.is_cleaning_up();
        let present = self.ivars().abandoned_item.borrow().is_some();
        if count == 0 {
            if present {
                toolbar.removeItemWithItemIdentifier(ns_string!("quitAbandoned"));
                self.ivars().abandoned_item.borrow_mut().take();
                self.ivars().abandoned_button.borrow_mut().take();
            }
            return;
        }
        if !present {
            // SAFETY: reading an AppKit constant.
            let space = unsafe { NSToolbarFlexibleSpaceItemIdentifier };
            let identifiers = toolbar.itemIdentifiers();
            let mut index = None;
            for position in 0..identifiers.count() {
                let identifier = identifiers.objectAtIndex(position);
                if identifier.isEqualToString(space) {
                    index = Some(position);
                    break;
                }
            }
            toolbar.insertItemWithItemIdentifier_atIndex(
                ns_string!("quitAbandoned"),
                index.unwrap_or_default() as NSInteger,
            );
            return;
        }
        let tooltip = NSString::from_str(&texts::clean_up_tooltip(count));
        if let Some(button) = self.ivars().abandoned_button.borrow().as_ref().cloned() {
            button.setTitle(&NSString::from_str(&count.to_string()));
            button.setToolTip(Some(&tooltip));
            button.setEnabled(!pending);
            button.sizeToFit();
        }
        if let Some(item) = self.ivars().abandoned_item.borrow().as_ref().cloned() {
            item.setLabel(&ns(texts::clean_up_label(count)));
            item.setToolTip(Some(&tooltip));
            item.setEnabled(!pending);
        }
    }

    /// Refreshes again shortly, e.g. after quitting a process.
    pub fn refresh_soon(&self) {
        self.refresh_after(0.5);
    }

    fn refresh_after(&self, seconds: f64) {
        // SAFETY: `refreshDelayed:` takes one object argument.
        unsafe { self.performSelector_withObject_afterDelay(sel!(refreshDelayed:), None, seconds) };
    }

    pub fn start_timer(&self) {
        // Lets macOS batch our wake-ups with others to save energy.
        self.schedule(INTERVAL, INTERVAL / 10.0, sel!(tick:));
    }

    /// Whether the window is being sampled in full, as opposed to only its
    /// graphs' counters while it cannot be seen.
    fn sampling(&self) -> bool {
        self.ivars().timer.borrow().is_some() && self.ivars().background.borrow().is_none()
    }

    /// Starts the timer, unless one is already running.
    fn schedule(&self, interval: f64, tolerance: f64, action: Sel) {
        let mut timer = self.ivars().timer.borrow_mut();
        if timer.is_some() {
            return;
        }
        // SAFETY: `tick:` and `hiddenTick:` take the timer as their only
        // argument.
        let new = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                interval, self, action, None, true,
            )
        };
        new.setTolerance(tolerance);
        // SAFETY: the common modes keep refreshing during scrolls and menus.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&new, NSRunLoopCommonModes) };
        *timer = Some(new);
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.ivars().timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    fn window_visible(&self) -> bool {
        self.ivars().ui.get().is_some_and(|ui| {
            ui.window
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
        })
    }

    /// Flips one visibility option, remembers it and brings the table and
    /// summary in line. While the window cannot be seen only the option and
    /// its default are stored; becoming visible again re-syncs the window.
    fn toggle_hidden(&self, flip: impl FnOnce(&mut Hidden)) {
        let hidden = {
            let mut state = self.ivars().state.borrow_mut();
            flip(&mut state.hidden);
            state.hidden
        };
        let defaults = NSUserDefaults::standardUserDefaults();
        defaults.setBool_forKey(hidden.macos, &NSString::from_str(HIDE_MACOS_KEY));
        defaults.setBool_forKey(hidden.apple, &NSString::from_str(HIDE_APPLE_KEY));
        if !self.window_visible() {
            return;
        }
        autoreleasepool(|_| {
            self.sync_rows();
            self.expand_search_matches();
            self.update_cells();
            self.update_summary(false);
            self.update_filter_item();
            self.update_abandoned_toolbar();
            info::update(self);
        });
    }

    /// Shows on the toolbar's filter control whether an option hides rows.
    fn update_filter_item(&self) {
        if let Some(item) = self.ivars().filter_item.get() {
            self.configure_filter_item(item);
        }
    }

    fn configure_filter_item(&self, item: &NSToolbarItem) {
        let hidden = self.ivars().state.borrow().hidden;
        let (symbol, description, tip) = match (hidden.macos, hidden.apple) {
            (false, false) => (
                "line.horizontal.3.decrease.circle",
                texts::FILTER,
                texts::FILTER_OFF,
            ),
            (true, false) => (
                "line.horizontal.3.decrease.circle.fill",
                texts::FILTER_MACOS,
                texts::FILTER_MACOS,
            ),
            (false, true) => (
                "line.horizontal.3.decrease.circle.fill",
                texts::FILTER_APPLE,
                texts::FILTER_APPLE,
            ),
            (true, true) => (
                "line.horizontal.3.decrease.circle.fill",
                texts::FILTER_BOTH,
                texts::FILTER_BOTH,
            ),
        };
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(&ns(description)),
        );
        item.setImage(image.as_deref());
        item.setToolTip(Some(&ns(tip)));
    }

    /// Stops sampling the window and leaves only its graphs' counters being
    /// read, on a slow timer. Hiding, minimising and covering can each report
    /// the same pause; only the first one counts.
    pub fn pause_sampling(&self) {
        if self.ivars().background.borrow().is_some() || self.ivars().ui.get().is_none() {
            return;
        }
        self.stop_timer();
        self.ivars().state.borrow_mut().pause();
        self.start_hidden_sampling();
    }

    /// Reads the current view's graph counters from now on.
    fn start_hidden_sampling(&self) {
        let needs = self.state().view().graph_needs();
        *self.ivars().background.borrow_mut() = Some(Sampler::new(needs));
        self.schedule(HIDDEN_INTERVAL, HIDDEN_TOLERANCE, sel!(hiddenTick:));
    }

    /// Records one hidden sample in the graphs' histories, without drawing.
    fn record_hidden(&self) {
        let started = std::time::Instant::now();
        let Some(summary) = self
            .ivars()
            .background
            .borrow_mut()
            .as_mut()
            .map(Sampler::sample)
        else {
            return;
        };
        self.record_history(&summary, None);
        if std::env::var_os("MONIRUST_DEBUG").is_some() {
            eprintln!("hidden sample in {:?}", started.elapsed());
        }
    }

    /// Adds `summary` to every graph of the view, over the time since the
    /// last recorded sample. A graph whose source is stale records a gap, so
    /// the graphs stay column-aligned. `monitor` has the apps of this same
    /// sample; without it, only the machine's counters were read.
    fn record_history(&self, summary: &Summary, monitor: Option<&Monitor>) {
        let mut timeline = self.ivars().timeline.get();
        let slots = timeline.advance(sys::clock());
        self.ivars().timeline.set(timeline);
        for (kind, graph) in &self.ui().summary.borrow().graphs {
            graph.record(slots, kind.reading(summary), || {
                monitor.map_or(Moment::Hidden, |monitor| {
                    Moment::Seen(Top::read(*kind, monitor))
                })
            });
        }
    }

    /// Starts sampling again after the window becomes visible (from being
    /// occluded, hidden or minimised). The graphs keep what they recorded
    /// meanwhile, brought up to now by one last hidden sample. Memory is
    /// current at once; CPU figures need two samples a short time apart, so
    /// the first is only a baseline.
    ///
    /// Unhidden or deminiaturised behind another window, it stays paused:
    /// uncovering it reports a change of occlusion, which comes back here.
    fn resume_sampling(&self) {
        if self.sampling() {
            return;
        }
        let Some(ui) = self.ivars().ui.get() else {
            return;
        };
        if !self.window_visible() {
            return;
        }
        self.update_filter_item();
        self.record_hidden();
        *self.ivars().background.borrow_mut() = None;
        self.stop_timer();
        window::show_graph_history(&ui.summary.borrow());
        self.ivars().state.borrow_mut().monitor.resume();
        self.refresh();
        let pending = self.ivars().state.borrow_mut().pending_outline.take();
        if let Some(saved) = pending {
            self.restore_outline(saved);
        }
        self.refresh_after(RESUME_DELAY);
        self.start_timer();
    }

    /// Whether the menu bar item is on, so that the app goes on without a
    /// window.
    pub fn keeps_running(&self) -> bool {
        self.ivars().menu_bar.borrow().is_some()
    }

    /// Puts the menu bar item on or takes it off. Without it and without a
    /// window the app would seem gone while it runs, so the window comes back.
    /// Only the tests do without the `icon`.
    pub fn set_menu_bar(&self, on: bool, icon: bool) {
        if on == self.keeps_running() {
            return;
        }
        if on {
            let menu_bar = MenuBar::new(self, icon);
            *self.ivars().menu_bar.borrow_mut() = Some(menu_bar);
            return;
        }
        // Dropped at the end: this can be an action of its own menu.
        let menu_bar = self.ivars().menu_bar.borrow_mut().take();
        if let Some(menu_bar) = &menu_bar {
            menu_bar.remove();
        }
        if self.is_closed() {
            self.bring_back();
        }
    }

    pub fn menu_bar(&self) -> Option<Retained<MenuBar>> {
        self.ivars().menu_bar.borrow().clone()
    }

    pub fn is_closed(&self) -> bool {
        self.ivars().closed.get()
    }

    /// Shows the window as it was left, wherever it is: closed, minimised,
    /// hidden or covered.
    pub fn bring_back(&self) {
        let app = NSApplication::sharedApplication(self.mtm());
        let window = &self.ui().window;
        self.ivars().closed.set(false);
        if app.isHidden() {
            app.unhide(None);
        }
        if window.isMiniaturized() {
            window.deminiaturize(None);
        }
        window.makeKeyAndOrderFront(None);
        app.activate();
        self.resume_sampling();
    }

    /// The window, to open a sheet on. A sheet needs it on screen, so one that
    /// was closed comes back, behind the app in use: what the sheet says can
    /// arrive long after it was asked for.
    pub fn sheet_window(&self) -> &NSWindow {
        let window = &self.ui().window;
        if self.ivars().closed.replace(false) {
            window.orderFront(None);
            self.resume_sampling();
        }
        window
    }

    /// Brings the window back with the row of an app selected, unless the app
    /// has quit. A search that leaves it out is cleared: every view has its
    /// row.
    pub fn show_app(&self, id: GroupId) {
        self.ivars().to_reveal.set((!self.sampling()).then_some(id));
        self.bring_back();
        let row = Row::Group(id);
        if !self.state().exists(row) {
            return;
        }
        self.sync_rows();
        // Left by a view switch out of sight: it has the selection of then.
        let pending = self.ivars().state.borrow_mut().pending_outline.take();
        if let Some(saved) = pending {
            self.restore_outline(saved);
        }
        if !outline::reveal(self, row) && self.state().is_searching() {
            if let Some(search) = self.ivars().search.get() {
                search.setStringValue(ns_string!(""));
            }
            self.apply_search("");
            outline::reveal(self, row);
        }
    }

    /// CPU for the menu of the menu bar item: that of the window's last
    /// sample, if its view measures it, or what `reader` measures by itself.
    /// The two never mix, so the window's baselines and graphs do not change.
    pub(super) fn menu_usage(&self, reader: &mut Reader) -> Option<Usage> {
        if self.window_measures_cpu() {
            *reader = Reader::default();
            let state = self.state();
            return Usage::of_sample(&state.monitor, state.hidden);
        }
        if !self.sampling() {
            self.ivars().state.borrow_mut().monitor.list_apps();
        }
        let state = self.state();
        reader.sample(&state.monitor, state.hidden)
    }

    /// Whether the window is being sampled with the figures of the menu.
    pub(super) fn window_measures_cpu(&self) -> bool {
        let needs = self.state().view().needs();
        self.sampling() && needs.cpu && needs.system_cpu
    }

    /// Memory for the same menu, read only if the window does not.
    pub(super) fn menu_memory(&self) -> Option<MemoryStats> {
        let state = self.state();
        if self.sampling() && state.view().needs().system_memory {
            Some(state.monitor.summary().memory)
        } else {
            sys::memory_stats()
        }
    }

    pub fn apply_search(&self, text: &str) {
        let open = self.has_containers_open();
        self.ivars().state.borrow_mut().search(text, open);
        autoreleasepool(|_| {
            self.sync_rows();
            self.expand_search_matches();
            self.update_cells();
        });
    }

    /// Brings the outline's rows in line with the monitor.
    fn sync_rows(&self) {
        let steps = outline::sync(self);
        self.ivars().steps.set(self.ivars().steps.get() + steps);
    }

    /// Rewrites the cells of loaded rows whose displayed values changed.
    fn update_cells(&self) {
        let outline = &self.ui().outline;
        let rows = RefCell::new(std::mem::take(&mut self.ivars().state.borrow_mut().rows));
        rows.borrow_mut().clear();
        let collect =
            block2::StackBlock::new(|_view: std::ptr::NonNull<NSTableRowView>, row: NSInteger| {
                if let Some(item) = outline.itemAtRow(row)
                    && let Some(kind) = Row::from_item(&item)
                {
                    rows.borrow_mut().push((row, kind));
                }
            });
        outline.enumerateAvailableRowViewsUsingBlock(&collect);
        let rows = rows.into_inner();

        let columns: Vec<(Col, NSInteger)> = {
            let state = self.state();
            state
                .view()
                .columns
                .iter()
                .map(|&column| {
                    let col = Col::for_column(column);
                    (col, outline.columnWithIdentifier(col.identifier()))
                })
                .collect()
        };
        for &(index, row) in &rows {
            let (before, now) = {
                let state = self.state();
                (state.shown.get(&row).copied(), state.shown(row))
            };
            if before == Some(now) {
                continue;
            }
            // A different process under the same pid: rewrite every column.
            let all = before.is_none_or(|before| before.identity != now.identity);
            // The name carries the abandoned mark and its tooltip, which
            // also follow the mark and the age shown in it.
            let name_changed = before.is_none_or(|before| {
                before.abandoned != now.abandoned
                    || before.abandoned_age != now.abandoned_age
                    || before.name != now.name
            });
            for &(col, column) in &columns {
                if column < 0 {
                    continue;
                }
                if !all {
                    match col {
                        Col::Pid => continue,
                        Col::Name if !name_changed => continue,
                        _ => {}
                    }
                }
                let Some(cell) = outline
                    .viewAtColumn_row_makeIfNecessary(column, index, false)
                    .and_then(|view| view.downcast::<NSTableCellView>().ok())
                else {
                    continue;
                };
                fill(&cell, col, row, &mut self.ivars().state.borrow_mut());
            }
            self.ivars().state.borrow_mut().shown.insert(row, now);
            self.ivars().rewritten.set(self.ivars().rewritten.get() + 1);
        }
        self.ivars().state.borrow_mut().rows = rows;
    }

    fn update_summary(&self, record_history: bool) {
        let mut guard = self.ivars().state.borrow_mut();
        let state = &mut *guard;
        let summary = *state.monitor.summary();
        let counts = Counts {
            processes: state.monitor.process_count(),
            apps: state.monitor.app_count(),
        };
        let hidden = state.monitor.hidden_counts(state.hidden);
        let decimal = state.decimal;
        let lines: Vec<(String, String)> = state
            .view()
            .panels
            .iter()
            .map(|panel| panel.lines(&summary, counts, hidden, decimal))
            .collect();
        let ui = self.ui();
        let bar = ui.summary.borrow();
        if state.summary_text.len() != bar.values.len() {
            state.reset_summary();
        }
        for (index, (labels, text)) in lines.iter().enumerate() {
            if state.summary_text[index] == *text && state.summary_labels[index] == *labels {
                continue;
            }
            bar.set_lines(index, labels, text);
            state.summary_text[index].clone_from(text);
            state.summary_labels[index].clone_from(labels);
        }
        // Only the regular timer adds to the history of the graphs.
        if record_history {
            self.record_history(&summary, Some(&state.monitor));
            window::show_graph_history(&bar);
        }
    }

    /// While searching, opens the rows shown only for some of what they hold.
    fn expand_search_matches(&self) {
        outline::expand_matches(self);
    }

    fn cell_view(
        &self,
        outline: &NSOutlineView,
        column: Option<&NSTableColumn>,
        item: &AnyObject,
    ) -> Option<Retained<NSView>> {
        let column = column?;
        let col = Col::from_identifier(&column.identifier())?;
        let row = Row::from_item(item)?;
        // SAFETY: the owner is only used for outlets of nib-based cells.
        let reused = unsafe { outline.makeViewWithIdentifier_owner(col.identifier(), None) };
        let cell = match reused.and_then(|view| view.downcast::<NSTableCellView>().ok()) {
            Some(cell) => cell,
            None => col.make_cell(column.width(), self.mtm()),
        };
        let mut state = self.ivars().state.borrow_mut();
        fill(&cell, col, row, &mut state);
        let shown = state.shown(row);
        state.shown.insert(row, shown);
        Some(Retained::into_super(cell))
    }

    /// Switches to the view at `index`: saves the current sort and column
    /// widths, applies the new view's columns and sort, and samples the
    /// figures it shows. Selection, expanded groups, scroll position and
    /// search stay as they were.
    fn set_view(&self, index: usize) {
        let current = self.state().view_index;
        if index == current || index >= views::VIEWS.len() {
            self.sync_view_controls();
            return;
        }
        let old_needs = views::VIEWS[current].needs();
        let view = &views::VIEWS[index];
        let new_needs = view.needs();
        // A switch while the window is occluded waits until it is shown.
        let sampling = self.sampling();
        self.persist_columns();
        let columns = prefs::load_columns(view);
        let sort = prefs::load_sort(view);
        let saved = self.capture_outline();
        prefs::save_selected_view(view.key);
        {
            let mut state = self.ivars().state.borrow_mut();
            state.view_index = index;
            state.sort = sort;
            state.shown.clear();
            state.reset_summary();
            if !new_needs.network {
                state.monitor.stop_network();
            }
            if !sampling && state.pending_outline.is_none() {
                state.pending_outline = Some(saved.clone());
            }
        }
        self.sync_view_controls();
        self.apply_view_columns(&columns, sort);
        window::replace_summary(self.ui(), view, self.mtm());
        self.ivars().timeline.set(Timeline::default());
        if !sampling {
            // The new view's graphs start here, from their own baseline.
            if self.ivars().background.borrow().is_some() {
                self.start_hidden_sampling();
            }
            return;
        }
        self.refresh_for_display_change();
        self.restore_outline(saved);
        if (!old_needs.system_cpu && new_needs.system_cpu)
            || (!old_needs.system_disk && new_needs.system_disk)
            || (!old_needs.network && new_needs.network)
            || (!old_needs.energy && new_needs.energy)
            || (!old_needs.gpu && new_needs.gpu)
        {
            // The first machine CPU, disk, network, energy or GPU sample after another
            // view is only a baseline; take a fresh interval shortly after.
            self.refresh_after(RESUME_DELAY);
        }
    }

    /// Keeps the toolbar selector on the current view.
    fn sync_view_controls(&self) {
        let Some(control) = self.ivars().views.get() else {
            return;
        };
        let index = self.state().view_index as NSInteger;
        if control.selectedSegment() != index {
            control.setSelectedSegment(index);
        }
    }

    /// Whether the window is in a live resize drag; false before it exists.
    fn window_in_live_resize(&self) -> bool {
        self.ivars()
            .ui
            .get()
            .is_some_and(|ui| ui.window.inLiveResize())
    }

    /// Saves the current view's column widths and order.
    pub(super) fn persist_columns(&self) {
        if self.ivars().syncing_view.get() {
            return;
        }
        let Some(ui) = self.ivars().ui.get() else {
            return;
        };
        let columns: Vec<(Col, f64)> = ui
            .outline
            .tableColumns()
            .iter()
            .filter_map(|column| {
                let identifier = column.identifier();
                let col = Col::from_identifier(&identifier)?;
                Some((col, column.width()))
            })
            .collect();
        if columns.is_empty() {
            return;
        }
        prefs::save_columns(self.state().view().key, &columns);
    }

    /// Replaces the outline's columns with `columns` and its sort descriptor
    /// with `sort`, without letting those changes trigger a refresh.
    fn apply_view_columns(&self, columns: &[(Col, f64)], sort: Sort) {
        let ui = self.ui();
        let outline = &ui.outline;
        let mtm = self.mtm();
        let syncing = self.ivars().syncing_view.replace(true);
        let old = outline.tableColumns().to_vec();
        // NSOutlineView never lets its outline column be removed: every view
        // has a Name column, so keep that one and reuse it.
        let name_column = old.iter().find(|column| {
            let identifier = column.identifier();
            Col::from_identifier(&identifier) == Some(Col::Name)
        });
        for column in &old {
            if name_column.is_some_and(|name| std::ptr::eq(&**name, &**column)) {
                continue;
            }
            outline.removeTableColumn(column);
        }
        let name_index = columns
            .iter()
            .position(|(col, _)| *col == Col::Name)
            .unwrap_or(0);
        let name_width = columns
            .iter()
            .find(|(col, _)| *col == Col::Name)
            .map_or(Col::Name.width(), |&(_, width)| width);
        let name_column = match name_column {
            Some(column) => {
                column.setWidth(name_width);
                column.clone()
            }
            None => {
                let column = Col::Name.make_column(mtm);
                column.setWidth(name_width);
                outline.addTableColumn(&column);
                // SAFETY: the column belongs to this outline.
                unsafe { outline.setOutlineTableColumn(Some(&column)) };
                column
            }
        };
        for &(col, width) in columns {
            if col == Col::Name {
                continue;
            }
            let column = col.make_column(mtm);
            column.setWidth(width);
            outline.addTableColumn(&column);
        }
        // The Name column was the outline column and stayed at the front;
        // move it to the saved order's position.
        if name_index > 0 {
            let identifier = name_column.identifier();
            let current = outline.columnWithIdentifier(&identifier);
            if current >= 0 {
                outline.moveColumn_toColumn(current, name_index as NSInteger);
            }
        }
        let col = Col::for_column(sort.column);
        let descriptor = NSSortDescriptor::sortDescriptorWithKey_ascending(
            Some(col.identifier()),
            sort.ascending,
        );
        outline.setSortDescriptors(&NSArray::from_retained_slice(&[descriptor]));
        self.ivars().syncing_view.set(syncing);
    }

    /// Remembers what the outline shows before its columns and order change.
    fn capture_outline(&self) -> OutlineState {
        OutlineState {
            rows: outline::capture(self),
            scroll: self.ui().scroll.contentView().bounds().origin,
        }
    }

    /// Puts back the selection, expanded groups and scroll position after a
    /// view switch.
    fn restore_outline(&self, saved: OutlineState) {
        let ui = self.ui();
        outline::restore(self, &saved.rows);
        let clip = ui.scroll.contentView();
        clip.scrollToPoint(saved.scroll);
        ui.scroll.reflectScrolledClipView(&clip);
    }

    /// The row a row command (Quit, Search the Web) applies to: the
    /// right-clicked row, else the selected one.
    pub fn target_row(&self) -> Option<Row> {
        let outline = &self.ivars().ui.get()?.outline;
        let clicked = outline.clickedRow();
        let row = if clicked >= 0 {
            clicked
        } else {
            outline.selectedRow()
        };
        if row < 0 {
            return None;
        }
        let item = outline.itemAtRow(row)?;
        let row = Row::from_item(&item)?;
        self.state().exists(row).then_some(row)
    }
}

impl outline::Host for Controller {
    fn outline(&self) -> &NSOutlineView {
        &self.ui().outline
    }

    fn tree(&self) -> &RefCell<Tree> {
        &self.ivars().tree
    }

    fn wanted(&self, parent: Option<Row>, out: &mut Vec<Row>) {
        self.state().wanted_rows(parent, out);
    }

    fn partly(&self, row: Row) -> bool {
        self.state().shown_partly(row)
    }

    fn holders(&self, row: Row) -> Vec<Row> {
        let state = self.state();
        // The machine's process and the row that takes its place.
        if let Some(machine) = state.machine {
            match (row, state.containers.is_live()) {
                (Row::Process(pid), true) if pid == machine.pid => {
                    return vec![Row::Machine(machine.group)];
                }
                (Row::Machine(_), false) => return vec![Row::Process(machine.pid)],
                (Row::Container(id), true) => {
                    let container = state.containers.container(id);
                    let stack = container.and_then(|container| container.stack);
                    return stack.map(Row::Stack).into_iter().collect();
                }
                _ => {}
            }
        }
        let place = row
            .pid()
            .and_then(|pid| state.monitor.place(pid, state.filter_of(row), state.hidden));
        let mut rows = Vec::new();
        if let Some((project, holder)) = place {
            rows.extend(holder.map(Row::Holder));
            rows.push(Row::Project(project));
        }
        if state.in_extensions(row) && state.shows(row) {
            rows.push(Row::Extensions);
        }
        rows
    }
}

/// What the outline shows that must survive a view switch.
#[derive(Clone)]
struct OutlineState {
    rows: outline::Saved,
    scroll: NSPoint,
}

/// Width of the toolbar's search field, in points. If it is
/// any narrower, macOS shows only its icon.
const SEARCH_WIDTH: f64 = 160.0;

fn default_toolbar_items() -> Retained<NSArray<NSString>> {
    // SAFETY: reading an AppKit constant.
    let space = unsafe { NSToolbarFlexibleSpaceItemIdentifier };
    NSArray::from_slice(&[
        ns_string!("quit"),
        space,
        ns_string!("views"),
        space,
        ns_string!("filter"),
        ns_string!("search"),
    ])
}

fn filter_menu_item(mtm: MainThreadMarker, title: Text, action: Sel) -> Retained<NSMenuItem> {
    // SAFETY: `action` takes a single sender argument.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns(title),
            Some(action),
            ns_string!(""),
        )
    }
}

fn allowed_toolbar_items() -> Retained<NSArray<NSString>> {
    // SAFETY: reading an AppKit constant.
    let space = unsafe { NSToolbarFlexibleSpaceItemIdentifier };
    NSArray::from_slice(&[
        ns_string!("quit"),
        ns_string!("quitAbandoned"),
        space,
        ns_string!("views"),
        ns_string!("filter"),
        ns_string!("search"),
        ns_string!("update"),
    ])
}

/// An age in seconds rounded down to the largest whole unit `format::age`
/// shows, so two ages with the same text compare equal.
fn shown_age(seconds: u64) -> u64 {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    let unit = match seconds {
        s if s < MINUTE => 1,
        s if s < HOUR => MINUTE,
        s if s < DAY => HOUR,
        _ => DAY,
    };
    seconds / unit * unit
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Puts the content of `row` in a cell of column `col`.
fn fill(cell: &NSTableCellView, col: Col, row: Row, state: &mut State) {
    let missing = state.write_text(row, col);
    // SAFETY: reading the outlet set up in `Col::make_cell`.
    if let Some(text) = unsafe { cell.textField() } {
        text.setStringValue(&NSString::from_str(&state.text));
        let color = if missing {
            NSColor::secondaryLabelColor()
        } else {
            NSColor::labelColor()
        };
        text.setTextColor(Some(&color));
    }
    if col == Col::Name {
        // SAFETY: reading the outlet set up in `Col::make_cell`.
        if let Some(image) = unsafe { cell.imageView() } {
            image.setImage(state.icon(row).as_deref());
        }
        let tip = state.tooltip(row);
        cell.setToolTip(tip.map(|tip| NSString::from_str(&tip)).as_deref());
    }
}

/// The icon of the app at `bundle`, or that of any app where the disk may not
/// be read.
fn app_icon(bundle: &str) -> Retained<NSImage> {
    let workspace = NSWorkspace::sharedWorkspace();
    if disk::may_read_icon(bundle) {
        #[expect(clippy::disallowed_methods, reason = "cleared by the condition")]
        return workspace.iconForFile(&NSString::from_str(bundle));
    }
    #[expect(deprecated, reason = "its successor needs one more dependency")]
    workspace.iconForFileType(ns_string!("app"))
}

/// What a process does, if known, and its file.
fn process_tooltip(known: Option<&Known>, path: Option<&str>) -> Option<String> {
    let lines: Vec<&str> = known
        .map(|known| known.text.get())
        .into_iter()
        .chain(path)
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use monirust::known;
    use monirust::lang::{self, Lang};

    use monirust::containers::{Reading, Usage};

    use monirust::monitor::Needs;

    use super::{Col, Row, Shown, State, process_tooltip, shown_age};

    #[test]
    fn an_app_that_may_not_be_read_gets_the_icon_of_any_app() {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::ns_string;

        #[expect(deprecated, reason = "as in `app_icon`")]
        let any = NSWorkspace::sharedWorkspace().iconForFileType(ns_string!("app"));
        let any = any.TIFFRepresentation().unwrap();
        let drawn = |app| super::app_icon(app).TIFFRepresentation().unwrap();
        // Safari, the second time by a path that is refused although it can be
        // read: see `disk::may_read`.
        assert!(drawn("/Applications/Safari.app") != any);
        assert!(drawn("/System/Cryptexes/App/../App/System/Applications/Safari.app") == any);
    }

    /// One at a time: a process started by a parallel test could otherwise
    /// inherit the pipe of this one and keep it open.
    #[expect(clippy::disallowed_methods, reason = "takes a lock of its own")]
    fn start(program: &std::path::Path, test: &str) -> std::process::Child {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ONE_AT_A_TIME.lock();
        std::process::Command::new(program)
            .args(["--exact", &format!("app::controller::tests::{test}")])
            .arg("--ignored")
            .stdin(if test == "starts_itself" {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::inherit()
            })
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start a copy of this program")
    }

    #[test]
    #[ignore = "helper process for the test of a changed name"]
    fn starts_itself() {
        let own = std::env::current_exe().expect("own path");
        let _ = start(&own, "waits_for_input_to_close").wait();
    }

    #[test]
    #[ignore = "helper process for the test of a changed name"]
    fn waits_for_input_to_close() {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    }

    /// An invented app that starts itself, whose first process then exits.
    #[test]
    fn a_row_is_rewritten_when_its_process_stops_being_a_helper() {
        let folder = crate::test_folder::TestFolder::new();
        let program = folder.join("Acme.app/Contents/MacOS/Acme");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut first = start(&program, "starts_itself");
        // Closing it ends the second one, also when this test panics.
        let input = first.stdin.take();
        let mut state = State::new();
        // The process of the invented app beside the first, its cell's text
        // and what decides whether that is written again.
        let mut row_named = |wanted: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                state.monitor.refresh(Needs::NONE);
                let second = state.monitor.processes().find(|process| {
                    process.pid != first.id() as libc::pid_t
                        && process.display_name() == wanted
                        && process
                            .path
                            .as_deref()
                            .is_some_and(|path| path.contains(&*folder.to_string_lossy()))
                });
                if let Some(pid) = second.map(|process| process.pid) {
                    let row = Row::Process(pid);
                    state.write_text(row, Col::Name);
                    return Some((pid, state.text.clone(), state.shown(row)));
                }
                if wanted == "Acme" {
                    let _ = first.kill();
                    let _ = first.wait();
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None
        };
        let helper = row_named("Acme (Helper)");
        let alone = row_named("Acme");
        let _ = first.kill();
        let _ = first.wait();
        drop(input);
        let (helper, text, before) = helper.expect("the app started itself");
        assert_eq!(text, "Acme (Helper)");
        let (left, text, now) = alone.expect("it outlived the first");
        assert_eq!((left, text.as_str()), (helper, "Acme"));
        // Not the whole identity: the first look can come before its `exec`.
        let unique = |shown: Shown| shown.identity.map(|identity| identity.unique_id);
        assert_eq!(unique(before), unique(now), "the same process");
        assert_ne!(before.name, now.name, "its row is not written again");
    }

    /// A misread process that is corrected keeps its identity, and its new
    /// path is in the tooltip even when its name is the same.
    #[test]
    fn a_name_is_rewritten_when_only_its_path_is_another() {
        let folder = crate::test_folder::TestFolder::new();
        let mut children = ["one", "two"].map(|place| {
            let program = folder.join(place).join("acme");
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
            start(&program, "starts_itself")
        });
        let mut state = State::new();
        state.monitor.refresh(Needs::NONE);
        let seen = children.each_ref().map(|child| {
            let pid = child.id() as libc::pid_t;
            let process = state.monitor.process(pid)?;
            let name = process.display_name().to_owned();
            Some((name, state.shown(Row::Process(pid)).name))
        });
        for child in &mut children {
            // Closing its input ends the one it started and then itself.
            drop(child.stdin.take());
            let _ = child.wait();
        }
        let [one, two] = seen.map(|seen| seen.expect("it was started"));
        assert_eq!((&*one.0, &*two.0), ("acme", "acme"));
        assert_ne!(one.1, two.1);
    }

    #[test]
    fn the_row_of_extensions_says_that_its_apps_are_not_open() {
        let mut state = State::new();
        for (language, name, tip) in [
            (
                Lang::En,
                "Widgets and Extensions",
                "Apps that are not open:",
            ),
            (
                Lang::Es,
                "Widgets y extensiones",
                "Apps que no están abiertas:",
            ),
        ] {
            lang::with(language, || {
                state.write_text(Row::Extensions, super::Col::Name);
                assert_eq!(state.text, name);
                assert!(state.tooltip(Row::Extensions).unwrap().starts_with(tip));
            });
        }
    }

    #[test]
    fn a_search_finds_containers_only_while_their_row_is_open() {
        let mut state = State::new();
        state.containers.update(Some(vec![Reading {
            id: format!("{:064x}", 1),
            name: "db".to_owned(),
            image: "img".to_owned(),
            compose: None,
            service: None,
            paused: false,
            started: None,
            usage: None,
        }]));
        state.search("db", true);
        assert!(state.containers.any_matches(&state.filter));
        state.search("db", false);
        assert!(!state.containers.any_matches(&state.filter));
    }

    #[test]
    fn nothing_is_measured_over_the_time_a_window_is_hidden() {
        let mut state = State::new();
        let mut read = |seconds: u64, hide: bool| {
            if hide {
                state.pause();
            }
            state.containers.update(Some(vec![Reading {
                id: format!("{:064x}", 1),
                name: "db".to_owned(),
                image: "img".to_owned(),
                compose: None,
                service: None,
                paused: false,
                started: None,
                usage: Some(Usage {
                    cpu_ns: seconds * 500_000_000,
                    memory: 1,
                    at_ns: seconds * 1_000_000_000,
                }),
            }]));
            state.containers.rest(Some(100.0), None).cpu
        };
        assert_eq!(read(1, false), None);
        assert_eq!(read(3, false), Some(50.0));
        assert_eq!(read(60, true), None);
        assert_eq!(read(62, false), Some(50.0));
    }

    #[test]
    fn a_tooltip_explains_a_known_process_above_its_path() {
        let path = "/sbin/launchd";
        let known = known::find(1, "launchd", Some(path));
        let shown = lang::with(Lang::Es, || process_tooltip(known, Some(path)));
        let sentence = known.unwrap().text.es;
        assert_eq!(shown, Some(format!("{sentence}\n{path}")));
        assert_eq!(process_tooltip(None, Some(path)).as_deref(), Some(path));
        assert_eq!(process_tooltip(None, None), None);
    }

    #[test]
    fn shown_age_changes_only_with_its_text() {
        assert_eq!(shown_age(59), 59);
        assert_eq!(shown_age(61), shown_age(119));
        assert_ne!(shown_age(119), shown_age(120));
        assert_eq!(shown_age(3_600), shown_age(7_199));
        assert_eq!(shown_age(86_400), shown_age(172_799));
    }
}
