//! Information sheet for a process or a group row.
//!
//! The sheet is attached to the main window and updates its live figures on
//! every sample while it is open. While it is open the sample also reads the
//! usage figures the sheet shows, even in a view that does not display them.
//! Anything macOS only discloses for the current user, and the extra reads
//! (arguments, parent and responsible process, start time), are read only for
//! the row whose sheet is open.

use std::cell::Cell;

use block2::RcBlock;
use libc::pid_t;
use monirust::containers::{ContainerId, StackId};
use monirust::disk;
use monirust::format::{Cpu, CpuTime, MISSING, Memory};
use monirust::group::Kind;
use monirust::known::{self, Known};
use monirust::lang::Text;
use monirust::manual;
use monirust::monitor::{Filter, GroupId, Monitor, Needs, ProjectId};
use monirust::sys::{self, Identity};
use monirust::texts;
use objc2::rc::Retained;
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBorderType, NSButton, NSColor, NSEventModifierFlags,
    NSFont, NSFontWeight, NSFontWeightRegular, NSFontWeightSemibold, NSLineBreakMode,
    NSModalResponse, NSPasteboard, NSPasteboardTypeString, NSScrollView, NSTextAlignment,
    NSTextField, NSView, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSDate, NSDateFormatter, NSDateFormatterStyle,
    NSOperationQueue, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string,
};

use super::controller::Controller;
use super::lang::ns;
use super::quit;
use super::rows::Row;
use super::web;

const WIDTH: f64 = 600.0;
const MARGIN: f64 = 24.0;
const LABEL_WIDTH: f64 = 140.0;
const GAP: f64 = 12.0;
const VALUE_WIDTH: f64 = WIDTH - 2.0 * MARGIN - LABEL_WIDTH - GAP;
const TOP_MARGIN: f64 = 16.0;
const BOTTOM_MARGIN: f64 = 16.0;
const TITLE_HEIGHT: f64 = 20.0;
const SUBTITLE_HEIGHT: f64 = 16.0;
const STATUS_HEIGHT: f64 = 17.0;
const SECTION_HEIGHT: f64 = 16.0;
const ROW_GAP: f64 = 2.0;
const SECTION_GAP: f64 = 12.0;
const BUTTON_HEIGHT: f64 = 28.0;
const BUTTON_GAP: f64 = 8.0;
const BUTTON_TOP_GAP: f64 = 14.0;
/// Taller content (long arguments, for example) scrolls inside the sheet.
const MAX_HEIGHT: f64 = 560.0;
const FIELDS_BOTTOM_PADDING: f64 = 4.0;
/// Fixed space above the scrollable fields: button row, gap and bottom margin.
const BUTTON_AREA: f64 = BUTTON_TOP_GAP + BUTTON_HEIGHT + BOTTOM_MARGIN;
/// Top of the optional status line, directly under the subtitle.
const STATUS_TOP: f64 = TOP_MARGIN + TITLE_HEIGHT + 2.0 + SUBTITLE_HEIGHT + 4.0;
/// Height added to the fields when the exit status line is shown.
const STATUS_BAND: f64 = STATUS_HEIGHT + 8.0;

/// The sheet state kept in the controller while it is attached.
pub struct Sheet {
    id: u64,
    window: Retained<NSWindow>,
    row: Row,
    target: Target,
    live: Vec<(LiveField, Retained<NSTextField>)>,
    status: Retained<NSTextField>,
    document: Retained<NSView>,
    scroll: Retained<NSScrollView>,
    content_view: Retained<NSView>,
    title: Retained<NSTextField>,
    subtitle_view: Retained<NSView>,
    fields_height: f64,
    /// The field that waits for the system manual, and its label.
    from_manual: Option<(Retained<NSTextField>, Retained<NSTextField>)>,
    quit_button: Retained<NSButton>,
    sections: Vec<SectionRefs>,
    finder_path: Option<String>,
    search_name: Option<String>,
    exit_message: Text,
    decimal: char,
    exited: bool,
}

enum Target {
    Process {
        pid: pid_t,
        identity: Identity,
        /// Wall-clock start time, nanoseconds since the Unix epoch.
        start_unix_ns: Option<u64>,
    },
    /// The apps with only extensions running.
    Extensions,
    Group {
        id: GroupId,
    },
    Project {
        id: ProjectId,
    },
    Container {
        id: ContainerId,
    },
    Stack {
        id: StackId,
    },
}

struct SectionRefs {
    title: Text,
    fields: Vec<(Text, Retained<NSTextField>)>,
}

#[derive(Clone, Copy)]
enum LiveField {
    /// What the process is called, which a helper changes when the one that
    /// started it exits.
    Name,
    /// The same with its PID, where it is responsible for itself.
    NameAndPid,
    Cpu,
    CpuTime,
    Memory,
    Threads,
    RunningTime,
    Processes,
    GroupCpu,
    GroupMemory,
    GroupCpuTime,
    ContainerState,
}

struct FieldData {
    label: Text,
    value: String,
    live: Option<LiveField>,
    numeric: bool,
    /// A sentence, which wraps between words.
    prose: bool,
}

struct SectionData {
    title: Text,
    fields: Vec<FieldData>,
}

struct Content {
    title: String,
    subtitle: String,
    sections: Vec<SectionData>,
    target: Target,
    finder_path: Option<String>,
    exit_message: Text,
    /// Program to look up in the system manual.
    ask_manual: Option<String>,
}

thread_local! {
    static NEXT_SHEET: Cell<u64> = const { Cell::new(1) };
}

fn next_id() -> u64 {
    NEXT_SHEET.with(|next| {
        let id = next.get();
        next.set(id + 1);
        id
    })
}

impl Sheet {
    /// Figures the sheet still shows live, or `None` once it shows an exit.
    pub(super) fn live_needs(&self) -> Option<Needs> {
        // It shows no figures of a container.
        let figures = !matches!(self.target, Target::Container { .. } | Target::Stack { .. });
        sheet_needs(self.exited).filter(|_| figures)
    }
}

/// Figures the sheet shows live that the current view might not read.
/// These come from the usage read every view already takes. Thread counts are
/// not requested here: `sys::threads` is read only for the sheet's process
/// when the current view does not already read them.
fn needs() -> Needs {
    Needs {
        cpu: true,
        cpu_time: true,
        memory: true,
        ..Needs::NONE
    }
}

fn sheet_needs(exited: bool) -> Option<Needs> {
    (!exited).then(needs)
}

/// Opens the sheet for the selected row, if there is one.
pub fn open_selected(controller: &Controller) {
    let row = {
        let outline = &controller.ui().outline;
        single_row(outline, outline.selectedRow())
    };
    if let Some(row) = row {
        open(controller, row);
    }
}

/// Opens the sheet for the clicked row, else the selected one.
pub fn open_clicked(controller: &Controller) {
    let row = {
        let outline = &controller.ui().outline;
        let clicked = outline.clickedRow();
        if clicked >= 0 {
            single_row(outline, clicked)
        } else {
            single_row(outline, outline.selectedRow())
        }
    };
    if let Some(row) = row {
        open(controller, row);
    }
}

