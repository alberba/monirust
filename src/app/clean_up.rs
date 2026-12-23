//! The clean-up sheet: what was left running, what is unknown and what starts
//! by itself, with a way to quit the first two and to turn off and on what is
//! the user's own.
//!
//! The lists and every rule are the command line's, in [`monirust::cleanup`],
//! [`monirust::startup`] and [`monirust::launch_control`]. Rows are in plain
//! words; paths, labels and signatures are in the details of each. Each section
//! is read once, on a thread of its own, when the sheet opens; Startup is read
//! again after a change.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use block2::RcBlock;
use monirust::cleanup::{self, Item, Key, Report, Subject};
use monirust::lang::Text;
use monirust::launch_control::{self, Action, ActionResult, HomeError};
use monirust::launch_items::{Locked, Refusal};
use monirust::startup::{self, Id, Part, Thing};
use monirust::texts;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSBackingStoreType,
    NSBezelStyle, NSBorderType, NSButton, NSButtonType, NSCellImagePosition, NSColor,
    NSControlSize, NSControlStateValueOff, NSControlStateValueOn, NSControlTextEditingDelegate,
    NSEvent, NSEventModifierFlags, NSFont, NSFontWeightRegular, NSFontWeightSemibold, NSImage,
    NSLineBreakMode, NSModalResponse, NSProgressIndicator, NSProgressIndicatorStyle, NSScrollView,
    NSSegmentSwitchTracking, NSSegmentedControl, NSSwitch, NSTableCellView, NSTableColumn,
    NSTableView, NSTableViewDataSource, NSTableViewDelegate, NSTableViewStyle, NSTextAlignment,
    NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSIndexSet, NSInteger, NSOperationQueue, NSPoint, NSRect, NSSize,
    NSString, ns_string,
};

use super::controller::Controller;
use super::lang::ns;
use super::{quit, reopen, updater};

const WIDTH: f64 = 640.0;
const HEIGHT: f64 = 500.0;
const MARGIN: f64 = 20.0;
const INNER_WIDTH: f64 = WIDTH - 2.0 * MARGIN;
const TITLE_HEIGHT: f64 = 20.0;
const SECTIONS_HEIGHT: f64 = 24.0;
const SECTION_WIDTH: f64 = 176.0;
const GAP: f64 = 8.0;
const BUTTON_HEIGHT: f64 = 28.0;
const BOTTOM: f64 = 16.0;
const LIST_BOTTOM: f64 = BOTTOM + BUTTON_HEIGHT + 12.0;
const TEXT_LINE: f64 = 14.0;
/// Where a checkbox's title starts, and with it the text under it.
const INDENT: f64 = 20.0;
/// The first line of a row and the space around its lines.
const ROW_BASE: f64 = 26.0;
const DETAILS_WIDTH: f64 = 440.0;
/// How often, and how many times, something turned off that is still running
/// is looked at again. macOS gives it 20 seconds unless its file says more.
const STOPPING_WAIT: Duration = Duration::from_secs(4);
const STOPPING_LOOKS: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Leftovers,
    Unknown,
    Startup,
}

impl Section {
    const ALL: [Section; 3] = [Section::Leftovers, Section::Unknown, Section::Startup];

    fn title(self) -> Text {
        match self {
            Section::Leftovers => texts::LEFTOVERS,
            Section::Unknown => texts::UNKNOWN,
            Section::Startup => texts::STARTUP,
        }
    }

    fn info(self) -> Text {
        match self {
            Section::Leftovers => texts::LEFTOVERS_INFO,
            Section::Unknown => texts::UNKNOWN_INFO,
            Section::Startup => texts::STARTUP_INFO,
        }
    }

    /// How many lines its text takes.
    fn info_height(self) -> f64 {
        let lines = match self {
            Section::Leftovers => 3.0,
            Section::Unknown => 2.0,
            Section::Startup => 1.0,
        };
        lines * TEXT_LINE + 2.0
    }

    fn empty(self) -> Text {
        match self {
            Section::Leftovers => texts::NO_LEFTOVERS,
            Section::Unknown => texts::NO_UNKNOWN,
            Section::Startup => texts::NO_STARTUP,
        }
    }
}

/// A list as far as it has been read.
struct List<T> {
    rows: Vec<T>,
    reading: bool,
    error: Option<Text>,
}

impl<T> List<T> {
    fn reading(rows: Vec<T>) -> Self {
        List {
            rows,
            reading: true,
            error: None,
        }
    }

