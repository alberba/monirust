//! The one object AppKit talks to: application, window, toolbar and outline
//! delegate, outline data source, and target of the menu actions.
//!
//! Refreshing works in three steps that keep the table's own state (selection,
//! expanded rows, scroll position) intact:
//! 1. [`Monitor::refresh`] takes a sample;
//! 2. [`Controller::sync_rows`] turns the old row order into the new one with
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

use libc::pid_t;
use monirust::background::Sampler;
use monirust::diff::{Differ, Op};
use monirust::expansion::Expansion;
use monirust::format::{Cpu, CpuTime, MISSING, Memory, Power, Rate};
use monirust::group::Kind;
use monirust::history::Timeline;
use monirust::monitor::{
    Filter, GroupFigures, GroupId, Hidden, Member, Monitor, Needs, ProjectId, Sort, Summary,
};
use monirust::sys::{self, Identity};
use monirust::views::{self, Counts, View};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationDelegate, NSBezelStyle, NSButton,
    NSCellImagePosition, NSColor, NSControlStateValueOff, NSControlStateValueOn,
    NSControlTextEditingDelegate, NSFont, NSFontWeightRegular, NSImage, NSMenu, NSMenuItem,
    NSMenuItemValidation, NSMenuToolbarItem, NSOutlineView, NSOutlineViewDataSource,
    NSOutlineViewDelegate, NSSearchField, NSSearchToolbarItem, NSSegmentSwitchTracking,
    NSSegmentedControl, NSTableCellView, NSTableColumn, NSTableRowView,
    NSTableViewAnimationOptions, NSToolbar, NSToolbarDelegate,
    NSToolbarFlexibleSpaceItemIdentifier, NSToolbarItem, NSToolbarItemValidation, NSView,
    NSWindowDelegate, NSWindowOcclusionState, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSIndexSet, NSInteger, NSLocale, NSNotification, NSNumber,
    NSObjectNSDelayedPerforming, NSPoint, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSSortDescriptor, NSString, NSTimer, NSUserDefaults, ns_string,
};

use super::cells::Col;
use super::ignored;
use super::info;
use super::prefs;
use super::quit;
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
    count: usize,
    /// A change adds or removes the "Abandoned" mark on the name.
    abandoned: bool,
    /// The age shown in an abandoned row's tooltip, rounded down to the unit
    /// it is shown in, so the cell is rewritten only when the text changes.
    abandoned_age: Option<u64>,
    /// Changes with a project's name, which can gain or lose its folder.
    name: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum IconKey {
    Group(GroupId),
    /// One shared icon for projects.
    Project,
    /// One shared icon for command-line programs.
    Executable,
}

pub struct State {
    pub monitor: Monitor,
    view_index: usize,
    sort: Sort,
    filter: Filter,
    pub hidden: Hidden,
    /// Groups as the outline currently shows them, in order.
    root: Vec<Row>,
    /// Rows as the outline currently shows them, for each group or project
    /// whose children it has asked for.
    children: HashMap<Row, Vec<Row>>,
    items: HashMap<Row, Retained<NSNumber>>,
    shown: HashMap<Row, Shown>,
    icons: HashMap<IconKey, Retained<NSImage>>,
    /// Rows the search expanded, to collapse again when it changes; groups
    /// come before their projects.
    auto_expanded: Vec<Row>,
    /// Rows the user had expanded that are out of the table for now.
    expansion: Expansion<Row>,
    /// Outline state saved by a view switch while the window was hidden;
    /// put back after the next refresh when it becomes visible.
    pending_outline: Option<OutlineState>,
    decimal: char,
    /// Last labels and figures written to each panel of the current bar.
    summary_text: Vec<String>,
    summary_labels: Vec<String>,
    // Buffers reused on every refresh.
    text: String,
    next_groups: Vec<GroupId>,
    next_members: Vec<Member>,
    next_pids: Vec<pid_t>,
    next_rows: Vec<Row>,
    loaded: Vec<Row>,
    ops: Vec<Op<Row>>,
    differ: Differ<Row>,
    rows: Vec<(NSInteger, Row)>,
}