/// Opens the sheet for a double-clicked row. A double click on a group's
/// disclosure triangle keeps expanding or collapsing it.
pub fn open_double_click(controller: &Controller) {
    let outline = &controller.ui().outline;
    let index = outline.clickedRow();
    let Some(row) = single_row(outline, index) else {
        return;
    };
    if row.opens()
        && let Some(event) = NSApplication::sharedApplication(controller.mtm()).currentEvent()
        && matches!(
            event.r#type(),
            objc2_app_kit::NSEventType::LeftMouseDown | objc2_app_kit::NSEventType::LeftMouseUp
        )
    {
        let point = outline.convertPoint_fromView(event.locationInWindow(), None);
        let cell = outline.frameOfOutlineCellAtRow(index);
        let in_cell = point.x >= cell.origin.x
            && point.x <= cell.origin.x + cell.size.width
            && point.y >= cell.origin.y
            && point.y <= cell.origin.y + cell.size.height;
        if in_cell {
            return;
        }
    }
    open(controller, row);
}

/// Whether Get Info can run on the selected row right now.
pub fn can_open_selected(controller: &Controller) -> bool {
    if controller.ui().window.attachedSheet().is_some() {
        return false;
    }
    let outline = &controller.ui().outline;
    single_row(outline, outline.selectedRow()).is_some_and(|row| exists(controller, row))
}

/// Whether Get Info can run on the clicked (or selected) row right now.
pub fn can_open_clicked(controller: &Controller) -> bool {
    if controller.ui().window.attachedSheet().is_some() {
        return false;
    }
    let outline = &controller.ui().outline;
    let index = if outline.clickedRow() >= 0 {
        outline.clickedRow()
    } else {
        outline.selectedRow()
    };
    single_row(outline, index).is_some_and(|row| exists(controller, row))
}

fn single_row(outline: &objc2_app_kit::NSOutlineView, index: isize) -> Option<Row> {
    if index < 0 {
        return None;
    }
    let item = outline.itemAtRow(index)?;
    Row::from_item(&item)
}

/// Whether there is something to say of `row`: of what is left of a virtual
/// machine there is no more than its tooltip.
fn exists(controller: &Controller, row: Row) -> bool {
    !matches!(row, Row::Machine(_)) && controller.state().exists(row)
}

fn open(controller: &Controller, row: Row) {
    let window = &controller.ui().window;
    if window.attachedSheet().is_some() || !exists(controller, row) {
        return;
    }
    let Some((sheet, ask_manual)) = sheet_of(controller, row) else {
        return;
    };
    let id = sheet.id;
    let sheet_window = sheet.window.clone();
    controller.info_mut(|slot| *slot = Some(sheet));
    // The current view may not read every figure the sheet shows; sample
    // them now through the same keep-rates/timer logic as a view switch
    // before showing the sheet's first values.
    controller.refresh_for_display_change();

    let this = controller.retain();
    let handler = RcBlock::new(move |_response: NSModalResponse| {
        this.info_mut(|slot| {
            if slot.as_ref().is_some_and(|sheet| sheet.id == id) {
                *slot = None;
            }
        });
    });
    controller
        .sheet_window()
        .beginSheet_completionHandler(&sheet_window, Some(&handler));
    if let Some(name) = ask_manual {
        read_manual(id, name);
    }
}

/// The sheet of `row`, not on screen yet, and the program to look up in the
/// system manual for it.
fn sheet_of(controller: &Controller, row: Row) -> Option<(Sheet, Option<String>)> {
    let content = build_content(controller, row)?;
    let ask_manual = content.ask_manual.clone();
    Some((build_sheet(controller, content, row), ask_manual))
}

/// What the sheet of `row` says after a sample, and its buttons, without
/// showing it. For `tests/window.rs`.
#[cfg(test)]
#[allow(dead_code)]
pub fn preview(controller: &Controller, row: Row) -> Option<(String, Vec<String>)> {
    let (sheet, _) = sheet_of(controller, row)?;
    let buttons = sheet.content_view.subviews();
    let buttons = buttons
        .iter()
        .filter_map(|view| view.downcast::<NSButton>().ok())
        .map(|button| button.title().to_string())
        .collect();
    controller.info_mut(|slot| *slot = Some(sheet));
    controller.refresh();
    let sheet = controller.info_mut(Option::take)?;
    Some((sheet_text(&sheet), buttons))
}

/// Looks `name` up in the system manual, off the main thread, and shows the
/// answer in sheet `id` if it is still open.
fn read_manual(id: u64, name: String) {
    std::thread::spawn(move || {
        let answer = manual::describe(&name).map_or_else(
            || texts::NOT_KNOWN.to_string(),
            |found| texts::manual_says(found.text, found.page),
        );
        let on_main = RcBlock::new(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let Some(controller) = NSApplication::sharedApplication(mtm)
                .delegate()
                .and_then(|delegate| delegate.downcast::<Controller>().ok())
            else {
                return;
            };
            controller.info_mut(|slot| {
                if let Some(sheet) = slot.as_mut().filter(|sheet| sheet.id == id) {
                    sheet.show_manual(&answer);
                }
            });
        });
        // SAFETY: the block owns only text; the queue copies it and runs it
        // on the main thread.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
    });
}

/// Sends the Close action to the sheet.
pub fn close(controller: &Controller) {
    let window = controller.info_mut(|slot| slot.as_ref().map(|sheet| sheet.window.clone()));
    if let Some(window) = window
        && let Some(parent) = window.sheetParent()
    {
        parent.endSheet(&window);
    }
}

/// Shows the executable or app bundle in Finder.
pub fn show_in_finder(controller: &Controller) {
    let path =
        controller.info_mut(|slot| slot.as_ref().and_then(|sheet| sheet.finder_path.clone()));
    let Some(path) = path else {
        return;
    };
    // Said to be a folder or not here, as finding out would look at the disk,
    // and what is there now can lead to where macOS asks the user about.
    let folder = controller.info_mut(|slot| {
        slot.as_ref()
            .is_some_and(|sheet| !matches!(sheet.target, Target::Process { .. }))
    });
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path), folder);
    let urls = NSArray::from_retained_slice(&[url]);
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
}

/// Opens a web search for the sheet's row in the default browser, leaving
/// the sheet open.
pub fn search_web(controller: &Controller) {
    let name =
        controller.info_mut(|slot| slot.as_ref().and_then(|sheet| sheet.search_name.clone()));
    if let Some(name) = name {
        web::open_name(&name);
    }
}

/// Copies every field, with its section and label, as plain text.
pub fn copy(controller: &Controller) {
    let text = controller.info_mut(|slot| slot.as_ref().map(sheet_text));
    if let Some(text) = text {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        pasteboard.setString_forType(&NSString::from_str(&text), unsafe {
            NSPasteboardTypeString
        });
    }
}

fn sheet_text(sheet: &Sheet) -> String {
    let mut text = String::new();
    for (index, section) in sheet.sections.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(section.title.get());
        text.push('\n');
        for (label, field) in &section.fields {
            text.push_str(label.get());
            text.push_str(": ");
            text.push_str(&field.stringValue().to_string());
            text.push('\n');
        }
    }
    text
}

/// Closes the sheet and opens the existing quit confirmation for its row.
pub fn quit(controller: &Controller) {
    let Some(row) = controller.info_mut(|slot| slot.as_ref().map(|sheet| sheet.row)) else {
        return;
    };
    close(controller);
    quit::confirm_row(controller, row);
}