    fn finish(&mut self, read: Result<Vec<T>, Text>) {
        self.reading = false;
        match read {
            Ok(rows) => {
                self.rows = rows;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

/// A row of Startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// Above the user's own things, or above those for the whole Mac.
    Header {
        mine: bool,
    },
    Thing(usize),
    /// A part of an open thing.
    Part(usize, usize),
}

/// The rows of Startup: a header for each block, and the parts of what is open.
fn startup_rows(things: &[Thing], open: &HashSet<Id>) -> Vec<Row> {
    let mut rows = Vec::new();
    if things.is_empty() {
        return rows;
    }
    for mine in [true, false] {
        rows.push(Row::Header { mine });
        for (index, thing) in things.iter().enumerate() {
            if thing.mine != mine {
                continue;
            }
            rows.push(Row::Thing(index));
            if thing.single().is_none() && open.contains(&thing.id) {
                rows.extend((0..thing.parts.len()).map(|part| Row::Part(index, part)));
            }
        }
    }
    rows
}

fn read_installed() -> Result<Vec<Thing>, Text> {
    startup::read_installed().map_err(|error| home_text(&error))
}

/// What is part of macOS; who signed each program only with `signed`, which
/// takes long and stops once the flag in it is set.
fn read_macos(signed: Option<&AtomicBool>) -> Result<Vec<Thing>, Text> {
    match signed {
        Some(cancelled) => startup::read_macos(cancelled),
        None => startup::list_macos(),
    }
    .map_err(|error| home_text(&error))
}

fn home_text(error: &HomeError) -> Text {
    if error.reason == "untrusted_home" {
        texts::HOME_UNTRUSTED
    } else {
        texts::HOME_UNAVAILABLE
    }
}

/// A switch that was pressed, until the list is read again.
#[derive(Debug, Clone)]
struct Change {
    action: Action,
    /// What the user pressed, by its name.
    name: String,
    parts: Vec<Part>,
    /// How many parts it has, changed or not.
    of: usize,
}

impl Change {
    fn run(&self, dry_run: bool) -> Result<Vec<ActionResult>, HomeError> {
        let listed: Vec<_> = self.parts.iter().map(Part::listed).collect();
        launch_control::change_listed(self.action, &listed, dry_run)
    }

    /// What to say when it did not work.
    fn failure_text(&self, results: Option<&Result<Vec<ActionResult>, HomeError>>) -> String {
        let results = match results {
            None => return texts::STATE_NOT_KNOWN.to_string(),
            Some(Err(error)) => return home_text(error).to_string(),
            Some(Ok(results)) => results,
        };
        let failed: Vec<_> = results
            .iter()
            .zip(&self.parts)
            .filter(|(result, _)| result.exit_code != 0)
            .map(|(result, part)| {
                let text = failure_text(result);
                if self.parts.len() > 1 {
                    texts::outcome_line(&part.name, text)
                } else {
                    text
                }
            })
            .collect();
        failed.join("\n\n")
    }
}

/// Whether all of it was changed, or would be.
fn all_done(results: Option<&Result<Vec<ActionResult>, HomeError>>) -> bool {
    matches!(results, Some(Ok(results)) if results.iter().all(|result| result.exit_code == 0))
}

fn failure_text(result: &ActionResult) -> String {
    let text = match result.reason {
        Some("disable_override_set") => texts::ITEM_HALF_OFF,
        Some("enable_override_set") => texts::ITEM_HALF_ON,
        Some("machine_wide" | "apple" | "plist_mismatch") => texts::ITEM_MISMATCH,
        Some("not_found") => texts::ITEM_GONE,
        Some("still_stopping") => texts::ITEM_STILL_STOPPING,
        Some("changed_since_listed") => texts::ITEM_CHANGED,
        Some("unsafe_label") => texts::ITEM_UNSAFE_LABEL,
        _ => texts::ITEM_NOT_CHANGED,
    };
    match &result.detail {
        Some(detail) => format!("{text}\n\n{detail}"),
        None => text.to_string(),
    }
}

// --- Work off the main thread -----------------------------------------------

type Done = Box<dyn FnOnce(Box<dyn std::any::Any>)>;

thread_local! {
    /// The sheet that is open, on the main thread.
    static OPEN: RefCell<Option<Retained<CleanUp>>> = const { RefCell::new(None) };
    /// What to do on the main thread with the result of each piece of work.
    static DONE: RefCell<HashMap<u64, Done>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// Runs `work` on a thread of its own and hands its result to `done` on the
/// main thread; `None` if it panicked or could not start.
fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(Option<T>) + 'static,
) {
    let id = NEXT.replace(NEXT.get() + 1);
    let done: Done = Box::new(move |result| {
        done(
            *result
                .downcast::<Option<T>>()
                .expect("the result of `work`"),
        );
    });
    DONE.with_borrow_mut(|waiting| waiting.insert(id, done));
    let finish = move |result: Option<T>| {
        let result = Cell::new(Some(result));
        let on_main = RcBlock::new(move || {
            let done = DONE.with_borrow_mut(|waiting| waiting.remove(&id));
            if let (Some(done), Some(result)) = (done, result.take()) {
                done(Box::new(result));
            }
        });
        // SAFETY: the block owns a `Send` result, and the queue copies it and
        // runs it once, on the main thread.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
    };
    let thread = std::thread::Builder::new().spawn(move || {
        autoreleasepool(|_| finish(catch_unwind(AssertUnwindSafe(work)).ok()));
    });
    if thread.is_err() {
        let done = DONE.with_borrow_mut(|waiting| waiting.remove(&id));
        if let Some(done) = done {
            done(Box::new(None::<T>));
        }
    }
}

/// Runs `f` on `sheet` if it is still the one that is open.
fn if_open(sheet: &Retained<CleanUp>, f: impl FnOnce(&CleanUp)) {
    let open = OPEN.with_borrow(|open| {
        open.as_ref()
            .is_some_and(|open| std::ptr::eq(&**open, &**sheet))
    });
    if open {
        f(sheet);
    }
}

// --- Opening ----------------------------------------------------------------

/// Whether the command can open the sheet now. While a clean-up is still
/// quitting what was ticked, a second one waits.
pub fn can_open(controller: &Controller) -> bool {
    !controller.is_cleaning_up() && controller.ui().window.attachedSheet().is_none()
}

/// Opens the sheet with the abandoned processes, already known, and starts
/// reading the rest.
pub fn open(controller: &Controller) {
    if !can_open(controller) {
        return;
    }
    let abandoned = {
        let state = controller.state();
        cleanup::abandoned(
            &state.monitor,
            state.monitor.abandoned_processes(state.hidden),
        )
    };
    let sheet = CleanUp::new(controller, abandoned.clone());
    let forced = abandoned.clone();
    OPEN.set(Some(sheet.clone()));

    let this = sheet.clone();
    in_background(cleanup::read_candidates, move |read| {
        if_open(&this, |sheet| {
            let read = read
                .map(|candidates| cleanup::leftovers(abandoned, candidates))
                .ok_or(texts::CLEAN_UP_NOT_READ);
            sheet.ivars().leftovers.borrow_mut().finish(read);
            sheet.show(Section::Leftovers);
        });
    });
    let this = sheet.clone();
    in_background(cleanup::read_unknown, move |read| {
        if_open(&this, |sheet| {
            let read = read
                .map(|unknown| cleanup::unknown_rows(unknown, &forced))
                .ok_or(texts::CLEAN_UP_NOT_READ);
            sheet.ivars().unknown.borrow_mut().finish(read);
            sheet.show(Section::Unknown);
        });
    });
    sheet.read_startup(None);
    sheet.read_macos(false);

    let closing = sheet.clone();
    let handler = RcBlock::new(move |_response: NSModalResponse| {
        closing.ivars().closed.store(true, Ordering::Relaxed);
        if_open(&closing, |_| OPEN.set(None));
    });
    controller
        .ui()
        .window
        .beginSheet_completionHandler(sheet.window(), Some(&handler));
}

/// Quits what was ticked, off the main thread, and then says what happened.
fn quit_ticked(controller: &Controller, items: Vec<Item>) {
    if items.is_empty() || controller.is_cleaning_up() {
        return;
    }
    // The latest order wins: an app that was to be opened again stays closed.
    reopen::drop_if(controller, |pid, identity| {
        items.iter().any(|item| item.includes(pid, identity))
    });
    let ignored = controller.state().monitor.ignored().clone();
    controller.set_cleaning_up(true);
    let this = controller.retain();
    in_background(
        move || cleanup::quit(&items, &ignored),
        move |reports| {
            this.set_cleaning_up(false);
            this.refresh_soon();
            show_reports(&this, reports.as_deref());
        },
    );
}

fn show_reports(controller: &Controller, reports: Option<&[Report]>) {
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&ns(texts::CLEAN_UP_DONE));
    match reports {
        Some(reports) => {
            let lines: Vec<String> = reports.iter().map(report_line).collect();
            alert.setAccessoryView(Some(&quit::line_list(controller, &lines, DETAILS_WIDTH)));
        }
        None => alert.setInformativeText(&ns(texts::CLEAN_UP_CUT_SHORT)),
    }
    alert.addButtonWithTitle(&ns(texts::OK));
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
}

fn report_line(report: &Report) -> String {
    let process = &report.process;
    let what = format!("{} (PID {})", process.name, process.pid);
    texts::outcome_line(what, report.outcome.text())
}

// --- The table --------------------------------------------------------------

define_class!(
    // SAFETY: NSTableView allows subclassing and `Table` does not implement
    // Drop.
    #[unsafe(super(NSTableView))]
    #[thread_kind = MainThreadOnly]
    struct Table;

    impl Table {
        /// The space bar ticks the selected row or presses its switch; the
        /// arrows to the sides open and close it, or go to another section.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            const SPACE: u16 = 49;
            const LEFT: u16 = 123;
            const RIGHT: u16 = 124;
            let modifiers = NSEventModifierFlags::Command
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Control;
            let sheet = OPEN.with_borrow(Clone::clone);
            if let Some(sheet) = sheet
                && !event.modifierFlags().intersects(modifiers)
            {
                match event.keyCode() {
                    SPACE => return sheet.press(self.selectedRow()),
                    LEFT => return sheet.go(false),
                    RIGHT => return sheet.go(true),
                    _ => {}
                }
            }
            // SAFETY: forwarding to the superclass implementation.
            let _: () = unsafe { msg_send![super(self), keyDown: event] };
        }

        /// Command-I shows the details of the selected row, as Get Info does in
        /// the window.
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            let modifiers = NSEventModifierFlags::Command
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Shift;
            let is_info = event.modifierFlags() & modifiers == NSEventModifierFlags::Command
                && event
                    .charactersIgnoringModifiers()
                    .is_some_and(|key| key.to_string() == "i");
            let sheet = OPEN.with_borrow(Clone::clone).filter(|_| is_info);
            if let Some(sheet) = &sheet {
                sheet.show_details(self.selectedRow());
            }
            // SAFETY: forwarding to the superclass implementation.
            sheet.is_some() || unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

struct Views {
    window: Retained<NSWindow>,
    scroll: Retained<NSScrollView>,
    sections: Retained<NSSegmentedControl>,
    info: Retained<NSTextField>,
    spinner: Retained<NSProgressIndicator>,
    table: Retained<Table>,
    /// In place of an empty list.
    empty: Retained<NSTextField>,
    ticked: Retained<NSTextField>,
    quit: Retained<NSButton>,
    close: Retained<NSButton>,
}

struct Ivars {
    controller: Retained<Controller>,
    views: OnceCell<Views>,
    section: Cell<Section>,
    leftovers: RefCell<List<Item>>,
    unknown: RefCell<List<Item>>,
    startup: RefCell<List<Thing>>,
    /// What Startup lists of macOS, which takes longer and does not change.
    macos: RefCell<List<Thing>>,
    /// Whether it is being read who signed the programs of macOS, or has been.
    /// Only for a user who opens that row.
    signing: Cell<bool>,
    signed: Cell<bool>,
    /// Stops what is still being read once the sheet has closed.
    closed: Arc<AtomicBool>,
    /// The things of Startup whose parts are shown.
    open: RefCell<HashSet<Id>>,
    /// The rows of Startup, as the table has them.
    rows: RefCell<Vec<Row>>,
    /// By process and not by row: one that is in both lists is ticked in both.
    ticks: RefCell<HashSet<Key>>,
    /// The switch that was pressed; no other can be until the list is read.
    changing: RefCell<Option<Change>>,
    /// How many more times what is still stopping is looked at, and whether the
    /// next one is on its way.
    looks: Cell<u32>,
    waiting: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `CleanUp` does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct CleanUp;

    impl CleanUp {
        #[unsafe(method(selectSection:))]
        fn select_section(&self, sender: &NSSegmentedControl) {
            let index = usize::try_from(sender.selectedSegment()).unwrap_or(0);
            if let Some(&section) = Section::ALL.get(index) {
                self.select(section);
            }
        }

        #[unsafe(method(pressRow:))]
        fn press_row(&self, sender: &NSButton) {
            self.press(sender.tag());
        }

        #[unsafe(method(pressSwitch:))]
        fn press_switch(&self, sender: &NSSwitch) {
            self.press_startup(sender.tag());
        }

        #[unsafe(method(openRow:))]
        fn open_row(&self, sender: &NSButton) {
            self.toggle_open(sender.tag());
        }

        #[unsafe(method(showDetails:))]
        fn details_pressed(&self, sender: &NSButton) {
            self.show_details(sender.tag());
        }

        #[unsafe(method(closeSheet:))]
        fn close_sheet(&self, _sender: Option<&AnyObject>) {
            self.close();
        }

        #[unsafe(method(quitTicked:))]
        fn quit_ticked(&self, _sender: Option<&AnyObject>) {
            let items = self.ticked_items();
            if !items.is_empty() {
                self.close();
                quit_ticked(&self.ivars().controller, items);
            }
        }
    }

    unsafe impl NSObjectProtocol for CleanUp {}

    unsafe impl NSControlTextEditingDelegate for CleanUp {}

    unsafe impl NSTableViewDataSource for CleanUp {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn number_of_rows(&self, _table: &NSTableView) -> NSInteger {
            self.count() as NSInteger
        }
    }

    unsafe impl NSTableViewDelegate for CleanUp {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn view_for_row(
            &self,
            table: &NSTableView,
            _column: Option<&NSTableColumn>,
            row: NSInteger,
        ) -> Option<Retained<NSView>> {
            self.cell(table, row)
        }

        #[unsafe(method(tableView:heightOfRow:))]
        fn height_of_row(&self, _table: &NSTableView, row: NSInteger) -> f64 {
            self.row_height(row)
        }

        #[unsafe(method(tableView:shouldSelectRow:))]
        fn should_select_row(&self, _table: &NSTableView, row: NSInteger) -> bool {
            self.can_select(row)
        }
    }
);

impl CleanUp {
    fn new(controller: &Controller, abandoned: Vec<Item>) -> Retained<Self> {
        let mtm = controller.mtm();
        let ticks = abandoned
            .iter()
            .filter(|item| item.starts_ticked())
            .map(Item::key)
            .collect();
        let this = Self::alloc(mtm).set_ivars(Ivars {
            controller: controller.retain(),
            views: OnceCell::new(),
            section: Cell::new(Section::Leftovers),
            leftovers: RefCell::new(List::reading(abandoned)),
            unknown: RefCell::new(List::reading(Vec::new())),
            startup: RefCell::new(List::reading(Vec::new())),
            ticks: RefCell::new(ticks),
            macos: RefCell::new(List::reading(Vec::new())),
            signing: Cell::new(false),
            signed: Cell::new(false),
            closed: Arc::default(),
            open: RefCell::default(),
            rows: RefCell::default(),
            changing: RefCell::new(None),
            looks: Cell::new(0),
            waiting: Cell::new(false),
        });
        // SAFETY: NSObject's `init` has this signature.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let views = this.build(mtm);
        assert!(this.ivars().views.set(views).is_ok());
        for section in Section::ALL {
            this.show(section);
        }
        this
    }

    fn views(&self) -> &Views {
        self.ivars().views.get().expect("built with the sheet")
    }

    fn window(&self) -> &NSWindow {
        &self.views().window
    }

    fn close(&self) {
        let window = self.window();
        if let Some(parent) = window.sheetParent() {
            parent.endSheet(window);
        }
    }

    fn items(&self, section: Section) -> &RefCell<List<Item>> {
        match section {
            Section::Unknown => &self.ivars().unknown,
            Section::Leftovers | Section::Startup => &self.ivars().leftovers,
        }
    }

    /// Rows, whether they are still being read, and what went wrong.
    fn status(&self, section: Section) -> (usize, bool, Option<Text>) {
        if section == Section::Startup {
            let list = self.ivars().startup.borrow();
            let macos = self.ivars().macos.borrow();
            let reading = list.reading || macos.reading;
            (list.rows.len(), reading, list.error.or(macos.error))
        } else {
            let list = self.items(section).borrow();
            (list.rows.len(), list.reading, list.error)
        }
    }

    fn count(&self) -> usize {
        match self.ivars().section.get() {
            Section::Startup => self.ivars().rows.borrow().len(),
            section => self.items(section).borrow().rows.len(),
        }
    }

    /// Reads what is installed, again after a change. Then what is shown must be
    /// what was changed, and what has not stopped yet is looked at again.
    fn read_startup(&self, changed: Option<Change>) {
        let this = self.retain();
        in_background(read_installed, move |read| {
            if_open(&this, |sheet| {
                let read = read.unwrap_or(Err(texts::CLEAN_UP_NOT_READ));
                let left = match (&changed, &read) {
                    (Some(change), Ok(now)) => {
                        startup::unchanged(change.action, &change.parts, now)
                    }
                    _ => Vec::new(),
                };
                sheet.ivars().changing.replace(None);
                sheet.show_installed(read);
                if let Some(change) = changed.filter(|_| !left.is_empty()) {
                    let names: Vec<_> = left.iter().map(|part| part.name.as_str()).collect();
                    let info = texts::still_as_it_was(names.join(", "));
                    sheet.say_unchanged(&change, &info);
                }
                sheet.watch_stopping();
            });
        });
    }

    fn show_installed(&self, mut read: Result<Vec<Thing>, Text>) {
        if let Ok(things) = &mut read {
            things.extend(self.ivars().macos.borrow().rows.iter().cloned());
        }
        self.ivars().startup.borrow_mut().finish(read);
        self.show(Section::Startup);
    }

    /// Looks again every so often, for a time from now, while something that
    /// was turned off is still running: macOS stops it by force in the end.
    fn watch_stopping(&self) {
        self.ivars().looks.set(STOPPING_LOOKS);
        self.look_again();
    }

    fn look_again(&self) {
        let ivars = self.ivars();
        let looks = ivars.looks.get();
        let is_stopping = self
            .ivars()
            .startup
            .borrow()
            .rows
            .iter()
            .any(|thing| thing.mine && thing.parts.iter().any(Part::is_stopping));
        if !is_stopping || looks == 0 || ivars.waiting.get() {
            return;
        }
        ivars.looks.set(looks - 1);
        ivars.waiting.set(true);
        let this = self.retain();
        in_background(
            || {
                std::thread::sleep(STOPPING_WAIT);
                read_installed()
            },
            move |read| {
                if_open(&this, |sheet| {
                    sheet.ivars().waiting.set(false);
                    // What a pressed switch asks about stays as it is.
                    let is_changing = sheet.ivars().changing.borrow().is_some();
                    if let Some(Ok(things)) = read.filter(|_| !is_changing) {
                        sheet.show_installed(Ok(things));
                    }
                    sheet.look_again();
                });
            },
        );
    }

    /// Lists what is part of macOS, or finds out who signed it.
    fn read_macos(&self, signed: bool) {
        let closed = self.ivars().closed.clone();
        let this = self.retain();
        in_background(
            move || read_macos(signed.then_some(&*closed)),
            move |read| {
                if_open(&this, |sheet| {
                    let ivars = sheet.ivars();
                    let read = read.unwrap_or(Err(texts::CLEAN_UP_NOT_READ));
                    if signed {
                        ivars.signing.set(false);
                        ivars.signed.set(read.is_ok());
                    }
                    if !signed || read.is_ok() {
                        let mut macos = ivars.macos.borrow_mut();
                        macos.finish(read);
                        let mut startup = ivars.startup.borrow_mut();
                        // Goes last, as in the order of `startup::things`. If
                        // the rest is not there yet, it brings this in.
                        if !startup.reading && startup.error.is_none() {
                            startup.rows.retain(|thing| thing.id != Id::MacOs);
                            startup.rows.extend(macos.rows.iter().cloned());
                        }
                    }
                    sheet.show(Section::Startup);
                });
            },
        );
    }

    /// Opens or closes the selected row of Startup, or else goes to the section
    /// on that side.
    fn go(&self, right: bool) {
        if self.open_or_close(right) {
            return;
        }
        let current = Section::ALL
            .iter()
            .position(|&section| section == self.ivars().section.get());
        let step = if right { 1 } else { -1 };
        let next = current.and_then(|current| current.checked_add_signed(step));
        if let Some(&section) = next.and_then(|next| Section::ALL.get(next)) {
            self.select(section);
        }
    }

    fn select(&self, section: Section) {
        self.ivars().section.set(section);
        self.show(section);
        self.select_row(0);
        self.views().table.scrollRowToVisible(0);
    }

    fn can_select(&self, row: NSInteger) -> bool {
        self.ivars().section.get() != Section::Startup
            || !matches!(self.startup_row(row), Some(Row::Header { .. }))
    }

    /// Selects `row`, or the nearest there is, as the keyboard acts on it.
    fn select_row(&self, row: NSInteger) {
        let count = self.count() as NSInteger;
        let row = row.clamp(0, (count - 1).max(0));
        let below = (row..count).find(|&row| self.can_select(row));
        let nearest = below.or_else(|| (0..row).rev().find(|&row| self.can_select(row)));
        if let Some(row) = nearest {
            self.views().table.selectRowIndexes_byExtendingSelection(
                &NSIndexSet::indexSetWithIndex(row as usize),
                false,
            );
        }
    }

    /// Brings what is on screen in line with what is known of `section`.
    fn show(&self, section: Section) {
        let views = self.views();
        let (count, reading, error) = self.status(section);
        if section == Section::Startup {
            let list = self.ivars().startup.borrow();
            let rows = startup_rows(&list.rows, &self.ivars().open.borrow());
            self.ivars().rows.replace(rows);
        }
        let title = if reading || error.is_some() {
            section.title().to_string()
        } else {
            texts::section_count(section.title(), count)
        };
        let index = Section::ALL.iter().position(|&other| other == section);
        let index = index.unwrap_or_default() as NSInteger;
        views
            .sections
            .setLabel_forSegment(&NSString::from_str(&title), index);
        if section != self.ivars().section.get() {
            return;
        }
        views.sections.setSelectedSegment(index);
        // With rows on screen, what went wrong takes the place of the advice.
        let info = error.filter(|_| count > 0).unwrap_or(section.info());
        views.info.setStringValue(&ns(info));
        // Nothing is ticked or quit in Startup.
        let quits = section != Section::Startup;
        views.ticked.setHidden(!quits);
        views.quit.setHidden(!quits);
        self.lay_out(section);
        if reading || (section == Section::Startup && self.ivars().signing.get()) {
            // SAFETY: the sender is not used.
            unsafe { views.spinner.startAnimation(None) };
        } else {
            // SAFETY: as above.
            unsafe { views.spinner.stopAnimation(None) };
        }
        let empty = match (error, reading) {
            (Some(error), _) => error,
            (None, true) => texts::CLEAN_UP_LOOKING,
            (None, false) => section.empty(),
        };
        views.empty.setStringValue(&ns(empty));
        views.empty.setHidden(count > 0);
        views
            .table
            .setAccessibilityLabel(Some(&ns(section.title())));
        let selected = views.table.selectedRow();
        views.table.reloadData();
        self.select_row(selected);
        let key = if quits { "\r" } else { "" };
        views.quit.setKeyEquivalent(&NSString::from_str(key));
        self.show_ticks();
    }

    /// Gives the list the room that the text above leaves.
    fn lay_out(&self, section: Section) {
        let views = self.views();
        let height = section.info_height();
        let top = HEIGHT - BOTTOM - TITLE_HEIGHT - 2.0 * GAP - SECTIONS_HEIGHT - height;
        let rect = |y: f64, height: f64| {
            NSRect::new(NSPoint::new(MARGIN, y), NSSize::new(INNER_WIDTH, height))
        };
        views.info.setFrame(rect(top, height));
        views
            .scroll
            .setFrame(rect(LIST_BOTTOM, top - GAP - LIST_BOTTOM));
        // Without Quit, the other button takes its corner.
        let quit = if views.quit.isHidden() {
            0.0
        } else {
            views.quit.frame().size.width + GAP
        };
        let right = WIDTH - MARGIN - quit;
        let width = views.close.frame().size.width;
        views
            .close
            .setFrameOrigin(NSPoint::new(right - width, BOTTOM));
    }

    /// Says how many rows of this section are ticked, as only those are quit.
    fn show_ticks(&self) {
        let views = self.views();
        let count = self.ticked_items().len();
        views
            .ticked
            .setStringValue(&NSString::from_str(&texts::ticked(count)));
        views.quit.setEnabled(count > 0);
    }

    /// What is ticked in the section on screen.
    fn ticked_items(&self) -> Vec<Item> {
        match self.ivars().section.get() {
            Section::Startup => Vec::new(),
            section => cleanup::ticked(
                &self.items(section).borrow().rows,
                &self.ivars().ticks.borrow(),
            ),
        }
    }

    /// Ticks or unticks a row, or presses its switch.
    fn press(&self, row: NSInteger) {
        let Ok(index) = usize::try_from(row) else {
            return;
        };
        let section = self.ivars().section.get();
        if section == Section::Startup {
            self.press_startup(row);
            return;
        }
        let key = self
            .items(section)
            .borrow()
            .rows
            .get(index)
            .filter(|item| item.blocked.is_none())
            .map(Item::key);
        if let Some(key) = key {
            {
                let mut ticks = self.ivars().ticks.borrow_mut();
                if !ticks.remove(&key) {
                    ticks.insert(key);
                }
            }
            self.reload_row(index);
            self.show_ticks();
        }
    }

    fn reload_row(&self, index: usize) {
        self.views().table.reloadDataForRowIndexes_columnIndexes(
            &NSIndexSet::indexSetWithIndex(index),
            &NSIndexSet::indexSetWithIndex(0),
        );
    }

    // --- Startup ---

    fn startup_row(&self, row: NSInteger) -> Option<Row> {
        let index = usize::try_from(row).ok()?;
        self.ivars().rows.borrow().get(index).copied()
    }

    /// The thing of a row and whether its parts are shown, if it has several.
    fn group(&self, row: NSInteger) -> Option<(Id, bool)> {
        let Some(Row::Thing(index)) = self.startup_row(row) else {
            return None;
        };
        let list = self.ivars().startup.borrow();
        let thing = list
            .rows
            .get(index)
            .filter(|thing| thing.single().is_none())?;
        let open = self.ivars().open.borrow().contains(&thing.id);
        Some((thing.id.clone(), open))
    }

    fn toggle_open(&self, row: NSInteger) {
        let Some((id, was_open)) = self.group(row) else {
            return;
        };
        let id_opened = id.clone();
        {
            let mut open = self.ivars().open.borrow_mut();
            if was_open {
                open.remove(&id);
            } else {
                open.insert(id);
            }
        }
        let ivars = self.ivars();
        if id_opened == Id::MacOs && !was_open && !ivars.signed.get() && !ivars.signing.get() {
            ivars.signing.set(true);
            self.read_macos(true);
        }
        self.show(Section::Startup);
        self.select_row(row);
    }

    /// Whether the selected row had something to open or close.
    fn open_or_close(&self, open: bool) -> bool {
        if self.ivars().section.get() != Section::Startup {
            return false;
        }
        let row = self.views().table.selectedRow();
        // From a part, back to what it is a part of.
        if let Some(Row::Part(thing, _)) = self.startup_row(row).filter(|_| !open) {
            let rows = self.ivars().rows.borrow();
            let parent = rows.iter().position(|&row| row == Row::Thing(thing));
            drop(rows);
            if let Some(parent) = parent {
                self.select_row(parent as NSInteger);
                self.views().table.scrollRowToVisible(parent as NSInteger);
            }
            return true;
        }
        let is_group = self.group(row).is_some_and(|(_, is_open)| is_open != open);
        if is_group {
            self.toggle_open(row);
        }
        is_group
    }

    /// The name and the parts that a row of Startup stands for.
    fn named_parts(&self, row: NSInteger) -> Option<(String, Vec<Part>)> {
        let list = self.ivars().startup.borrow();
        match self.startup_row(row)? {
            Row::Header { .. } => None,
            Row::Thing(thing) => {
                let thing = list.rows.get(thing)?;
                Some((thing.name.clone(), thing.parts.clone()))
            }
            Row::Part(thing, part) => {
                let part = list.rows.get(thing)?.parts.get(part)?;
                Some((part.name.clone(), vec![part.clone()]))
            }
        }
    }

    /// Finds out what pressing a switch would do and asks for confirmation. In
    /// a row without one, opens or closes it.
    fn press_startup(&self, row: NSInteger) {
        if self.ivars().changing.borrow().is_some() {
            return;
        }
        let Some((name, parts)) = self.named_parts(row) else {
            return;
        };
        let of = parts.len();
        let Some((action, parts)) = startup::pressed(&parts) else {
            self.toggle_open(row);
            return;
        };
        let change = Change {
            action,
            name,
            parts,
            of,
        };
        // The switches wait, this one where the user has put it.
        self.ivars().changing.replace(Some(change.clone()));
        self.show(Section::Startup);
        let this = self.retain();
        let asked = change.clone();
        in_background(
            move || asked.run(true),
            move |preview| {
                if_open(&this, |sheet| {
                    if all_done(preview.as_ref()) {
                        sheet.confirm_change(change);
                    } else {
                        sheet.say_unchanged(&change, &change.failure_text(preview.as_ref()));
                        sheet.read_startup(None);
                    }
                });
            },
        );
    }

    fn confirm_change(&self, change: Change) {
        let alert = NSAlert::new(self.mtm());
        let (question, info, button) = match change.action {
            Action::Disable => (
                texts::turn_off_question(&change.name),
                texts::TURN_OFF_INFO,
                texts::TURN_OFF,
            ),
            Action::Enable => (
                texts::turn_on_question(&change.name),
                texts::TURN_ON_INFO,
                texts::TURN_ON,
            ),
        };
        let mut info = info.to_string();
        if change.of > 1 {
            info = format!(
                "{} {info}",
                texts::parts_change(change.parts.len(), change.of)
            );
        }
        alert.setMessageText(&NSString::from_str(&question));
        alert.setInformativeText(&NSString::from_str(&info));
        alert.setAlertStyle(NSAlertStyle::Warning);
        alert.addButtonWithTitle(&ns(button));
        // NSAlert gives a button titled Cancel the Escape key.
        alert.addButtonWithTitle(&ns(texts::CANCEL));
        let this = self.retain();
        let handler = RcBlock::new(move |response: NSModalResponse| {
            if response == NSAlertFirstButtonReturn {
                this.change(change.clone());
            } else {
                // Puts the switch back.
                this.ivars().changing.replace(None);
                this.show(Section::Startup);
                this.watch_stopping();
            }
        });
        alert.beginSheetModalForWindow_completionHandler(self.window(), Some(&handler));
    }

    fn change(&self, change: Change) {
        let this = self.retain();
        let asked = change.clone();
        in_background(
            move || asked.run(false),
            move |results| {
                let done = all_done(results.as_ref());
                if !done {
                    this.say_unchanged(&change, &change.failure_text(results.as_ref()));
                }
                // Shows what launchd says now, whatever happened.
                if_open(&this, |sheet| sheet.read_startup(done.then_some(change)));
            },
        );
    }

    /// Says why something was not turned off or on, over this sheet or, if it
    /// has been closed, over the window.
    fn say_unchanged(&self, change: &Change, info: &str) {
        let title = match change.action {
            Action::Disable => texts::not_turned_off(&change.name),
            Action::Enable => texts::not_turned_on(&change.name),
        };
        if self.window().sheetParent().is_none() {
            let controller = &self.ivars().controller;
            updater::present_alert(controller, NSAlertStyle::Warning, &title, info);
            return;
        }
        let alert = NSAlert::new(self.mtm());
        alert.setAlertStyle(NSAlertStyle::Warning);
        alert.setMessageText(&NSString::from_str(&title));
        alert.setInformativeText(&NSString::from_str(info));
        alert.addButtonWithTitle(&ns(texts::OK));
        alert.beginSheetModalForWindow_completionHandler(self.window(), None);
    }

    // --- Details ---

    /// The name of a row and its technical facts, if it is about one thing.
    fn facts(&self, row: NSInteger) -> Option<(String, Vec<(Text, String)>)> {
        let section = self.ivars().section.get();
        if section == Section::Startup {
            let (name, parts) = self.named_parts(row)?;
            let [part] = parts.as_slice() else {
                return None;
            };
            return Some((name, part_facts(part)));
        }
        let list = self.items(section).borrow();
        let item = list.rows.get(usize::try_from(row).ok()?)?;
        Some((item_name(item), item_facts(item)))
    }

    fn show_details(&self, row: NSInteger) {
        let Some((name, facts)) = self.facts(row) else {
            return;
        };
        if self.window().attachedSheet().is_some() {
            return;
        }
        let mtm = self.mtm();
        let label = NSTextField::wrappingLabelWithString(&facts_text(&facts, "\n\n"), mtm);
        label.setFont(Some(&small_font()));
        let room = NSSize::new(DETAILS_WIDTH, 10_000.0);
        let height = label.sizeThatFits(room).height;
        label.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(DETAILS_WIDTH, height),
        ));
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Informational);
        alert.setMessageText(&NSString::from_str(&name));
        alert.setAccessoryView(Some(&label));
        alert.addButtonWithTitle(&ns(texts::OK));
        alert.beginSheetModalForWindow_completionHandler(self.window(), None);
    }