impl State {
    fn new() -> Self {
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
            view_index: 0,
            sort: Sort::default(),
            filter: Filter::default(),
            hidden,
            root: Vec::new(),
            children: HashMap::new(),
            items: HashMap::new(),
            shown: HashMap::new(),
            icons: HashMap::new(),
            auto_expanded: Vec::new(),
            expansion: Expansion::default(),
            pending_outline: None,
            decimal,
            summary_text: Vec::new(),
            summary_labels: Vec::new(),
            text: String::new(),
            next_groups: Vec::new(),
            next_members: Vec::new(),
            next_pids: Vec::new(),
            next_rows: Vec::new(),
            loaded: Vec::new(),
            ops: Vec::new(),
            differ: Differ::default(),
            rows: Vec::new(),
        }
    }

    fn item(&mut self, row: Row) -> Retained<NSNumber> {
        self.items
            .entry(row)
            .or_insert_with(|| row.new_item())
            .clone()
    }

    pub fn exists(&self, row: Row) -> bool {
        exists(&self.monitor, row)
    }

    /// Fills `next_rows` with what the outline should show under `parent`,
    /// or at the top level.
    fn wanted_rows(&mut self, parent: Option<Row>) {
        let (sort, filter, hidden) = (self.sort, &self.filter, self.hidden);
        let rows = &mut self.next_rows;
        rows.clear();
        match parent {
            None => {
                self.monitor
                    .visible_groups(sort, filter, hidden, &mut self.next_groups);
                rows.extend(self.next_groups.iter().map(|&id| Row::Group(id)));
            }
            Some(Row::Group(id)) => {
                self.monitor
                    .visible_children(id, sort, filter, hidden, &mut self.next_members);
                rows.extend(self.next_members.iter().map(|&member| Row::from(member)));
            }
            Some(Row::Project(id)) => {
                self.monitor
                    .visible_project_members(id, sort, filter, hidden, &mut self.next_pids);
                rows.extend(self.next_pids.iter().map(|&pid| Row::Process(pid)));
            }
            Some(Row::Process(_)) => {}
        }
    }

    /// Projects of a group whose children the outline has loaded.
    fn loaded_projects(&self, group: Row) -> Vec<Row> {
        self.children.get(&group).map_or_else(Vec::new, |rows| {
            rows.iter()
                .copied()
                .filter(|row| matches!(row, Row::Project(_)))
                .collect()
        })
    }

    /// Figures of a group or project row.
    fn figures(&self, row: Row) -> Option<GroupFigures> {
        match row {
            Row::Group(id) => self
                .monitor
                .visible_group_figures(id, &self.filter, self.hidden),
            Row::Project(id) => self
                .monitor
                .visible_project_figures(id, &self.filter, self.hidden),
            Row::Process(_) => None,
        }
    }

    fn tooltip(&self, row: Row) -> Option<String> {
        if let Row::Process(pid) = row {
            let process = self.monitor.process(pid)?;
            return process
                .abandoned_reason(sys::now_ns())
                .or_else(|| process.path.clone());
        }
        let folder = match row {
            Row::Project(id) => Some(self.monitor.project(id)?.repository.folder.clone()),
            _ => None,
        };
        let note = if self.view().needs().network && !self.monitor.network_available() {
            Some("Per-process network figures are unavailable right now.".to_owned())
        } else {
            self.figures(row)
                .filter(|figures| figures.unreadable > 0)
                .map(|figures| {
                    format!(
                        "{} of {} processes belong to another user; their figures need administrator rights and are left out.",
                        figures.unreadable, figures.members
                    )
                })
        };
        match (folder, note) {
            (Some(folder), Some(note)) => Some(format!("{folder}\n{note}")),
            (folder, note) => folder.or(note),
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
        match row {
            Row::Group(_) | Row::Project(_) => match self.figures(row) {
                Some(figures) => Shown {
                    identity: None,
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
                    count: figures.members,
                    abandoned: false,
                    abandoned_age: None,
                    name: match row {
                        Row::Project(id) => self.monitor.project(id).map_or(0, |project| {
                            let mut hasher = DefaultHasher::new();
                            project.name.hash(&mut hasher);
                            hasher.finish()
                        }),
                        _ => 0,
                    },
                },
                None => Shown::default(),
            },
            Row::Process(pid) => match self.monitor.process(pid) {
                Some(process) => Shown {
                    identity: Some(process.identity),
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
                    count: 0,
                    abandoned: process.abandoned,
                    abandoned_age: process.abandoned.then(|| {
                        shown_age(sys::now_ns().saturating_sub(process.started_ns) / 1_000_000_000)
                    }),
                    name: 0,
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
                Row::Group(id) => {
                    if let Some(group) = self.monitor.group(id) {
                        out.push_str(&group.name);
                    }
                }
                Row::Project(id) => {
                    if let Some(project) = self.monitor.project(id) {
                        out.push_str(&project.name);
                    }
                }
                Row::Process(pid) => {
                    if let Some(process) = self.monitor.process(pid) {
                        out.push_str(process.display_name());
                        if process.abandoned {
                            out.push_str(" — Abandoned");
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
            Col::PreventingSleep => match shown.preventing_sleep {
                Some(prevents) => out.push_str(if prevents { "Yes" } else { "No" }),
                None => {
                    out.push_str(MISSING);
                    return true;
                }
            },
            Col::Count => {
                if !matches!(row, Row::Process(_)) {
                    let _ = write!(out, "{}", shown.count);
                }
            }
            Col::Pid => {
                if let Row::Process(pid) = row {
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
            Row::Project(_) => {
                if let Some(icon) = self.icons.get(&IconKey::Project) {
                    return Some(icon.clone());
                }
                let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    ns_string!("folder"),
                    Some(ns_string!("Project")),
                )?;
                self.icons.insert(IconKey::Project, icon.clone());
                return Some(icon);
            }
            Row::Process(_) => return None,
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
            (Kind::App, Some(bundle)) => {
                NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(bundle))
            }
            (Kind::System, _) => NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("apple.logo"),
                Some(ns_string!("macOS")),
            )?,
            _ => NSWorkspace::sharedWorkspace().iconForFile(ns_string!("/bin/sh")),
        };
        icon.setSize(NSSize::new(16.0, 16.0));
        self.icons.insert(key, icon.clone());
        Some(icon)
    }

    /// Drops cached objects of rows that no longer exist.
    fn prune(&mut self) {
        let monitor = &self.monitor;
        let exists = |row: &Row| exists(monitor, *row);
        self.expansion.retain(exists);
        self.items.retain(|row, _| exists(row));
        self.shown.retain(|row, _| exists(row));
        self.icons.retain(|key, _| match *key {
            IconKey::Group(id) => monitor.group(id).is_some(),
            IconKey::Executable | IconKey::Project => true,
        });
    }
}

/// Whether `row` still stands for something.
fn exists(monitor: &Monitor, row: Row) -> bool {
    match row {
        Row::Group(id) => monitor.group(id).is_some(),
        Row::Project(id) => monitor.project(id).is_some(),
        Row::Process(pid) => monitor.process(pid).is_some(),
    }
}

pub struct Ivars {
    state: RefCell<State>,
    ui: OnceCell<Ui>,
    search: OnceCell<Retained<NSSearchField>>,
    filter_item: OnceCell<Retained<NSToolbarItem>>,
    views: OnceCell<Retained<NSSegmentedControl>>,
    updater: updater::Runtime,
    /// The only timer: every [`INTERVAL`] while the window can be seen, every
    /// [`HIDDEN_INTERVAL`] while [`Self::background`] is set.
    timer: RefCell<Option<Retained<NSTimer>>>,
    /// Samples the graphs' counters; set only while the window cannot be seen.
    background: RefCell<Option<Sampler>>,
    /// Time the history graphs have recorded so far.
    timeline: Cell<Timeline>,
    pending_abandoned: RefCell<Option<quit::PendingAbandoned>>,
    abandoned_item: RefCell<Option<Retained<NSToolbarItem>>>,
    abandoned_button: RefCell<Option<Retained<NSButton>>>,
    /// True while the view's columns are being replaced, so delegate
    /// callbacks and notifications of the change do not persist half a view.
    syncing_view: Cell<bool>,
    /// The information sheet attached to the window, if open.
    info: RefCell<Option<info::Sheet>>,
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
            }
        }

        #[unsafe(method(search:))]
        fn search(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|sender| sender.downcast_ref::<NSSearchField>())
            else {
                return;
            };
            let text = field.stringValue().to_string();
            self.ivars().state.borrow_mut().filter = Filter::new(&text);
            autoreleasepool(|_| {
                self.sync_rows();
                self.expand_search_matches();
                self.update_cells();
            });
        }

        #[unsafe(method(focusSearch:))]
        fn focus_search(&self, _sender: Option<&AnyObject>) {
            if let (Some(ui), Some(search)) = (self.ivars().ui.get(), self.ivars().search.get()) {
                ui.window.makeFirstResponder(Some(search));
            }
        }

        #[unsafe(method(quitProcess:))]
        fn quit_process(&self, _sender: Option<&AnyObject>) {
            quit::confirm(self);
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

        #[unsafe(method(searchWeb:))]
        fn search_web(&self, _sender: Option<&AnyObject>) {
            web::open_target(self);
        }

        #[unsafe(method(quitAbandoned:))]
        fn quit_abandoned(&self, _sender: Option<&AnyObject>) {
            quit::confirm_abandoned(self);
        }

        #[unsafe(method(finishAbandonedQuit:))]
        fn finish_abandoned(&self, _sender: Option<&AnyObject>) {
            quit::finish_abandoned(self);
        }

        #[unsafe(method(toggleNeverAbandoned:))]
        fn toggle_never_abandoned(&self, _sender: Option<&AnyObject>) {
            let Some(Row::Process(pid)) = self.target_row() else {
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
            let view = &views::VIEWS[index];
            let sort = prefs::load_sort(view);
            {
                let mut state = self.ivars().state.borrow_mut();
                state.view_index = index;
                state.sort = sort;
                state.reset_summary();
            }
            let ui = window::build(self, view, sort, mtm);
            let _ = self.ivars().ui.set(ui);
            // Show the window before the first refresh, so any source that
            // exists only while the window is visible sees it as visible.
            let ui = self.ui();
            ui.window.makeKeyAndOrderFront(None);
            self.refresh();
            self.start_timer();
            let needs = views::VIEWS[index].needs();
            if needs.system_disk || needs.energy {
                // The first machine disk or energy sample only sets the
                // baseline; take a fresh interval shortly after so rates
                // appear at once.
                self.refresh_after(RESUME_DELAY);
            }
            NSApplication::sharedApplication(mtm).activate();
            whats_new::show_on_update(self, previous_install);
            updater::check_at_launch(self);
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn supports_secure_restorable_state(&self, _app: &NSApplication) -> bool {
            true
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
            let mut guard = self.ivars().state.borrow_mut();
            let state = &mut *guard;
            let count = match item.and_then(Row::from_item) {
                None => state.root.len(),
                Some(parent @ (Row::Group(_) | Row::Project(_))) => {
                    // The outline asks when it loads a row's children; from
                    // then on refreshes keep this list in step with it.
                    if !state.children.contains_key(&parent) {
                        state.wanted_rows(Some(parent));
                        let rows = state.next_rows.clone();
                        state.children.insert(parent, rows);
                    }
                    state.children[&parent].len()
                }
                Some(Row::Process(_)) => 0,
            };
            count as NSInteger
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            _outline: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<NSNumber> {
            let mut state = self.ivars().state.borrow_mut();
            let index = index as usize;
            let row = match item.and_then(Row::from_item) {
                None => state.root.get(index).copied(),
                Some(parent) => state
                    .children
                    .get(&parent)
                    .and_then(|rows| rows.get(index))
                    .copied(),
            };
            // Only reached if the outline and the lists disagree, which
            // `sync_rows` prevents; a placeholder beats a crash.
            state.item(row.unwrap_or(Row::Process(0)))
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_expandable(&self, _outline: &NSOutlineView, item: &AnyObject) -> bool {
            matches!(Row::from_item(item), Some(Row::Group(_) | Row::Project(_)))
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
            let row = notification
                .userInfo()
                .and_then(|info| info.objectForKey(ns_string!("NSObject")))
                .and_then(|item| Row::from_item(&item));
            if let Some(row @ Row::Group(_)) = row {
                self.reopen_projects(row);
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
                item.setLabel(ns_string!("Quit"));
                item.setPaletteLabel(ns_string!("Quit Process"));
                item.setToolTip(Some(ns_string!("Quit the selected process or app")));
                item.setImage(
                    NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        ns_string!("xmark.octagon"),
                        Some(ns_string!("Quit Process")),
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
                item.setLabel(&NSString::from_str(&format!("Quit Abandoned ({count})")));
                item.setPaletteLabel(ns_string!("Quit Abandoned Processes"));
                item.setToolTip(Some(&NSString::from_str(&abandoned_tooltip(count))));
                let button = self.make_abandoned_button(count);
                item.setView(Some(&button));
                item.setEnabled(!self.has_pending_abandoned());
                *self.ivars().abandoned_button.borrow_mut() = Some(button);
                *self.ivars().abandoned_item.borrow_mut() = Some(item.clone());
                Some(item)
            } else if identifier.isEqualToString(ns_string!("views")) {
                let titles: Vec<Retained<NSString>> = views::VIEWS
                    .iter()
                    .map(|view| NSString::from_str(view.title))
                    .collect();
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
                control.sizeToFit();
                control.setToolTip(Some(ns_string!("Switch view")));
                control.setAccessibilityLabel(Some(ns_string!("View")));
                let item =
                    NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), identifier);
                item.setLabel(ns_string!("View"));
                item.setPaletteLabel(ns_string!("View"));
                item.setToolTip(Some(ns_string!("Switch view")));
                item.setView(Some(&control));
                // A plain toolbar item has one menu form for the overflow
                // menu: a View submenu whose entries carry each view index,
                // so `selectView:` and menu validation work as in the View
                // menu.
                let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("View"));
                for (index, view) in views::VIEWS.iter().enumerate() {
                    let menu_item = filter_menu_item(mtm, view.title, sel!(selectView:));
                    menu_item.setTag(index as NSInteger);
                    // SAFETY: the controller outlives the menu item.
                    unsafe { menu_item.setTarget(Some(self)) };
                    submenu.addItem(&menu_item);
                }
                let menu_form = NSMenuItem::new(mtm);
                menu_form.setTitle(ns_string!("View"));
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
                field.setPlaceholderString(Some(ns_string!("Search")));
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
                let hide_macos =
                    filter_menu_item(mtm, "Hide macOS Processes", sel!(toggleHideMacOS:));
                let hide_apple = filter_menu_item(mtm, "Hide Apple Apps", sel!(toggleHideApple:));
                // SAFETY: the controller outlives the toolbar item.
                unsafe {
                    hide_macos.setTarget(Some(self));
                    hide_apple.setTarget(Some(self));
                }
                menu.addItem(&hide_macos);
                menu.addItem(&hide_apple);
                menu_item.setMenu(&menu);
                let item: Retained<NSToolbarItem> = Retained::into_super(menu_item);
                item.setLabel(ns_string!("Filter"));
                item.setPaletteLabel(ns_string!("Filter"));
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
                Some(action) if action == sel!(getInfo:) => info::can_open_selected(self),
                Some(action) if action == sel!(getInfoClicked:) => info::can_open_clicked(self),
                Some(action) if action == sel!(quitProcess:) => quit::can_quit(self),
                Some(action) if action == sel!(searchWeb:) => {
                    let name = self.target_row().and_then(|row| web::row_name(self, row));
                    match name {
                        Some(name) => {
                            item.setTitle(&NSString::from_str(&web::title(&name)));
                            true
                        }
                        None => {
                            item.setTitle(ns_string!("Search the Web"));
                            false
                        }
                    }
                }
                Some(action) if action == sel!(quitAbandoned:) => quit::has_abandoned(self),
                Some(action) if action == sel!(toggleNeverAbandoned:) => {
                    let state = match self.target_row() {
                        Some(Row::Process(pid)) => {
                            let mut guard = self.ivars().state.borrow_mut();
                            guard.monitor.ignored_state(pid)
                        }
                        _ => None,
                    };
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
                Some(action) if action == sel!(quitAbandoned:) => quit::has_abandoned(self),
                _ => true,
            }
        }
    }
);

impl Controller {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            state: RefCell::new(State::new()),
            ui: OnceCell::new(),
            search: OnceCell::new(),
            filter_item: OnceCell::new(),
            views: OnceCell::new(),
            updater: updater::Runtime::new(),
            timer: RefCell::new(None),
            background: RefCell::new(None),
            timeline: Cell::new(Timeline::default()),
            pending_abandoned: RefCell::new(None),
            abandoned_item: RefCell::new(None),
            abandoned_button: RefCell::new(None),
            syncing_view: Cell::new(false),
            info: RefCell::new(None),
            samples: Cell::new(0),
            steps: Cell::new(0),
            rewritten: Cell::new(0),
        });
        // SAFETY: NSObject's `init` has this signature.
        unsafe { msg_send![super(this), init] }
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
                ns_string!("Get Info"),
                Some(sel!(getInfoClicked:)),
                ns_string!(""),
            )
        };
        // SAFETY: `searchWeb:` takes a sender, as actions do.
        let search = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Search the Web"),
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
                ns_string!("Quit Process…"),
                Some(sel!(quitProcess:)),
                ns_string!(""),
            )
        };
        // SAFETY: the controller outlives the menu.
        unsafe { item.setTarget(Some(self)) };
        menu.addItem(&item);
        let never = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                ns_string!("Never Mark as Abandoned"),
                Some(sel!(toggleNeverAbandoned:)),
                ns_string!(""),
            )
        };
        // SAFETY: as above.
        unsafe { never.setTarget(Some(self)) };
        menu.addItem(&never);
        menu
    }

    pub(crate) fn has_pending_abandoned(&self) -> bool {
        self.ivars().pending_abandoned.borrow().is_some()
    }

    pub(crate) fn set_pending_abandoned(&self, pending: Option<quit::PendingAbandoned>) {
        {
            *self.ivars().pending_abandoned.borrow_mut() = pending;
        }
        self.update_abandoned_toolbar();
    }

    pub(crate) fn take_pending_abandoned(&self) -> Option<quit::PendingAbandoned> {
        let pending = { self.ivars().pending_abandoned.borrow_mut().take() };
        self.update_abandoned_toolbar();
        pending
    }

    /// Samples and brings the window up to date without adding graph
    /// history (used on launch, resume, hide toggles, view switches and
    /// delayed refreshes).
    pub fn refresh(&self) {
        self.refresh_sample(false, false);
    }

    /// Samples from the regular timer and appends one point to each graph.
    fn refresh_from_timer(&self) {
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
            }
            let sampled = started.elapsed();
            self.sync_rows();
            self.update_cells();
            self.update_summary(record_history);
            self.update_abandoned_toolbar();
            info::update(self);
            self.ivars().state.borrow_mut().prune();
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
            Some(ns_string!("Quit Abandoned Processes")),
        )
        .expect("SF Symbol xmark.octagon.fill");
        image.setSize(NSSize::new(16.0, 16.0));
        let button = unsafe {
            NSButton::buttonWithTitle_image_target_action(
                &NSString::from_str(&count.to_string()),
                &image,
                Some(self),
                Some(sel!(quitAbandoned:)),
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
        button.setToolTip(Some(&NSString::from_str(&abandoned_tooltip(count))));
        button.setEnabled(!self.has_pending_abandoned());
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
        let pending = self.has_pending_abandoned();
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
        let tooltip = NSString::from_str(&abandoned_tooltip(count));
        if let Some(button) = self.ivars().abandoned_button.borrow().as_ref().cloned() {
            button.setTitle(&NSString::from_str(&count.to_string()));
            button.setToolTip(Some(&tooltip));
            button.setEnabled(!pending);
            button.sizeToFit();
        }
        if let Some(item) = self.ivars().abandoned_item.borrow().as_ref().cloned() {
            item.setLabel(&NSString::from_str(&format!("Quit Abandoned ({count})")));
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

    fn start_timer(&self) {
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
                "Filter",
                "Hide macOS processes or Apple apps",
            ),
            (true, false) => (
                "line.horizontal.3.decrease.circle.fill",
                "Filter on: hiding macOS processes",
                "Filter on: hiding macOS processes",
            ),
            (false, true) => (
                "line.horizontal.3.decrease.circle.fill",
                "Filter on: hiding Apple apps",
                "Filter on: hiding Apple apps",
            ),
            (true, true) => (
                "line.horizontal.3.decrease.circle.fill",
                "Filter on: hiding macOS processes and Apple apps",
                "Filter on: hiding macOS processes and Apple apps",
            ),
        };
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(&NSString::from_str(description)),
        );
        item.setImage(image.as_deref());
        item.setToolTip(Some(&NSString::from_str(tip)));
    }

    /// Stops sampling the window and leaves only its graphs' counters being
    /// read, on a slow timer. Hiding, minimising and covering can each report
    /// the same pause; only the first one counts.
    fn pause_sampling(&self) {
        if self.ivars().background.borrow().is_some() || self.ivars().ui.get().is_none() {
            return;
        }
        self.stop_timer();
        self.ivars().state.borrow_mut().monitor.stop_network();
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
        self.record_history(&summary);
        if std::env::var_os("MONIRUST_DEBUG").is_some() {
            eprintln!("hidden sample in {:?}", started.elapsed());
        }
    }

    /// Adds `summary` to every graph of the view, over the time since the
    /// last recorded sample. A graph whose source is stale records a gap, so
    /// the graphs stay column-aligned.
    fn record_history(&self, summary: &Summary) {
        let mut timeline = self.ivars().timeline.get();
        let slots = timeline.advance(sys::clock());
        self.ivars().timeline.set(timeline);
        for (kind, graph) in &self.ui().summary.borrow().graphs {
            graph.record(slots, kind.reading(summary));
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

    /// Brings the outline's rows in line with the monitor without reloading.
    ///
    /// Each step is applied to our copy of the row lists right before the
    /// outline view applies it, so whenever the outline calls back into the
    /// data source the two agree.
    fn sync_rows(&self) {
        let outline = &self.ui().outline;
        let mut updating = false;
        // Rows that come back and were open when they left.
        let mut reopen = Vec::new();
        let selected = self
            .selected_row()
            .map(|row| (row, self.project_holding(row)));
        self.sync_children(None, false, &mut updating, &mut reopen);

        // Children the outline has loaded, in two passes: all removals first,
        // so a pid that moves to another group or project (a reused pid, an
        // `exec`, a change of folder) is never in two places at once.
        // Groups go before projects: removing a project row unloads it.
        {
            let mut guard = self.ivars().state.borrow_mut();
            let state = &mut *guard;
            state.loaded.clear();
            state.loaded.extend(state.children.keys().copied());
            state
                .loaded
                .sort_by_key(|row| matches!(row, Row::Project(_)));
        }
        for removals_only in [true, false] {
            let loaded = self.state().loaded.len();
            for index in 0..loaded {
                let parent = self.state().loaded[index];
                if self.state().children.contains_key(&parent) {
                    self.sync_children(Some(parent), removals_only, &mut updating, &mut reopen);
                }
            }
        }

        if updating {
            outline.endUpdates();
        }
        for row in reopen {
            let item = self.ivars().state.borrow_mut().item(row);
            // SAFETY: the item is a row of this outline, just inserted.
            unsafe { outline.expandItem(Some(&item)) };
        }
        // Moving to another parent is a removal and an insertion, which
        // drops the selection.
        if let Some((row, from)) = selected
            && self.selected_row().is_none()
        {
            self.select_row(row);
            // A closed project hides it: its row stands for it. The project
            // is not opened, as the user did not ask for it.
            if self.selected_row().is_none()
                && let Row::Process(pid) = row
            {
                let state = self.state();
                let into = state
                    .monitor
                    .moved_into(pid, from, &state.filter, state.hidden);
                drop(state);
                if let Some(project) = into {
                    self.select_row(Row::Project(project));
                }
            }
        }
    }

    /// The project whose row the outline shows `row` under.
    fn project_holding(&self, row: Row) -> Option<ProjectId> {
        let item = self.ivars().state.borrow_mut().item(row);
        // SAFETY: the item is a row of this outline.
        let parent = unsafe { self.ui().outline.parentForItem(Some(&item)) }?;
        match Row::from_item(&parent)? {
            Row::Project(id) => Some(id),
            _ => None,
        }
    }

    /// Turns the rows shown under `parent`, or at the top level, into the
    /// wanted ones, or only removes those not wanted. Rows to expand again
    /// are added to `reopen`.
    fn sync_children(
        &self,
        parent: Option<Row>,
        removals_only: bool,
        updating: &mut bool,
        reopen: &mut Vec<Row>,
    ) {
        let outline = &self.ui().outline;
        let (count, parent_item) = {
            let mut guard = self.ivars().state.borrow_mut();
            let state = &mut *guard;
            state.wanted_rows(parent);
            let shown = match parent {
                None => &state.root,
                Some(parent) => &state.children[&parent],
            };
            state.differ.diff(shown, &state.next_rows, &mut state.ops);
            if removals_only {
                state.ops.retain(|op| matches!(op, Op::Remove(_)));
            }
            (state.ops.len(), parent.map(|parent| state.item(parent)))
        };
        for index in 0..count {
            let op = self.state().ops[index];
            if let Op::Remove(at) = op {
                let row = {
                    let state = self.state();
                    parent.map_or(&state.root, |parent| &state.children[&parent])[at]
                };
                self.note_removal(row);
            }
            {
                let mut guard = self.ivars().state.borrow_mut();
                let state = &mut *guard;
                if let Op::Insert(_, row) = op
                    && state.expansion.show(row)
                {
                    reopen.push(row);
                }
                match parent {
                    None => op.apply(&mut state.root),
                    Some(parent) => {
                        if let Some(shown) = state.children.get_mut(&parent) {
                            op.apply(shown);
                        }
                    }
                }
            }
            if !*updating {
                outline.beginUpdates();
                *updating = true;
            }
            apply(
                outline,
                op,
                parent_item.as_ref().map(|item| {
                    let item: &AnyObject = item;
                    item
                }),
            );
            self.ivars().steps.set(self.ivars().steps.get() + 1);
        }
    }

    /// The outline forgets the children and the expansion of a row it
    /// removes, and of the projects inside it: remembers what was open.
    fn note_removal(&self, row: Row) {
        if matches!(row, Row::Process(_)) {
            return;
        }
        let mut rows = self.state().loaded_projects(row);
        rows.push(row);
        for row in rows {
            let item = self.ivars().state.borrow_mut().item(row);
            // SAFETY: the item is a row of this outline.
            let expanded = unsafe { self.ui().outline.isItemExpanded(Some(&item)) };
            let mut state = self.ivars().state.borrow_mut();
            state.children.remove(&row);
            let by_search = state.auto_expanded.contains(&row);
            state.expansion.hide(row, expanded, by_search);
        }
    }

    /// Opens the projects of a group that were open when it left the table.
    fn reopen_projects(&self, group: Row) {
        let items: Vec<_> = {
            let mut guard = self.ivars().state.borrow_mut();
            let state = &mut *guard;
            let mut projects = state.loaded_projects(group);
            projects.retain(|&row| state.expansion.show(row));
            projects.into_iter().map(|row| state.item(row)).collect()
        };
        for item in items {
            // SAFETY: the item is a row of this outline.
            unsafe { self.ui().outline.expandItem(Some(&item)) };
        }
    }

    fn selected_row(&self) -> Option<Row> {
        let outline = &self.ui().outline;
        let row = outline.selectedRow();
        if row < 0 {
            return None;
        }
        Row::from_item(&*outline.itemAtRow(row)?)
    }

    /// Selects `row` if the outline shows it.
    fn select_row(&self, row: Row) {
        let outline = &self.ui().outline;
        let item = self.ivars().state.borrow_mut().item(row);
        // SAFETY: the item belongs to this outline.
        let index = unsafe { outline.rowForItem(Some(&item)) };
        if index >= 0 {
            let indexes = NSIndexSet::indexSetWithIndex(index as usize);
            outline.selectRowIndexes_byExtendingSelection(&indexes, false);
        }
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
            self.record_history(&summary);
            window::show_graph_history(&bar);
        }
    }

    /// While searching, opens the groups and projects shown only for some of
    /// their processes, so the matches are visible; closes them again after.
    fn expand_search_matches(&self) {
        let outline = &self.ui().outline;
        let previous = std::mem::take(&mut self.ivars().state.borrow_mut().auto_expanded);
        for row in previous.into_iter().rev() {
            let item = {
                let mut state = self.ivars().state.borrow_mut();
                let shown = state.root.contains(&row)
                    || state.children.values().any(|rows| rows.contains(&row));
                if !shown {
                    continue;
                }
                state.item(row)
            };
            // SAFETY: the item is a row of this outline.
            unsafe { outline.collapseItem(Some(&item)) };
        }
        if self.state().filter.is_empty() {
            return;
        }
        let groups = self.state().root.clone();
        for group in groups {
            if self.expand_search_match(group) {
                // Loaded by now: the group is open.
                let projects = self.state().loaded_projects(group);
                for project in projects {
                    self.expand_search_match(project);
                }
            }
        }
    }

    /// Opens `row` if the search shows it only for some of its processes;
    /// returns whether it does. A row the user had open stays theirs.
    fn expand_search_match(&self, row: Row) -> bool {
        let outline = &self.ui().outline;
        let item = {
            let mut guard = self.ivars().state.borrow_mut();
            let state = &mut *guard;
            let by_name = match row {
                Row::Group(id) => state.monitor.group_name_matches(id, &state.filter),
                Row::Project(id) => state.monitor.project_name_matches(id, &state.filter),
                Row::Process(_) => true,
            };
            if by_name {
                return false;
            }
            state.item(row)
        };
        // SAFETY: the item is a row of this outline.
        if !unsafe { outline.isItemExpanded(Some(&item)) } {
            self.ivars().state.borrow_mut().auto_expanded.push(row);
            // SAFETY: as above.
            unsafe { outline.expandItem(Some(&item)) };
        }
        true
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
        {
            // The first machine CPU, disk, network or energy sample after another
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
    fn persist_columns(&self) {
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
        let ui = self.ui();
        let outline = &ui.outline;
        let selected = self.selected_row();
        let mut expanded = Vec::new();
        for row in 0..outline.numberOfRows() {
            let Some(item) = outline.itemAtRow(row) else {
                continue;
            };
            if let Some(row @ (Row::Group(_) | Row::Project(_))) = Row::from_item(&item) {
                // SAFETY: the item belongs to this outline.
                if unsafe { outline.isItemExpanded(Some(&item)) } {
                    expanded.push(row);
                }
            }
        }
        let scroll = ui.scroll.contentView().bounds().origin;
        OutlineState {
            selected,
            expanded,
            scroll,
        }
    }

    /// Puts back the selection, expanded groups and scroll position after a
    /// view switch.
    fn restore_outline(&self, saved: OutlineState) {
        let ui = self.ui();
        let outline = &ui.outline;
        // In the order of the table, so a group opens before its projects.
        for row in saved.expanded {
            let item = self.state().items.get(&row).cloned();
            let Some(item) = item else {
                continue;
            };
            // SAFETY: the item belongs to this outline.
            let row = unsafe { outline.rowForItem(Some(&item)) };
            // SAFETY: as above.
            if row >= 0 && !unsafe { outline.isItemExpanded(Some(&item)) } {
                // SAFETY: as above.
                unsafe { outline.expandItem(Some(&item)) };
            }
        }
        if let Some(row) = saved.selected {
            self.select_row(row);
        }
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

/// What the outline shows that must survive a view switch.
#[derive(Clone)]
struct OutlineState {
    selected: Option<Row>,
    expanded: Vec<Row>,
    scroll: NSPoint,
}

/// Width of the toolbar's search field, in points.
const SEARCH_WIDTH: f64 = 180.0;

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

fn filter_menu_item(mtm: MainThreadMarker, title: &str, action: Sel) -> Retained<NSMenuItem> {
    // SAFETY: `action` takes a single sender argument.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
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

fn abandoned_tooltip(count: usize) -> String {
    format!(
        "Quit {count} abandoned {}…",
        if count == 1 { "process" } else { "processes" }
    )
}

fn apply<T>(outline: &NSOutlineView, op: Op<T>, parent: Option<&AnyObject>) {
    let none = NSTableViewAnimationOptions::EffectNone;
    // SAFETY: `parent` is a row of this outline (or nil for the root) and
    // the indexes follow the lists the data source reports.
    unsafe {
        match op {
            Op::Remove(index) => outline.removeItemsAtIndexes_inParent_withAnimation(
                &NSIndexSet::indexSetWithIndex(index),
                parent,
                none,
            ),
            Op::Insert(index, _) => outline.insertItemsAtIndexes_inParent_withAnimation(
                &NSIndexSet::indexSetWithIndex(index),
                parent,
                none,
            ),
            Op::Move { from, to } => outline.moveItemAtIndex_inParent_toIndex_inParent(
                from as NSInteger,
                parent,
                to as NSInteger,
                parent,
            ),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::shown_age;

    #[test]
    fn shown_age_changes_only_with_its_text() {
        assert_eq!(shown_age(59), 59);
        assert_eq!(shown_age(61), shown_age(119));
        assert_ne!(shown_age(119), shown_age(120));
        assert_eq!(shown_age(3_600), shown_age(7_199));
        assert_eq!(shown_age(86_400), shown_age(172_799));
    }
}