/// Updates the live fields of the open sheet, or marks it exited.
pub fn update(controller: &Controller) {
    controller.info_mut(|slot| {
        let Some(sheet) = slot.as_mut() else {
            return;
        };
        if sheet.exited {
            return;
        }
        let state = controller.state();
        let alive = match sheet.target {
            Target::Process { pid, identity, .. } => state
                .monitor
                .process(pid)
                .is_some_and(|process| process.identity == identity),
            Target::Extensions => state.exists(Row::Extensions),
            Target::Group { id } => state.monitor.group(id).is_some(),
            Target::Project { id } => state.monitor.project(id).is_some(),
            Target::Container { id } => state.exists(Row::Container(id)),
            Target::Stack { id } => state.exists(Row::Stack(id)),
        };
        if !alive {
            sheet.exited = true;
            let message = sheet.exit_message;
            sheet.show_exit_status(message.get());
            sheet.quit_button.setEnabled(false);
            return;
        }
        let decimal = sheet.decimal;
        for (kind, field) in &sheet.live {
            let value = live_value(&state, &sheet.target, *kind, decimal);
            if field.stringValue().to_string() != value {
                field.setStringValue(&NSString::from_str(&value));
                field.setTextColor(Some(&value_color(&value)));
            }
        }
        if matches!(sheet.target, Target::Process { .. }) {
            let name = live_value(&state, &sheet.target, LiveField::Name, decimal);
            if sheet.title.stringValue().to_string() != name {
                let name = NSString::from_str(&name);
                sheet.title.setStringValue(&name);
                sheet.window.setTitle(&name);
            }
        }
        let can_quit = quit::can_quit_row(controller, sheet.row);
        sheet.quit_button.setEnabled(can_quit);
    });
}

fn live_value(
    state: &super::controller::State,
    target: &Target,
    field: LiveField,
    decimal: char,
) -> String {
    match target {
        Target::Process {
            pid, start_unix_ns, ..
        } => {
            let process = state.monitor.process(*pid);
            let name = process.map_or(MISSING, |process| process.display_name());
            match field {
                LiveField::Name => name.to_owned(),
                LiveField::NameAndPid => format!("{name} (PID {pid})"),
                LiveField::Cpu => format_cpu(decimal, process.and_then(|process| process.cpu)),
                LiveField::CpuTime => process
                    .and_then(|process| process.cpu_time)
                    .map_or_else(|| MISSING.to_owned(), |time| format_cpu_time(time, decimal)),
                LiveField::Memory => {
                    format_memory(decimal, process.and_then(|process| process.memory))
                }
                LiveField::Threads => process
                    .and_then(|process| process.threads)
                    .or_else(|| sys::threads(*pid))
                    .map_or_else(|| MISSING.to_owned(), |count| count.to_string()),
                LiveField::RunningTime => start_unix_ns
                    .and_then(|start| {
                        sys::now_unix_ns()
                            .map(|now| format_duration(now.saturating_sub(start) / 1_000_000_000))
                    })
                    .unwrap_or_else(|| MISSING.to_owned()),
                LiveField::Processes
                | LiveField::GroupCpu
                | LiveField::GroupMemory
                | LiveField::GroupCpuTime => summed_value(state, target, field, decimal),
                LiveField::ContainerState => MISSING.to_owned(),
            }
        }
        // The last one known says nothing once the engine stops answering.
        Target::Container { id } => state
            .containers
            .container(*id)
            .filter(|_| state.containers.is_live())
            .map_or_else(
                || MISSING.to_owned(),
                |container| container_state(container.reading.paused).to_string(),
            ),
        Target::Stack { .. } => MISSING.to_owned(),
        Target::Extensions | Target::Group { .. } | Target::Project { .. } => {
            summed_value(state, target, field, decimal)
        }
    }
}

/// A figure of a row that sums others.
fn summed_value(
    state: &super::controller::State,
    target: &Target,
    field: LiveField,
    decimal: char,
) -> String {
    let everything = Filter::default();
    let (figures, members, group) = match target {
        Target::Extensions => {
            let mut apps = state.monitor.groups().filter(|group| group.only_extensions);
            // All of them are apps, so one says which option hides them.
            let first = apps.next();
            let members = first.into_iter().chain(apps);
            (
                state.monitor.extension_figures(state.hidden),
                members.map(|group| group.members.len()).sum(),
                first,
            )
        }
        Target::Project { id } => {
            let project = state.monitor.project(*id);
            (
                state
                    .monitor
                    .visible_project_figures(*id, &everything, state.hidden),
                project.map_or(0, |project| project.members.len()),
                project.and_then(|project| state.monitor.group(project.group)),
            )
        }
        Target::Group { id } => {
            let group = state.monitor.group(*id);
            (
                state
                    .monitor
                    .visible_group_figures(*id, &everything, state.hidden),
                group.map_or(0, |group| group.members.len()),
                group,
            )
        }
        Target::Process { pid, .. } => {
            let process = state.monitor.process(*pid);
            (
                state.monitor.visible_held_figures(*pid, state.hidden),
                process.map_or(0, |process| 1 + process.held.len()),
                process.and_then(|process| state.monitor.group(process.group)),
            )
        }
        Target::Container { .. } | Target::Stack { .. } => (None, 0, None),
    };
    match field {
        LiveField::Processes => group.map_or_else(
            || MISSING.to_owned(),
            |group| {
                let visible = figures.map_or(0, |figures| figures.members);
                // The macOS group is hidden whole by Hide macOS
                // Processes; other groups lose Apple-signed members
                // to Hide Apple Apps.
                let option = if group.kind() == Kind::System {
                    texts::HIDE_MACOS
                } else {
                    texts::HIDE_APPLE
                };
                group_processes_text(members, visible, option)
            },
        ),
        LiveField::GroupCpu => {
            format_cpu(decimal, figures.and_then(|figures| figures.readable_cpu()))
        }
        LiveField::GroupMemory => format_memory(
            decimal,
            figures.and_then(|figures| figures.readable_memory()),
        ),
        LiveField::GroupCpuTime => figures
            .and_then(|figures| figures.readable_cpu_time())
            .map_or_else(|| MISSING.to_owned(), |time| format_cpu_time(time, decimal)),
        _ => MISSING.to_owned(),
    }
}

fn format_cpu(decimal: char, cpu: Option<f32>) -> String {
    let mut out = String::new();
    match cpu {
        Some(cpu) => Cpu::new(cpu).write(&mut out, decimal),
        None => out.push_str(MISSING),
    }
    out
}

fn format_memory(decimal: char, bytes: Option<u64>) -> String {
    let mut out = String::new();
    match bytes {
        Some(bytes) => Memory::new(bytes).write(&mut out, decimal),
        None => out.push_str(MISSING),
    }
    out
}