    // --- Rows ---

    fn row_height(&self, row: NSInteger) -> f64 {
        let mut lines = 1.0;
        if self.ivars().section.get() == Section::Startup {
            let list = self.ivars().startup.borrow();
            let has_warning = match self.startup_row(row) {
                Some(Row::Thing(thing)) => list
                    .rows
                    .get(thing)
                    .is_some_and(|thing| thing_warning(thing).is_some()),
                Some(Row::Part(thing, part)) => list
                    .rows
                    .get(thing)
                    .and_then(|thing| thing.parts.get(part))
                    .is_some_and(|part| part_warning(part).is_some()),
                Some(Row::Header { .. }) | None => false,
            };
            if has_warning {
                lines = 2.0;
            }
        } else if let Ok(index) = usize::try_from(row) {
            let list = self.items(self.ivars().section.get()).borrow();
            if list.rows.get(index).is_some_and(Item::may_be_forced) {
                lines = 2.0;
            }
        }
        ROW_BASE + lines * TEXT_LINE
    }

    fn cell(&self, table: &NSTableView, row: NSInteger) -> Option<Retained<NSView>> {
        let width = table.tableColumns().firstObject()?.width();
        let cell = RowView::new(width, self.row_height(row), self.mtm());
        let section = self.ivars().section.get();
        if section != Section::Startup {
            let list = self.items(section).borrow();
            let item = list.rows.get(usize::try_from(row).ok()?)?;
            return Some(self.item_cell(cell, item, row));
        }
        let list = self.ivars().startup.borrow();
        Some(match self.startup_row(row)? {
            Row::Header { mine } => {
                let any = list.rows.iter().any(|thing| thing.mine == mine);
                header_cell(cell, mine, any)
            }
            Row::Thing(thing) => {
                let thing = list.rows.get(thing)?;
                let line = RowText {
                    name: &thing.name,
                    summary: &thing.summary(),
                    warning: thing_warning(thing),
                    indent: INDENT,
                };
                self.startup_cell(cell, line, &thing.parts, row)
            }
            Row::Part(thing, part) => {
                let part = list.rows.get(thing)?.parts.get(part)?;
                let line = RowText {
                    name: &part.name,
                    summary: &part.state.text().to_string(),
                    warning: part_warning(part),
                    indent: 2.0 * INDENT,
                };
                self.startup_cell(cell, line, std::slice::from_ref(part), row)
            }
        })
    }