fn build_content(controller: &Controller, row: Row) -> Option<Content> {
    let state = controller.state();
    match row {
        Row::Process(pid) | Row::Holder(pid) => {
            let process = state.monitor.process(pid)?;
            let identity = process.identity;
            let group = state.monitor.group(process.group);
            let app_name =
                group.map_or_else(|| MISSING.to_owned(), |group| group.shown_name.to_string());
            let path = process.path.clone();
            let bundle = path.as_deref().and_then(enclosing_bundle);
            let (bundle_id, version) = bundle.map_or((None, None), bundle_info);
            let start_unix_ns = sys::start_time(pid);
            let started = start_unix_ns.map_or_else(|| MISSING.to_owned(), started_text);
            let parent = describe_process(controller, parent_pid(pid));
            let responsible_pid = sys::responsibility(pid);
            let mut responsible = field(
                texts::RESPONSIBLE_PROCESS,
                describe_process(controller, responsible_pid),
            );
            if responsible_pid == Some(pid) {
                responsible.live = Some(LiveField::NameAndPid);
            }
            let mut name = field(texts::NAME, process.display_name().to_owned());
            name.live = Some(LiveField::Name);
            let user = sys::user_name(process.uid).unwrap_or_else(|| process.uid.to_string());
            let arguments = sys::arguments(pid)
                .filter(|arguments| !arguments.is_empty())
                .map_or_else(
                    || MISSING.to_owned(),
                    |arguments| format_arguments(&arguments),
                );
            let signature = signature_text(&state.monitor, path.as_deref());
            let finder_path = path.clone().filter(|path| is_there(path));
            let target = Target::Process {
                pid,
                identity,
                start_unix_ns,
            };
            let project = process
                .project
                .and_then(|id| state.monitor.project(id))
                .map_or_else(|| MISSING.to_owned(), |project| project.name.clone());
            let of_macos = group.is_some_and(|group| group.kind() == Kind::System);
            let (what_it_does, ask_manual) =
                what_it_does(process.known, of_macos, pid, &process.name, path.as_deref()).unzip();
            let ask_manual = ask_manual.flatten();
            let holds = matches!(row, Row::Holder(_));
            let mut sections = vec![
                SectionData {
                    title: texts::IDENTITY,
                    fields: vec![
                        name,
                        number(texts::PID, pid.to_string()),
                        field(texts::APP, app_name),
                        field(
                            if of_macos {
                                texts::AREA
                            } else {
                                texts::PROJECT
                            },
                            project,
                        ),
                        field(texts::PARENT_PROCESS, parent),
                        responsible,
                        field(texts::USER, user),
                        field(
                            texts::EXECUTABLE_PATH,
                            path.clone().unwrap_or_else(|| MISSING.to_owned()),
                        ),
                        field(texts::ARGUMENTS, arguments),
                        field(texts::STARTED, started),
                        live(texts::RUNNING_TIME, LiveField::RunningTime),
                    ],
                },
                SectionData {
                    title: texts::PROVENANCE,
                    fields: vec![
                        field(texts::SIGNATURE, signature),
                        field(
                            texts::BUNDLE_IDENTIFIER,
                            bundle_id.unwrap_or_else(|| MISSING.to_owned()),
                        ),
                        field(
                            texts::VERSION,
                            version.unwrap_or_else(|| MISSING.to_owned()),
                        ),
                    ],
                },
                SectionData {
                    title: if holds {
                        texts::USAGE_OF_PROCESS
                    } else {
                        texts::USAGE
                    },
                    fields: vec![
                        live(texts::CPU_PERCENT, LiveField::Cpu),
                        live(texts::CPU_TIME, LiveField::CpuTime),
                        live(texts::MEMORY, LiveField::Memory),
                        live(texts::THREADS, LiveField::Threads),
                    ],
                },
            ];
            if let Some(branch) = process.branch() {
                // After the project.
                let branch = field(texts::BRANCH, branch.to_owned());
                sections[0].fields.insert(4, branch);
            }
            if let Some(text) = what_it_does {
                // After the name.
                let mut what_it_does = field(texts::WHAT_IT_DOES, text.to_string());
                what_it_does.prose = true;
                sections[0].fields.insert(1, what_it_does);
            }
            if holds {
                sections.push(usage_section(texts::USAGE_WITH_STARTED));
            }
            Some(Content {
                title: process.display_name().to_owned(),
                subtitle: texts::PROCESS.to_string(),
                sections,
                target,
                finder_path,
                exit_message: texts::PROCESS_EXITED,
                ask_manual,
            })
        }
        Row::Project(id) => {
            let project = state.monitor.project(id)?;
            let app = state.monitor.group(project.group)?.shown_name.clone();
            let folder = project
                .repository()
                .map(|repository| repository.folder.clone());
            let mut identity = vec![
                field(texts::NAME, project.name.clone()),
                field(texts::APP, app.to_string()),
            ];
            if let Some(folder) = &folder {
                identity.push(field(texts::FOLDER, folder.clone()));
            }
            Some(Content {
                title: project.name.clone(),
                subtitle: match project.area() {
                    Some(_) => texts::AREA,
                    None => texts::PROJECT,
                }
                .to_string(),
                sections: vec![
                    SectionData {
                        title: texts::IDENTITY,
                        fields: identity,
                    },
                    usage_section(texts::USAGE),
                ],
                target: Target::Project { id },
                finder_path: folder,
                exit_message: texts::PROCESSES_EXITED,
                ask_manual: None,
            })
        }
        Row::Container(id) => {
            let container = state.containers.container(id)?;
            let stack = container.stack.and_then(|id| state.containers.stack(id));
            let reading = &container.reading;
            let mut fields = vec![
                field(texts::NAME, reading.name.clone()),
                field(texts::IMAGE, reading.image.clone()),
            ];
            if let Some(stack) = stack {
                fields.push(field(texts::PROJECT, stack.name.clone()));
                if let Some(folder) = &stack.compose.folder {
                    fields.push(field(texts::FOLDER, folder.clone()));
                }
            }
            fields.push(live(texts::STATE, LiveField::ContainerState));
            Some(Content {
                title: container.name.clone(),
                subtitle: texts::CONTAINER.to_string(),
                sections: vec![SectionData {
                    title: texts::IDENTITY,
                    fields,
                }],
                target: Target::Container { id },
                finder_path: None,
                exit_message: texts::CONTAINER_GONE,
                ask_manual: None,
            })
        }
        Row::Stack(id) => {
            let stack = state.containers.stack(id)?;
            // The name Compose has for it, which the row may not show.
            let mut fields = vec![
                field(texts::NAME, stack.name.clone()),
                field(texts::PROJECT, stack.compose.project.clone()),
            ];
            if let Some(folder) = &stack.compose.folder {
                fields.push(field(texts::FOLDER, folder.clone()));
            }
            Some(Content {
                title: stack.name.clone(),
                subtitle: texts::PROJECT.to_string(),
                sections: vec![SectionData {
                    title: texts::IDENTITY,
                    fields,
                }],
                target: Target::Stack { id },
                finder_path: None,
                exit_message: texts::CONTAINERS_GONE,
                ask_manual: None,
            })
        }
        Row::Machine(_) => None,
        Row::Extensions => {
            let mut what_it_is = field(texts::WHAT_IT_IS, texts::EXTENSIONS_ARE.to_string());
            what_it_is.prose = true;
            Some(Content {
                title: texts::EXTENSIONS.to_string(),
                subtitle: texts::APP_GROUP.to_string(),
                sections: vec![
                    SectionData {
                        title: texts::IDENTITY,
                        fields: vec![
                            field(texts::NAME, texts::EXTENSIONS.to_string()),
                            what_it_is,
                        ],
                    },
                    usage_section(texts::USAGE),
                ],
                target: Target::Extensions,
                finder_path: None,
                exit_message: texts::EXTENSIONS_GONE,
                ask_manual: None,
            })
        }
        Row::Group(id) => {
            let group = state.monitor.group(id)?;
            let kind = group.kind();
            let bundle = group.key.bundle().map(str::to_owned);
            let (bundle_id, version) = bundle.as_deref().map_or((None, None), bundle_info);
            let signature = signature_text(&state.monitor, bundle.as_deref());
            let finder_path = bundle.clone().filter(|path| is_there(path));
            let subtitle = match kind {
                Kind::App => texts::APPLICATION,
                Kind::System => texts::MACOS_GROUP,
                Kind::Other => texts::PROGRAM_GROUP,
            };
            let target = Target::Group { id };
            let sections = vec![
                SectionData {
                    title: texts::IDENTITY,
                    fields: vec![
                        field(texts::NAME, group.shown_name.to_string()),
                        field(
                            texts::BUNDLE_PATH,
                            bundle.unwrap_or_else(|| MISSING.to_owned()),
                        ),
                    ],
                },
                SectionData {
                    title: texts::PROVENANCE,
                    fields: vec![
                        field(texts::SIGNATURE, signature),
                        field(
                            texts::BUNDLE_IDENTIFIER,
                            bundle_id.unwrap_or_else(|| MISSING.to_owned()),
                        ),
                        field(
                            texts::VERSION,
                            version.unwrap_or_else(|| MISSING.to_owned()),
                        ),
                    ],
                },
                usage_section(texts::USAGE),
            ];
            let exit_message = match kind {
                Kind::App => texts::APP_EXITED,
                _ => texts::PROCESSES_EXITED,
            };
            Some(Content {
                title: group.shown_name.to_string(),
                subtitle: subtitle.to_string(),
                sections,
                target,
                finder_path,
                exit_message,
                ask_manual: None,
            })
        }
    }
}

fn container_state(paused: bool) -> Text {
    if paused {
        texts::PAUSED
    } else {
        texts::RUNNING
    }
}

/// What to say a process does, and the program to look up in the system manual
/// when there is no explanation of ours. Outside the macOS group only ours is
/// shown.
fn what_it_does(
    known: Option<&Known>,
    of_macos: bool,
    pid: pid_t,
    name: &str,
    path: Option<&str>,
) -> Option<(Text, Option<String>)> {
    Some(match known {
        Some(known) => (known.text, None),
        None if !of_macos => return None,
        None if known::is_apples(pid, name, path) => (texts::READING_MANUAL, Some(name.to_owned())),
        None => (texts::NOT_KNOWN, None),
    })
}

/// Summed usage of a row that holds others.
fn usage_section(title: Text) -> SectionData {
    SectionData {
        title,
        fields: vec![
            live(texts::PROCESSES, LiveField::Processes),
            live(texts::CPU_PERCENT, LiveField::GroupCpu),
            live(texts::CPU_TIME, LiveField::GroupCpuTime),
            live(texts::MEMORY, LiveField::GroupMemory),
        ],
    }
}

fn field(label: Text, value: String) -> FieldData {
    FieldData {
        label,
        value,
        live: None,
        numeric: false,
        prose: false,
    }
}

fn number(label: Text, value: String) -> FieldData {
    FieldData {
        label,
        value,
        live: None,
        numeric: true,
        prose: false,
    }
}

fn live(label: Text, live: LiveField) -> FieldData {
    FieldData {
        label,
        value: String::new(),
        live: Some(live),
        numeric: true,
        prose: false,
    }
}

fn parent_pid(pid: pid_t) -> Option<pid_t> {
    sys::short_info(pid)
        .map(|info| info.ppid)
        .filter(|&ppid| ppid > 0)
}

fn describe_process(controller: &Controller, pid: Option<pid_t>) -> String {
    let Some(pid) = pid else {
        return MISSING.to_owned();
    };
    let state = controller.state();
    let name = state
        .monitor
        .process(pid)
        .map(|process| process.display_name().to_owned())
        .or_else(|| sys::short_info(pid).map(|info| info.name));
    match name {
        Some(name) if !name.is_empty() => format!("{name} (PID {pid})"),
        _ => format!("PID {pid}"),
    }
}

/// Innermost bundle (`.app`, `.xpc` or `.appex`) containing `path`, if any,
/// so an app's helpers report their own bundle rather than the host app.
fn enclosing_bundle(path: &str) -> Option<&str> {
    [".app/", ".xpc/", ".appex/"]
        .into_iter()
        .filter_map(|extension| path.rfind(extension).map(|index| (index, extension)))
        .max_by_key(|&(index, _)| index)
        .map(|(index, extension)| &path[..index + extension.len() - 1])
}

/// Who signed what is at `path`, or "—" where the disk may not be read.
fn signature_text(monitor: &Monitor, path: Option<&str>) -> String {
    path.and_then(|path| monitor.signature(path))
        .map_or_else(|| MISSING.to_owned(), |signature| signature.describe())
}

/// Whether `path` is seen to exist, which it is not where the disk may not be
/// read.
fn is_there(path: &str) -> bool {
    disk::readable(path).is_some_and(|path| path.exists())
}

fn bundle_info(path: &str) -> (Option<String>, Option<String>) {
    if !disk::may_read_declaration(path) {
        return (None, None);
    }
    #[expect(clippy::disallowed_methods, reason = "cleared above")]
    let Some(bundle) = NSBundle::bundleWithPath(&NSString::from_str(path)) else {
        return (None, None);
    };
    // Without the translations, which are more files that could be links.
    let info = bundle.infoDictionary();
    let string_key = |key: &NSString| -> Option<String> {
        let value = info.as_ref()?.objectForKey(key)?;
        let text = value.downcast_ref::<NSString>()?.to_string();
        (!text.is_empty()).then_some(text)
    };
    let id = string_key(ns_string!("CFBundleIdentifier"));
    let version = string_key(ns_string!("CFBundleShortVersionString"))
        .or_else(|| string_key(ns_string!("CFBundleVersion")));
    (id, version)
}

fn started_text(start_unix_ns: u64) -> String {
    let date = NSDate::dateWithTimeIntervalSince1970(start_unix_ns as f64 / 1_000_000_000.0);
    NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
        &date,
        NSDateFormatterStyle::MediumStyle,
        NSDateFormatterStyle::MediumStyle,
    )
    .to_string()
}

/// Group process count as the row reports it, naming the members `option`
/// leaves out of the summed usage.
fn group_processes_text(members: usize, visible: usize, option: Text) -> String {
    let hidden = members.saturating_sub(visible);
    if hidden > 0 {
        texts::hidden_by(hidden, visible, option)
    } else {
        visible.to_string()
    }
}