    fn item_cell(&self, mut cell: RowView, item: &Item, row: NSInteger) -> Retained<NSView> {
        let mtm = self.mtm();
        let name = item_name(item);
        let title = if item.memory.is_some() {
            let memory = self.ivars().controller.state().memory_text(item.memory);
            format!("{name} — {memory}")
        } else {
            name.clone()
        };
        let line = match item.blocked {
            Some(blocked) => cleanup::blocked_text(blocked).to_string(),
            None => item.why.clone(),
        };
        let force = item
            .may_be_forced()
            .then(|| texts::MAY_BE_FORCED.to_string());
        let help = match &force {
            Some(force) => format!("{line}. {force}"),
            None => line.clone(),
        };
        cell.add_details_button(self, &name, row);
        // SAFETY: `pressRow:` takes the button as its sender.
        let button = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(&title),
                Some(self),
                Some(sel!(pressRow:)),
                mtm,
            )
        };
        button.setButtonType(NSButtonType::Switch);
        if let Some(cell) = button.cell() {
            cell.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        }
        button.setTag(row);
        button.setEnabled(item.blocked.is_none());
        let ticked = self.ivars().ticks.borrow().contains(&item.key());
        button.setState(if ticked {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        button.setAccessibilityHelp(Some(&NSString::from_str(&help)));
        if item.blocked.is_some() {
            // A dimmed title would be hard to read, and the name still matters.
            button.setTitle(ns_string!(""));
            button.setAccessibilityLabel(Some(&NSString::from_str(&title)));
            let label = NSTextField::labelWithString(&NSString::from_str(&title), mtm);
            label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
            label.setAccessibilityElement(false);
            cell.add(&label, INDENT);
            cell.add_up_to(&button, 0.0, INDENT);
        } else {
            cell.add(&button, 0.0);
        }
        cell.line(&line, 0, INDENT);
        if let Some(force) = &force {
            cell.line(force, 1, INDENT);
        }
        cell.finish(facts_text(&item_facts(item), "\n"))
    }

    fn startup_cell(
        &self,
        mut cell: RowView,
        text: RowText,
        parts: &[Part],
        row: NSInteger,
    ) -> Retained<NSView> {
        let mtm = self.mtm();
        let changing = self.ivars().changing.borrow();
        if let Some(on) = startup::switch(parts) {
            let switch = NSSwitch::new(mtm);
            switch.setControlSize(NSControlSize::Small);
            // Where the user has put it, until it is known what came of it.
            let pressed = changing.as_ref().is_some_and(|change| {
                change.name == text.name
                    && change
                        .parts
                        .iter()
                        .all(|changed| parts.iter().any(|part| part.plist == changed.plist))
            });
            switch.setState(if on != pressed {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            switch.setEnabled(changing.is_none());
            switch.setTag(row);
            switch.setAccessibilityLabel(Some(&NSString::from_str(text.name)));
            // SAFETY: `pressSwitch:` takes the switch as its sender, and the
            // sheet outlives its rows.
            unsafe {
                switch.setTarget(Some(self));
                switch.setAction(Some(sel!(pressSwitch:)));
            }
            switch.sizeToFit();
            cell.add_right(&switch);
        }
        let tooltip = if let [part] = parts {
            cell.add_details_button(self, text.name, row);
            facts_text(&part_facts(part), "\n")
        } else {
            let open = self.group(row).is_some_and(|(_, open)| open);
            cell.add_disclosure(self, text.name, open, row);
            facts_text(&group_facts(parts), "\n")
        };
        let name = NSTextField::labelWithString(&NSString::from_str(text.name), mtm);
        name.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        cell.add(&name, text.indent);
        cell.line(text.summary, 0, text.indent);
        if let Some(warning) = text.warning {
            cell.line(&warning.to_string(), 1, text.indent);
        }
        cell.finish(tooltip)
    }

    // --- The sheet ---

    fn build(&self, mtm: MainThreadMarker) -> Views {
        let size = NSSize::new(WIDTH, HEIGHT);
        // SAFETY: `views` keeps the window, which does not release itself.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), size),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setTitle(&ns(texts::CLEAN_UP));
        let content = window.contentView().expect("a window has a content view");

        let mut top = HEIGHT - BOTTOM - TITLE_HEIGHT;
        let title = NSTextField::labelWithString(&ns(texts::CLEAN_UP), mtm);
        // SAFETY: reading AppKit constants.
        let (semibold, regular) = unsafe { (NSFontWeightSemibold, NSFontWeightRegular) };
        title.setFont(Some(&NSFont::systemFontOfSize_weight(15.0, semibold)));
        place(&content, &title, MARGIN, top, INNER_WIDTH, TITLE_HEIGHT);

        top -= GAP + SECTIONS_HEIGHT;
        let titles: Vec<_> = Section::ALL
            .iter()
            .map(|section| ns(section.title()))
            .collect();
        // SAFETY: `selectSection:` takes the segmented control as its sender.
        let sections = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&titles),
                NSSegmentSwitchTracking::SelectOne,
                Some(self),
                Some(sel!(selectSection:)),
                mtm,
            )
        };
        for index in 0..Section::ALL.len() {
            sections.setWidth_forSegment(SECTION_WIDTH, index as NSInteger);
        }
        sections.sizeToFit();
        let width = sections.frame().size.width;
        let left = (WIDTH - width) / 2.0;
        place(&content, &sections, left, top, width, SECTIONS_HEIGHT);

        let spinner = NSProgressIndicator::new(mtm);
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setControlSize(NSControlSize::Small);
        spinner.setDisplayedWhenStopped(false);
        place(
            &content,
            &spinner,
            WIDTH - MARGIN - 16.0,
            top + 4.0,
            16.0,
            16.0,
        );

        // `lay_out` gives this text and the list their places.
        top -= GAP;
        let info = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        info.setFont(Some(&small_font()));
        info.setTextColor(Some(&NSColor::secondaryLabelColor()));
        info.setSelectable(false);
        content.addSubview(&info);

        let list = NSSize::new(INNER_WIDTH, top - LIST_BOTTOM);
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            NSRect::new(NSPoint::new(MARGIN, LIST_BOTTOM), list),
        );
        scroll.setBorderType(NSBorderType::BezelBorder);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        // SAFETY: NSTableView's `initWithFrame:` has this signature.
        let table: Retained<Table> = unsafe {
            msg_send![
                Table::alloc(mtm),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), scroll.contentSize())
            ]
        };
        let column =
            NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("name"));
        column.setWidth(scroll.contentSize().width - 8.0);
        table.addTableColumn(&column);
        table.setHeaderView(None);
        table.setStyle(NSTableViewStyle::FullWidth);
        table.setUsesAlternatingRowBackgroundColors(true);
        table.setAllowsColumnReordering(false);
        // SAFETY: the sheet outlives its table, which does not retain it.
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(self)));
            table.setDelegate(Some(ProtocolObject::from_ref(self)));
        }
        scroll.setDocumentView(Some(&table));
        content.addSubview(&scroll);

        let empty = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        empty.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, regular)));
        empty.setTextColor(Some(&NSColor::secondaryLabelColor()));
        empty.setAlignment(NSTextAlignment::Center);
        empty.setSelectable(false);
        empty.setMaximumNumberOfLines(3);
        let middle = LIST_BOTTOM + list.height / 2.0 - 26.0;
        let inset = MARGIN + 24.0;
        place(&content, &empty, inset, middle, WIDTH - 2.0 * inset, 52.0);

        // SAFETY: both actions take a sender.
        let (quit, close) = unsafe {
            (
                NSButton::buttonWithTitle_target_action(
                    &ns(texts::QUIT_TICKED),
                    Some(self),
                    Some(sel!(quitTicked:)),
                    mtm,
                ),
                NSButton::buttonWithTitle_target_action(
                    &ns(texts::DONE),
                    Some(self),
                    Some(sel!(closeSheet:)),
                    mtm,
                ),
            )
        };
        close.setKeyEquivalent(ns_string!("\u{1b}"));
        let mut right = WIDTH - MARGIN;
        for button in [&quit, &close] {
            button.sizeToFit();
            let width = button.frame().size.width.max(80.0);
            right -= width;
            place(&content, button, right, BOTTOM, width, BUTTON_HEIGHT);
            right -= GAP;
        }
        let ticked = NSTextField::labelWithString(ns_string!(""), mtm);
        ticked.setFont(Some(&small_font()));
        ticked.setTextColor(Some(&NSColor::secondaryLabelColor()));
        place(
            &content,
            &ticked,
            MARGIN,
            BOTTOM + 7.0,
            right - MARGIN,
            14.0,
        );

        window.setInitialFirstResponder(Some(&table));
        Views {
            window,
            scroll,
            sections,
            info,
            spinner,
            table,
            empty,
            ticked,
            quit,
            close,
        }
    }
}