fn format_arguments(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quotes an argument shell-style when it is empty or contains whitespace or
/// quotes, so it cannot be mistaken for several arguments.
fn quote_argument(argument: &str) -> String {
    let needs_quotes = argument.is_empty()
        || argument
            .chars()
            .any(|character| character.is_whitespace() || character == '\'' || character == '"');
    if !needs_quotes {
        return argument.to_owned();
    }
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('\'');
    for character in argument.chars() {
        if character == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}

/// Compact duration such as `3d 4h 5m` or `2m 3s`.
fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds % 86_400 / 3_600;
    let minutes = seconds % 3_600 / 60;
    let secs = seconds % 60;
    if days > 0 {
        texts::days(days, hours, minutes)
    } else if hours > 0 {
        texts::hours(hours, minutes, secs)
    } else if minutes > 0 {
        texts::minutes(minutes, secs)
    } else {
        texts::seconds(secs)
    }
}

/// CPU time in the `h:mm:ss.cc` or `m:ss.cc` form, with the locale separator,
/// using the table's rounding and formatter.
fn format_cpu_time(ns: u64, decimal: char) -> String {
    let mut out = String::new();
    CpuTime::new(ns).write(&mut out, decimal);
    out
}

impl Sheet {
    /// Shows the exit status line under the subtitle and grows the sheet for
    /// it, scrolling if the sheet reaches its maximum height. If the sheet is
    /// already attached the resize is applied to the attached window.
    fn show_exit_status(&mut self, message: &str) {
        self.status.setStringValue(&NSString::from_str(message));
        self.grow(STATUS_BAND);
        let new_fields_height = self.fields_height;
        if new_fields_height > MAX_HEIGHT - BUTTON_AREA {
            self.scroll_to(0.0);
        }
        self.title.setFrameOrigin(NSPoint::new(
            MARGIN,
            new_fields_height - TOP_MARGIN - TITLE_HEIGHT,
        ));
        self.subtitle_view.setFrameOrigin(NSPoint::new(
            MARGIN,
            new_fields_height - (STATUS_TOP - SUBTITLE_HEIGHT - 4.0) - SUBTITLE_HEIGHT,
        ));
        self.status.setFrame(NSRect::new(
            NSPoint::new(MARGIN, new_fields_height - STATUS_TOP - STATUS_HEIGHT),
            NSSize::new(WIDTH - 2.0 * MARGIN, STATUS_HEIGHT),
        ));
        self.status.setHidden(false);
    }

    /// Shows what the system manual said in the field that waits for it.
    fn show_manual(&mut self, answer: &str) {
        let Some((label, value)) = self.from_manual.take() else {
            return;
        };
        value.setStringValue(&NSString::from_str(answer));
        let row = value.frame();
        let height = text_height(&value, VALUE_WIDTH).max(row.size.height);
        let added = height - row.size.height;
        if added <= 0.0 {
            return;
        }
        // Frames count from the bottom: what is above the row moves up.
        for view in self.document.subviews() {
            let origin = view.frame().origin;
            if origin.y > row.origin.y {
                view.setFrameOrigin(NSPoint::new(origin.x, origin.y + added));
            }
        }
        for field in [label, value] {
            field.setFrameSize(NSSize::new(field.frame().size.width, height));
        }
        let from_top = self.scrolled();
        self.grow(added);
        self.scroll_to(from_top);
    }

    /// How far down the fields are scrolled.
    fn scrolled(&self) -> f64 {
        let visible = self.scroll.contentView().bounds();
        self.fields_height - visible.size.height - visible.origin.y
    }

    /// Scrolls so that `from_top` of the fields is hidden above.
    fn scroll_to(&self, from_top: f64) {
        let clip = self.scroll.contentView();
        let below = self.fields_height - self.scroll.frame().size.height;
        clip.scrollToPoint(NSPoint::new(0.0, (below - from_top).max(0.0)));
        self.scroll.reflectScrolledClipView(&clip);
    }

    /// Makes room for `added` more height of fields, up to the maximum height
    /// of the sheet.
    fn grow(&mut self, added: f64) {
        self.fields_height += added;
        let visible_height = self.fields_height.min(MAX_HEIGHT - BUTTON_AREA);
        let total_height = visible_height + BUTTON_AREA;
        self.document
            .setFrameSize(NSSize::new(WIDTH, self.fields_height));
        self.scroll.setFrame(NSRect::new(
            NSPoint::new(0.0, BUTTON_AREA),
            NSSize::new(WIDTH, visible_height),
        ));
        self.scroll
            .setHasVerticalScroller(self.fields_height > visible_height);
        self.content_view
            .setFrameSize(NSSize::new(WIDTH, total_height));
        self.window.setContentSize(NSSize::new(WIDTH, total_height));
    }
}

// --- Sheet construction -----------------------------------------------------

struct Placed {
    view: Retained<NSView>,
    x: f64,
    top: f64,
    width: f64,
    height: f64,
}

fn build_sheet(controller: &Controller, content: Content, row: Row) -> Sheet {
    let mtm = controller.mtm();
    let mut placed: Vec<Placed> = Vec::new();
    let mut top = TOP_MARGIN;

    let title = label_field(&content.title, mtm);
    title.setFont(Some(&system_font(15.0, unsafe { NSFontWeightSemibold })));
    title.setTextColor(Some(&NSColor::labelColor()));
    title.setSelectable(true);
    placed.push(Placed {
        view: as_view(title.clone()),
        x: MARGIN,
        top,
        width: WIDTH - 2.0 * MARGIN,
        height: TITLE_HEIGHT,
    });
    top += TITLE_HEIGHT + 2.0;

    let subtitle = label_field(&content.subtitle, mtm);
    subtitle.setFont(Some(&system_font(12.0, unsafe { NSFontWeightRegular })));
    subtitle.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let subtitle_view = as_view(subtitle);
    placed.push(Placed {
        view: subtitle_view.clone(),
        x: MARGIN,
        top,
        width: WIDTH - 2.0 * MARGIN,
        height: SUBTITLE_HEIGHT,
    });
    top += SUBTITLE_HEIGHT + 4.0;

    let status = label_field("", mtm);
    status.setFont(Some(&system_font(12.0, unsafe { NSFontWeightRegular })));
    status.setTextColor(Some(&NSColor::labelColor()));
    status.setSelectable(true);
    status.setHidden(true);
    status.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)));

    let mut sections_refs = Vec::with_capacity(content.sections.len());
    let mut live_fields = Vec::new();
    let mut from_manual = None;
    for (section_index, section) in content.sections.iter().enumerate() {
        if section_index > 0 {
            top += SECTION_GAP - ROW_GAP;
        }
        let header = label_field(section.title.get(), mtm);
        header.setFont(Some(&system_font(11.0, unsafe { NSFontWeightSemibold })));
        header.setTextColor(Some(&NSColor::secondaryLabelColor()));
        placed.push(Placed {
            view: as_view(header),
            x: MARGIN,
            top,
            width: WIDTH - 2.0 * MARGIN,
            height: SECTION_HEIGHT,
        });
        top += SECTION_HEIGHT + 6.0;

        let mut field_refs = Vec::with_capacity(section.fields.len());
        for (field_index, data) in section.fields.iter().enumerate() {
            if field_index > 0 {
                top += ROW_GAP;
            }
            // A live figure fits in a line; a live name may not.
            let one_line = data.live.is_some() && data.numeric;
            let value = value_field(&data.value, one_line, data.numeric, mtm);
            if data.prose {
                value.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
            }
            let value_height = text_height(&value, VALUE_WIDTH);
            let label = label_field(data.label.get(), mtm);
            label.setAlignment(NSTextAlignment::Right);
            label.setFont(Some(&system_font(12.0, unsafe { NSFontWeightRegular })));
            label.setTextColor(Some(&NSColor::secondaryLabelColor()));
            if data.prose && content.ask_manual.is_some() {
                from_manual = Some((label.clone(), value.clone()));
            }
            let row_height = value_height.max(17.0);
            placed.push(Placed {
                view: as_view(label),
                x: MARGIN,
                top,
                width: LABEL_WIDTH,
                height: row_height,
            });
            placed.push(Placed {
                view: as_view(value.clone()),
                x: MARGIN + LABEL_WIDTH + GAP,
                top,
                width: VALUE_WIDTH,
                height: row_height,
            });
            field_refs.push((data.label, value.clone()));
            if let Some(kind) = data.live {
                live_fields.push((kind, value));
            }
            top += row_height;
        }
        sections_refs.push(SectionRefs {
            title: section.title,
            fields: field_refs,
        });
    }

    top += FIELDS_BOTTOM_PADDING;
    let fields_height = top;
    let max_fields_height = MAX_HEIGHT - BUTTON_AREA;
    let scrolls = fields_height > max_fields_height;
    let visible_fields_height = if scrolls {
        max_fields_height
    } else {
        fields_height
    };
    let total_height = visible_fields_height + BUTTON_AREA;

    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, total_height)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the controller's info slot keeps the sheet alive while open.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&content.title));

    let content_view = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, total_height)),
    );
    let document = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, fields_height)),
    );
    for item in placed {
        let y = fields_height - item.top - item.height;
        item.view.setFrame(NSRect::new(
            NSPoint::new(item.x, y),
            NSSize::new(item.width, item.height),
        ));
        document.addSubview(&item.view);
    }
    document.addSubview(&as_view(status.clone()));
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(
            NSPoint::new(0.0, BUTTON_AREA),
            NSSize::new(WIDTH, visible_fields_height),
        ),
    );
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(scrolls);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    scroll.setDocumentView(Some(&document));
    if scrolls {
        let clip = scroll.contentView();
        clip.scrollToPoint(NSPoint::new(
            0.0,
            (fields_height - max_fields_height).max(0.0),
        ));
        scroll.reflectScrolledClipView(&clip);
    }
    content_view.addSubview(&scroll);

    let search_name = web::row_name(controller, row);
    let show_button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(texts::SHOW_IN_FINDER),
            Some(controller),
            Some(sel!(showInFinder:)),
            mtm,
        )
    };
    let search_button = search_name.as_ref().map(|_| unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(texts::SEARCH_WEB),
            Some(controller),
            Some(sel!(searchWebFromInfo:)),
            mtm,
        )
    });
    let copy_button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(texts::COPY),
            Some(controller),
            Some(sel!(copyInfo:)),
            mtm,
        )
    };
    let quit_button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(texts::QUIT_MORE),
            Some(controller),
            Some(sel!(quitFromInfo:)),
            mtm,
        )
    };
    let close_button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(texts::CLOSE),
            Some(controller),
            Some(sel!(closeInfo:)),
            mtm,
        )
    };

    show_button.setEnabled(content.finder_path.is_some());
    quit_button.setEnabled(quit::can_quit_row(controller, row));
    close_button.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    close_button.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());

    let mut button_x = MARGIN;
    let mut buttons: Vec<&NSButton> = vec![&show_button];
    if let Some(button) = &search_button {
        buttons.push(button);
    }
    buttons.push(&copy_button);
    buttons.push(&quit_button);
    if matches!(row, Row::Container(_) | Row::Stack(_) | Row::Extensions) {
        // It has no file to show and is not a process to quit.
        buttons = vec![&copy_button];
    }
    for button in buttons {
        button.sizeToFit();
        let width = button.frame().size.width.max(60.0);
        button.setFrame(NSRect::new(
            NSPoint::new(button_x, BOTTOM_MARGIN),
            NSSize::new(width, BUTTON_HEIGHT),
        ));
        content_view.addSubview(button);
        button_x += width + BUTTON_GAP;
    }
    close_button.sizeToFit();
    let close_width = close_button.frame().size.width.max(80.0);
    close_button.setFrame(NSRect::new(
        NSPoint::new(WIDTH - MARGIN - close_width, BOTTOM_MARGIN),
        NSSize::new(close_width, BUTTON_HEIGHT),
    ));
    content_view.addSubview(&close_button);

    window.setContentView(Some(&content_view));

    let decimal = controller.decimal();
    Sheet {
        id: next_id(),
        window,
        row,
        target: content.target,
        live: live_fields,
        status,
        document,
        scroll,
        content_view,
        title,
        subtitle_view,
        fields_height,
        from_manual,
        quit_button,
        sections: sections_refs,
        finder_path: content.finder_path,
        search_name,
        exit_message: content.exit_message,
        decimal,
        exited: false,
    }
}

fn as_view(field: Retained<NSTextField>) -> Retained<NSView> {
    Retained::into_super(Retained::into_super(field))
}

fn label_field(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    field.setUsesSingleLineMode(true);
    field
}

fn value_field(
    text: &str,
    one_line: bool,
    numeric: bool,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = if one_line {
        NSTextField::labelWithString(&NSString::from_str(text), mtm)
    } else {
        NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm)
    };
    // SAFETY: reading an AppKit constant.
    let weight = unsafe { NSFontWeightRegular };
    let font = if numeric {
        NSFont::monospacedDigitSystemFontOfSize_weight(12.0, weight)
    } else {
        NSFont::systemFontOfSize_weight(12.0, weight)
    };
    field.setFont(Some(&font));
    field.setTextColor(Some(&value_color(text)));
    field.setSelectable(true);
    field.setEditable(false);
    field.setBordered(false);
    field.setDrawsBackground(false);
    field.setLineBreakMode(NSLineBreakMode::ByCharWrapping);
    field.setUsesSingleLineMode(false);
    field.setMaximumNumberOfLines(0);
    field.setPreferredMaxLayoutWidth(VALUE_WIDTH);
    field
}

fn value_color(text: &str) -> Retained<NSColor> {
    if text == MISSING {
        NSColor::secondaryLabelColor()
    } else {
        NSColor::labelColor()
    }
}

fn text_height(field: &NSTextField, width: f64) -> f64 {
    let bounds = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, 10_000.0));
    field
        .cell()
        .map_or(17.0, |cell| cell.cellSizeForBounds(bounds).height)
        .max(17.0)
}

fn system_font(size: f64, weight: NSFontWeight) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, weight)
}

#[cfg(test)]
mod tests {
    use monirust::containers::{Entry, Reading};

    use super::*;

    #[test]
    fn the_state_of_a_container_is_not_claimed_once_unknown() {
        let mut state = crate::app::controller::State::new();
        let reading = Reading {
            id: format!("{:064x}", 1),
            name: "db".to_owned(),
            image: "img".to_owned(),
            compose: None,
            service: None,
            paused: false,
            started: None,
            usage: None,
        };
        state.containers.update(Some(vec![reading]));
        let entries = state
            .containers
            .entries(Default::default(), &Default::default());
        let [Entry::Container(id)] = entries[..] else {
            panic!("{entries:?}");
        };
        let shown = |state: &crate::app::controller::State| {
            let target = Target::Container { id };
            live_value(state, &target, LiveField::ContainerState, '.')
        };
        assert_eq!(shown(&state), texts::RUNNING.en);
        // The engine stops answering, and the sheet is still open.
        state.containers.update(None);
        assert_eq!(shown(&state), MISSING);
    }

    #[test]
    fn the_name_of_an_open_sheet_is_the_one_the_table_shows() {
        let mut state = crate::app::controller::State::new();
        state.monitor.refresh(Needs::NONE);
        let pid = std::process::id() as pid_t;
        let process = state.monitor.process(pid).unwrap();
        let name = process.display_name();
        let target = Target::Process {
            pid,
            identity: process.identity,
            start_unix_ns: None,
        };
        let shown = |field| live_value(&state, &target, field, '.');
        assert_eq!(shown(LiveField::Name), name);
        assert_eq!(shown(LiveField::NameAndPid), format!("{name} (PID {pid})"));
    }

    #[test]
    fn the_manual_is_asked_for_only_without_an_explanation_of_ours() {
        let says = |name: &str, path: &str| {
            let known = known::find(50, name, Some(path));
            let (text, ask_manual) = what_it_does(known, true, 50, name, Some(path)).unwrap();
            (text.en, ask_manual)
        };
        let (text, ask_manual) = says("securityd", "/usr/sbin/securityd");
        assert_ne!(text, texts::READING_MANUAL.en);
        assert_eq!(ask_manual, None);
        assert_eq!(
            says("lampd", "/usr/libexec/lampd"),
            (texts::READING_MANUAL.en, Some("lampd".to_owned()))
        );
        // The manual says nothing about a program that is not Apple's.
        assert_eq!(
            says("securityd", "/opt/securityd"),
            (texts::NOT_KNOWN.en, None)
        );
    }