/// The name of a row of Startup and what goes under it.
struct RowText<'a> {
    name: &'a str,
    summary: &'a str,
    warning: Option<Text>,
    indent: f64,
}

fn header_cell(cell: RowView, mine: bool, any: bool) -> Retained<NSView> {
    let (title, info) = match (mine, any) {
        (true, true) => (texts::STARTUP_MINE, texts::STARTUP_MINE_INFO),
        (true, false) => (texts::STARTUP_MINE, texts::STARTUP_NONE_MINE),
        (false, true) => (texts::STARTUP_MAC, texts::STARTUP_MAC_INFO),
        (false, false) => (texts::STARTUP_MAC, texts::STARTUP_NONE_MINE),
    };
    let label = NSTextField::labelWithString(&ns(title), cell.view.mtm());
    // SAFETY: reading an AppKit constant.
    let semibold = unsafe { NSFontWeightSemibold };
    label.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, semibold)));
    cell.add(&label, 2.0);
    cell.line(&info.to_string(), 0, 2.0);
    cell.finish(NSString::new())
}

/// What needs saying of a part: a warning, or why it cannot be changed if the
/// header does not say it.
fn part_warning(part: &Part) -> Option<Text> {
    match part.locked {
        Some(Locked::SharedLabel) => Some(texts::ITEM_SHARED_LABEL),
        Some(Locked::Refused(Refusal::UnsafeLabel)) => Some(texts::ITEM_UNSAFE_LABEL),
        _ => part.warning,
    }
}