    #[test]
    fn a_process_of_an_app_shows_only_an_explanation_of_ours() {
        let says = |name: &str, path: &str| {
            let known = known::find(50, name, Some(path));
            what_it_does(known, false, 50, name, Some(path))
        };
        let name = "VTDecoderXPCService";
        let (text, ask_manual) = says(name, &format!("/System/Library/{name}")).unwrap();
        assert_eq!(text.en, "Decodes video for apps.");
        assert_eq!(text.es, "Descodifica vídeo para las apps.");
        assert_eq!(ask_manual, None);
        // Neither a row nor the manual, even for a file of Apple's.
        assert!(says("lampd", "/usr/libexec/lampd").is_none());
        assert!(says(name, &format!("/Applications/Lamps.app/{name}")).is_none());
    }

    #[test]
    fn sheet_needs_cover_the_usage_fields_it_shows() {
        let needs = needs();
        assert!(needs.cpu && needs.cpu_time && needs.memory);
        assert!(!needs.threads && !needs.compressed);
        assert!(!needs.system_cpu && !needs.system_memory && !needs.system_threads);
        assert!(sheet_needs(false).is_some());
        assert_eq!(sheet_needs(true), None);
    }

    #[test]
    fn labels_fit_their_column_in_every_language() {
        for text in [
            texts::NAME,
            texts::PID,
            texts::APP,
            texts::PROJECT,
            texts::AREA,
            texts::WHAT_IT_DOES,
            texts::BRANCH,
            texts::PARENT_PROCESS,
            texts::RESPONSIBLE_PROCESS,
            texts::USER,
            texts::EXECUTABLE_PATH,
            texts::ARGUMENTS,
            texts::STARTED,
            texts::RUNNING_TIME,
            texts::SIGNATURE,
            texts::BUNDLE_IDENTIFIER,
            texts::BUNDLE_PATH,
            texts::VERSION,
            texts::FOLDER,
            texts::PROCESSES,
            texts::CPU_TIME,
            texts::MEMORY,
            texts::THREADS,
        ] {
            for label in [text.en, text.es] {
                let width = super::super::lang::text_width(label, 12.0);
                assert!(width + 4.0 <= LABEL_WIDTH, "{label}: {width}");
            }
        }
    }

    #[test]
    fn durations_are_compact_and_readable() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(61), "1m 1s");
        assert_eq!(format_duration(3_661), "1h 1m 1s");
        assert_eq!(format_duration(90_061), "1d 1h 1m");
    }

    #[test]
    fn cpu_time_uses_locale_separator_and_table_rounding() {
        assert_eq!(format_cpu_time(0, '.'), "0:00.00");
        assert_eq!(format_cpu_time(1_234_000_000, '.'), "0:01.23");
        assert_eq!(format_cpu_time(1_235_000_000, '.'), "0:01.24");
        assert_eq!(format_cpu_time(1_234_999_999, '.'), "0:01.23");
        assert_eq!(format_cpu_time(61_500_000_000, ','), "1:01,50");
        assert_eq!(format_cpu_time(3_661_000_000_000, '.'), "1:01:01.00");
    }

    #[test]
    fn group_processes_name_hidden_members() {
        use monirust::lang::{self, Lang};
        assert_eq!(group_processes_text(6, 6, texts::HIDE_APPLE), "6");
        assert_eq!(
            group_processes_text(6, 1, texts::HIDE_APPLE),
            "1 (5 hidden by Hide Apple Apps)"
        );
        assert_eq!(
            group_processes_text(470, 0, texts::HIDE_MACOS),
            "0 (470 hidden by Hide macOS Processes)"
        );
        lang::with(Lang::Es, || {
            assert_eq!(
                group_processes_text(6, 5, texts::HIDE_APPLE),
                "5 (1 oculto por “Ocultar apps de Apple”)"
            );
            assert_eq!(
                group_processes_text(6, 1, texts::HIDE_APPLE),
                "1 (5 ocultos por “Ocultar apps de Apple”)"
            );
        });
    }

    #[test]
    fn arguments_quote_spaces_and_quotes() {
        assert_eq!(
            format_arguments(&[
                "/bin/tool".to_owned(),
                "--flag".to_owned(),
                "/Applications/My App.app".to_owned(),
                "say \"hi\"".to_owned(),
                "it's".to_owned(),
                String::new(),
            ]),
            "/bin/tool --flag '/Applications/My App.app' 'say \"hi\"' 'it'\\''s' ''"
        );
    }

    #[test]
    fn finds_the_enclosing_bundle_path() {
        assert_eq!(
            enclosing_bundle(
                "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"
            ),
            Some("/System/Library/CoreServices/loginwindow.app")
        );
        assert_eq!(
            enclosing_bundle("/Applications/Outer.app/Contents/Helpers/Inner.app/Contents/MacOS/x"),
            Some("/Applications/Outer.app/Contents/Helpers/Inner.app")
        );
        assert_eq!(
            enclosing_bundle(
                "/Applications/Outer.app/Contents/XPCServices/Inner.xpc/Contents/MacOS/Inner"
            ),
            Some("/Applications/Outer.app/Contents/XPCServices/Inner.xpc")
        );
        assert_eq!(
            enclosing_bundle(
                "/System/Library/Frameworks/VideoToolbox.framework/Versions/A/XPCServices/VTDecoderXPCService.xpc/Contents/MacOS/VTDecoderXPCService"
            ),
            Some(
                "/System/Library/Frameworks/VideoToolbox.framework/Versions/A/XPCServices/VTDecoderXPCService.xpc"
            )
        );
        assert_eq!(enclosing_bundle("/bin/ls"), None);
    }

    #[test]
    fn what_may_not_be_read_looks_like_what_cannot() {
        // On a volume that is not the startup disk, and with a `..` so that it
        // does not pass for a part of macOS. Reading it asks for nothing.
        let refused = "/System/Cryptexes/App/../App/System/Applications/Safari.app";
        assert!(std::path::Path::new(refused).exists());
        assert!(!is_there(refused));
        assert_eq!(bundle_info(refused), (None, None));
        let monitor = Monitor::default();
        assert_eq!(signature_text(&monitor, Some(refused)), MISSING);
        assert_eq!(signature_text(&monitor, None), MISSING);

        // The same app as macOS runs it.
        let app = "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app";
        for app in [app, "/Applications/Safari.app"] {
            assert!(is_there(app));
            assert_eq!(bundle_info(app).0.as_deref(), Some("com.apple.Safari"));
            assert_eq!(signature_text(&monitor, Some(app)), "Apple");
        }
    }

    #[test]
    fn reads_bundle_identifier_and_version() {
        let folder = crate::test_folder::TestFolder::new();
        let root = folder.join("Test.app");
        let contents = root.join("Contents");
        let macos = contents.join("MacOS");
        std::fs::create_dir_all(&macos).expect("create bundle dirs");
        std::fs::write(macos.join("Test"), b"binary").expect("write executable");
        std::fs::write(
            contents.join("Info.plist"),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.example.test</string>
  <key>CFBundleShortVersionString</key><string>1.2.3</string>
  <key>CFBundleVersion</key><string>45</string>
</dict></plist>"#,
        )
        .expect("write Info.plist");
        let path = root.to_str().expect("utf-8 path");
        let (id, version) = bundle_info(path);
        assert_eq!(id.as_deref(), Some("com.example.test"));
        assert_eq!(version.as_deref(), Some("1.2.3"));
    }
}