fn thing_warning(thing: &Thing) -> Option<Text> {
    match thing.single() {
        Some(part) => part_warning(part),
        None => thing.warning(),
    }
}

/// The name the table of the window shows.
fn item_name(item: &Item) -> String {
    match &item.subject {
        Subject::Process { process, .. } => process.name.clone(),
        Subject::App { name, .. } => name.clone(),
    }
}

fn item_facts(item: &Item) -> Vec<(Text, String)> {
    let pids = match &item.subject {
        Subject::Process { process, .. } => process.pid.to_string(),
        Subject::App { members, .. } => {
            let pids: Vec<_> = members
                .iter()
                .map(|member| member.pid.to_string())
                .collect();
            pids.join(", ")
        }
    };
    let mut facts = vec![(texts::DETAILS_WHY, item.reasons.clone())];
    if let Some(blocked) = item.blocked {
        facts.push((
            texts::DETAILS_MARKS,
            cleanup::blocked_text(blocked).to_string(),
        ));
    }
    facts.extend(item.owner.clone().map(|owner| (texts::APP, owner)));
    facts.push((texts::DETAILS_PID, pids));
    facts.extend(item.path.clone().map(|path| (texts::DETAILS_PROGRAM, path)));
    let signature = item.signature.clone();
    facts.extend(signature.map(|signature| (texts::SIGNATURE, signature)));
    facts
}

/// Its program without arguments, which can hold a password.
fn part_facts(part: &Part) -> Vec<(Text, String)> {
    let state = match part.pid {
        Some(pid) => format!("{} (PID {pid})", part.state.text()),
        None => part.state.text().to_string(),
    };
    let mut facts = vec![(texts::DETAILS_STATE, state)];
    if !part.reasons.is_empty() {
        facts.push((texts::DETAILS_MARKS, part.reasons.clone()));
    }
    facts.push((texts::DETAILS_LABEL, part.label.clone()));
    let program = part.program.clone();
    facts.extend(program.map(|program| (texts::DETAILS_PROGRAM, program)));
    let signature = part.signature.clone();
    facts.extend(signature.map(|signature| (texts::SIGNATURE, signature)));
    facts.push((texts::DETAILS_FILE, part.plist.clone()));
    facts
}

/// What the parts have in common: who signed them.
fn group_facts(parts: &[Part]) -> Vec<(Text, String)> {
    let signature = parts.first().and_then(|part| part.signature.clone());
    let signature = signature.filter(|signature| {
        parts
            .iter()
            .all(|part| part.signature.as_ref() == Some(signature))
    });
    signature
        .map(|signature| (texts::SIGNATURE, signature))
        .into_iter()
        .collect()
}

fn facts_text(facts: &[(Text, String)], between: &str) -> Retained<NSString> {
    let lines: Vec<_> = facts
        .iter()
        .map(|(what, value)| texts::fact(*what, value))
        .collect();
    NSString::from_str(&lines.join(between))
}

fn small_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize(NSFont::smallSystemFontSize())
}

fn place(parent: &NSView, view: &NSView, x: f64, y: f64, width: f64, height: f64) {
    view.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)));
    parent.addSubview(view);
}

/// The view of a row being put together: a first line and what is under it,
/// with its controls at the right.
struct RowView {
    view: Retained<NSTableCellView>,
    height: f64,
    /// Where the controls at the right start.
    right: f64,
}

impl RowView {
    fn new(width: f64, height: f64, mtm: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
        RowView {
            view: NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame),
            height,
            right: width - 4.0,
        }
    }

    /// A first line from `x` up to the controls.
    fn add(&self, view: &NSView, x: f64) {
        self.add_up_to(view, x, self.right);
    }

    fn add_up_to(&self, view: &NSView, x: f64, right: f64) {
        place(&self.view, view, x, self.height - 21.0, right - x, 18.0);
    }

    fn add_right(&mut self, view: &NSView) {
        let size = view.frame().size;
        self.right -= size.width;
        let origin = NSPoint::new(self.right, (self.height - size.height) / 2.0);
        view.setFrameOrigin(origin);
        self.view.addSubview(view);
        self.right -= GAP;
    }

    fn add_details_button(&mut self, sheet: &CleanUp, name: &str, row: NSInteger) {
        let mtm = self.view.mtm();
        let label = NSString::from_str(&texts::details_of(name));
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("info.circle"),
            None,
        );
        // SAFETY: `showDetails:` takes the button as its sender.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                &ns(texts::MORE_DETAILS),
                Some(sheet),
                Some(sel!(showDetails:)),
                mtm,
            )
        };
        if let Some(image) = image {
            button.setImage(Some(&image));
            button.setImagePosition(NSCellImagePosition::ImageOnly);
        }
        button.setBordered(false);
        button.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        button.setTag(row);
        button.setAccessibilityLabel(Some(&label));
        button.setToolTip(Some(&ns(texts::MORE_DETAILS)));
        button.setFrameSize(NSSize::new(22.0, 22.0));
        self.add_right(&button);
    }

    /// The triangle that shows and hides the parts.
    fn add_disclosure(&self, sheet: &CleanUp, name: &str, open: bool, row: NSInteger) {
        // SAFETY: `openRow:` takes the button as its sender.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!(""),
                Some(sheet),
                Some(sel!(openRow:)),
                self.view.mtm(),
            )
        };
        button.setButtonType(NSButtonType::PushOnPushOff);
        button.setBezelStyle(NSBezelStyle::Disclosure);
        button.setState(if open {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        button.setTag(row);
        button.setAccessibilityLabel(Some(&NSString::from_str(&texts::show_parts(name))));
        place(&self.view, &button, 2.0, self.height - 20.0, 16.0, 16.0);
    }

    /// One of the small lines under the first.
    fn line(&self, text: &str, line: usize, x: f64) {
        let label = NSTextField::labelWithString(&NSString::from_str(text), self.view.mtm());
        label.setFont(Some(&small_font()));
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        let y = self.height - 22.0 - (line + 1) as f64 * TEXT_LINE;
        place(&self.view, &label, x, y, self.right - x, TEXT_LINE);
    }

    fn finish(self, tooltip: impl AsRef<NSString>) -> Retained<NSView> {
        self.view.setToolTip(Some(tooltip.as_ref()));
        Retained::into_super(self.view)
    }
}
