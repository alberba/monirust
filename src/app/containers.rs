//! OrbStack's containers in the window: when they are read, and stopping them
//! after the user confirms.
//!
//! The engine is only asked while OrbStack's row is open and the window can be
//! seen, from a thread that lives for one reading, and never by two at once.
//! What it answers comes back to the main thread. Each container is captured
//! with its id and start when the sheet opens, and [`Socket::stop`] checks
//! both again.

use std::cell::{Cell, RefCell};
use std::panic::catch_unwind;
use std::time::Instant;

use block2::RcBlock;
use monirust::containers::{Container, Outcome, Reading, Socket, Target, Tracker};
use monirust::sys;
use monirust::texts;
use objc2::rc::{Retained, autoreleasepool};
use objc2::{MainThreadOnly, Message};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle, NSApplication,
    NSMenuItem, NSModalResponse, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSOperationQueue, NSString};

use super::controller::Controller;
use super::lang::ns;
use super::quit::line_list;
use super::rows::Row;

/// Home folder whose engine a test build talks to instead of OrbStack's, set
/// when compiling. Such a build never falls back to the real one.
const TEST_HOME: Option<&str> = option_env!("MONIRUST_TEST_ENGINE_HOME");

type Answer = Option<Vec<Reading>>;

#[derive(Default)]
pub struct Runtime {
    reading: Turn,
    pub(super) stops: Stops,
    /// The sheet that asks whether to quit during a stop, while it is open.
    pub(super) question: RefCell<Option<Retained<NSWindow>>>,
    /// The result of a stop that ended with that sheet open.
    result: RefCell<Option<Report>>,
}

/// Which stop is under way: one at a time, each with a number of its own.
#[derive(Default)]
pub(super) struct Stops {
    last: Cell<u64>,
    running: Cell<Option<u64>>,
    /// The stop the user chose not to wait for. It says nothing of others.
    abandoned: Cell<Option<u64>>,
}

impl Stops {
    /// Starts one, unless another is under way.
    pub(super) fn begin(&self) -> bool {
        if self.running.get().is_some() {
            return false;
        }
        self.last.set(self.last.get() + 1);
        self.running.set(Some(self.last.get()));
        true
    }

    pub(super) fn end(&self) {
        self.running.set(None);
    }

    /// Lets monirust quit during `stop`.
    fn abandon(&self, stop: u64) {
        self.abandoned.set(Some(stop));
    }

    /// The stop to wait for before quitting, if any.
    fn to_wait_for(&self) -> Option<u64> {
        self.running
            .get()
            .filter(|&stop| self.abandoned.get() != Some(stop))
    }
}

/// What became of the containers of a stop.
struct Report {
    project: Option<String>,
    names: Vec<String>,
    outcomes: Vec<Outcome>,
}

/// What to do with an answer that arrives.
#[derive(Debug, PartialEq)]
enum Arrival {
    /// Nobody is looking at the containers any more.
    Drop,
    /// Shown at once: there was nothing before, or not all of it.
    Show,
    /// Shown with the next refresh, so the table is drawn once for both.
    Keep,
}

fn arrival(on_show: bool, complete: bool) -> Arrival {
    match (on_show, complete) {
        (false, _) => Arrival::Drop,
        (true, false) => Arrival::Show,
        (true, true) => Arrival::Keep,
    }
}

/// Lets one in at a time.
#[derive(Default)]
struct Turn(Cell<bool>);

impl Turn {
    /// Takes the turn, unless it is taken.
    fn take(&self) -> bool {
        !self.0.replace(true)
    }

    fn give_back(&self) {
        self.0.set(false);
    }
}

pub fn tracker() -> Tracker {
    Tracker::new(sys::home_dir(sys::current_uid()))
}

fn socket() -> Option<Socket> {
    let home = TEST_HOME.map(str::to_owned);
    home.or_else(|| sys::home_dir(sys::current_uid()))
        .map(Socket::new)
}

/// Whether the containers are on show: only then is the engine asked.
/// `sampling` is false while the window is covered, minimised or hidden.
pub fn on_show(sampling: bool, visible: bool, open: bool) -> bool {
    sampling && visible && open
}

/// Whether containers are being stopped.
pub fn is_stopping(controller: &Controller) -> bool {
    controller.containers().stops.running.get().is_some()
}

/// Called after the table has been updated with a sample of the window.
pub fn refresh(controller: &Controller) {
    if controller.shows_containers() {
        read(controller);
    } else {
        controller.update_containers(Tracker::pause);
        forget_if_closed(controller);
    }
}

/// Drops what was read if OrbStack's row is closed, as it only gets older.
fn forget_if_closed(controller: &Controller) {
    if !controller.has_containers_open() {
        controller.update_containers(Tracker::close);
    }
}

fn is_complete(controller: &Controller) -> bool {
    let state = controller.state();
    state.containers.is_live()
        && !(controller.shows_container_figures() && state.containers.is_incomplete())
}

/// Called once the outline has opened `row`.
pub fn did_expand(controller: &Controller, row: Row) {
    let machine = controller.state().machine();
    if machine.is_some_and(|machine| Row::Group(machine.group) == row)
        && controller.shows_containers()
    {
        read(controller);
    }
}

fn read(controller: &Controller) {
    let Some(socket) = socket() else {
        return;
    };
    let turn = &controller.containers().reading;
    if !turn.take() {
        return;
    }
    let usage = controller.shows_container_figures();
    let started = in_background(
        move || {
            let started = Instant::now();
            let readings = catch_unwind(|| socket.read(usage)).unwrap_or(None);
            if std::env::var_os("MONIRUST_DEBUG").is_some() {
                let count = readings.as_ref().map(Vec::len);
                eprintln!("containers: {count:?} read in {:?}", started.elapsed());
            }
            readings
        },
        move |controller, readings| arrived(controller, usage, readings),
    );
    if !started {
        turn.give_back();
    }
}

fn arrived(controller: &Controller, usage: bool, answer: Answer) {
    let runtime = controller.containers();
    runtime.reading.give_back();
    match arrival(controller.shows_containers(), is_complete(controller)) {
        Arrival::Drop => return,
        Arrival::Keep => controller.update_containers(|containers| containers.keep(answer)),
        Arrival::Show => {
            let was_live = controller.state().containers.is_live();
            controller.update_containers(|containers| containers.update(answer));
            let opened = !was_live && controller.state().containers.is_live();
            autoreleasepool(|_| controller.show_containers(opened));
        }
    }
    if !usage && controller.shows_container_figures() {
        // The view changed meanwhile.
        read(controller);
    }
}

/// Runs `work` in a thread of its own and hands its answer to `done` on the
/// main thread; returns whether it could start.
fn in_background<T: Send + Clone + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(&Controller, T) + Send + 'static,
) -> bool {
    let thread = std::thread::Builder::new().name("containers".to_owned());
    let started = thread.spawn(move || {
        let answer = work();
        let on_main = RcBlock::new(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            if let Some(controller) = NSApplication::sharedApplication(mtm)
                .delegate()
                .and_then(|delegate| delegate.downcast::<Controller>().ok())
            {
                done(&controller, answer.clone());
            }
        });
        // SAFETY: the block owns only data that may change thread; the queue
        // copies it and runs it on the main thread.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
    });
    started.is_ok()
}

/// What the sheet asks about: the question, and each container by a name no
/// other has in its project.
struct Asked {
    question: String,
    /// The project they are in, as its row says.
    project: Option<String>,
    names: Vec<String>,
    targets: Vec<Target>,
}

fn asked(containers: &Tracker, row: Row) -> Option<Asked> {
    let (stack, members): (_, Vec<&Container>) = match row {
        Row::Container(id) => {
            let container = containers.container(id)?;
            (container.stack, vec![container])
        }
        Row::Stack(id) => (Some(id), containers.members(id)),
        _ => return None,
    };
    let project = match stack {
        Some(id) => Some(containers.stack(id)?.name.clone()),
        None => None,
    };
    let names: Vec<String> = members
        .iter()
        .map(|container| containers.exact_name(container))
        .collect();
    let question = match (row, &project) {
        (Row::Stack(_), Some(project)) => texts::stop_containers_question(members.len(), project),
        (_, Some(project)) => texts::stop_container_of_question(names.first()?, project),
        (_, None) => texts::stop_container_question(names.first()?),
    };
    let target = |container: &&Container| Target {
        id: container.reading.id.clone(),
        started: container.reading.started,
    };
    Some(Asked {
        question,
        project,
        names,
        targets: members.iter().map(target).collect(),
    })
}

/// Whether Stop applies to the current row and can open its sheet now. The
/// command is only in the menu of rows about containers.
pub fn validate(controller: &Controller, item: &NSMenuItem) -> bool {
    let row = controller.target_row();
    item.setHidden(!matches!(row, Some(Row::Container(_) | Row::Stack(_))));
    item.setTitle(&ns(match row {
        Some(Row::Container(_)) => texts::STOP_CONTAINER_MENU,
        _ => texts::STOP_CONTAINERS_MENU,
    }));
    can_stop(controller)
}

fn can_stop(controller: &Controller) -> bool {
    may_stop(
        controller.target_row(),
        controller.ui().window.attachedSheet().is_some(),
        &controller.containers().stops,
    )
}

/// Only containers, and one stop at a time: its result is a sheet of its own.
fn may_stop(row: Option<Row>, sheet: bool, stops: &Stops) -> bool {
    matches!(row, Some(Row::Container(_) | Row::Stack(_)))
        && !sheet
        && stops.running.get().is_none()
}

/// Asks for confirmation for the current row in a sheet, then stops its
/// containers.
pub fn confirm(controller: &Controller) {
    if !can_stop(controller) {
        return;
    }
    let asked = controller
        .target_row()
        .and_then(|row| asked(&controller.state().containers, row));
    let Some(Asked {
        question,
        project,
        names,
        targets,
    }) = asked
    else {
        return;
    };
    let alert = NSAlert::new(controller.mtm());
    alert.setMessageText(&NSString::from_str(&question));
    alert.setInformativeText(&ns(texts::NOTHING_DELETED));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setAccessoryView(Some(&line_list(controller, &names, 320.0)));
    alert.addButtonWithTitle(&ns(texts::STOP));
    // NSAlert gives a button titled Cancel the Escape key.
    alert.addButtonWithTitle(&ns(texts::CANCEL));
    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if response == NSAlertFirstButtonReturn {
            stop(&this, project.clone(), names.clone(), targets.clone());
        }
    });
    alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), Some(&handler));
}

fn stop(
    controller: &Controller,
    project: Option<String>,
    names: Vec<String>,
    targets: Vec<Target>,
) {
    let Some(socket) = socket() else {
        return;
    };
    if !controller.containers().stops.begin() {
        return;
    }
    let count = targets.len();
    let started = in_background(
        move || {
            catch_unwind(|| socket.stop(&targets))
                .unwrap_or_else(|_| vec![Outcome::NoAnswer; targets.len()])
        },
        {
            let (project, names) = (project.clone(), names.clone());
            move |controller, outcomes| {
                let (project, names) = (project.clone(), names.clone());
                ended(
                    controller,
                    Report {
                        project,
                        names,
                        outcomes,
                    },
                );
            }
        },
    );
    if !started {
        let outcomes = vec![Outcome::Unchecked; count];
        ended(
            controller,
            Report {
                project,
                names,
                outcomes,
            },
        );
    }
}

/// Called once a stop has ended. If the user is being asked whether to quit
/// during it, there is nothing left to ask: the question closes, and then the
/// result is shown.
fn ended(controller: &Controller, result: Report) {
    let runtime = controller.containers();
    runtime.stops.end();
    let question = runtime.question.borrow().clone();
    if let Some(question) = question {
        *runtime.result.borrow_mut() = Some(result);
        controller.ui().window.endSheet(&question);
    } else {
        report(controller, &result);
    }
}

/// Whether monirust can quit now. While containers are being stopped it asks
/// first, in a sheet that closes by itself when the stop ends.
pub fn may_quit(controller: &Controller) -> bool {
    let runtime = controller.containers();
    let Some(stop) = runtime.stops.to_wait_for() else {
        return true;
    };
    if runtime.question.borrow().is_some() {
        return false;
    }
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&ns(texts::STILL_STOPPING));
    alert.setInformativeText(&ns(texts::QUIT_WHILE_STOPPING));
    alert.addButtonWithTitle(&ns(texts::WAIT));
    alert.addButtonWithTitle(&ns(texts::QUIT_NOW));
    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let runtime = this.containers();
        runtime.question.take();
        // There if the stop ended before this sheet closed.
        let result = runtime.result.take();
        if response == NSAlertSecondButtonReturn {
            runtime.stops.abandon(stop);
            NSApplication::sharedApplication(this.mtm()).terminate(None);
        } else if let Some(result) = result {
            report(&this, &result);
        }
    });
    *runtime.question.borrow_mut() = Some(alert.window());
    // Quit can come from the menu bar item, with the window closed.
    if controller.is_closed() {
        controller.bring_back();
    }
    let window = &controller.ui().window;
    window.makeKeyAndOrderFront(None);
    // Opaque, as the window is, except in the tests, which show neither.
    alert.window().setAlphaValue(window.alphaValue());
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
    false
}

/// Says what became of each container.
fn report(controller: &Controller, result: &Report) {
    controller.refresh_soon();
    let (title, lines) = describe(&result.names, &result.outcomes);
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&title));
    if let Some(project) = &result.project {
        alert.setInformativeText(&NSString::from_str(&texts::of_project(project)));
    }
    alert.setAccessoryView(Some(&line_list(controller, &lines, 420.0)));
    alert.addButtonWithTitle(&ns(texts::OK));
    alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), None);
}

fn describe(names: &[String], outcomes: &[Outcome]) -> (String, Vec<String>) {
    let stopped = |outcome: &Outcome| matches!(outcome, Outcome::Stopped | Outcome::Gone);
    let title = if outcomes.iter().all(stopped) {
        texts::containers_stopped(outcomes.len())
    } else {
        texts::NOT_ALL_STOPPED.to_string()
    };
    let line = |(name, outcome): (&String, &Outcome)| {
        let what = match outcome {
            Outcome::Stopped => texts::HAS_STOPPED,
            Outcome::Gone => texts::WAS_GONE,
            Outcome::Restarted => texts::HAS_RESTARTED,
            Outcome::UnknownStart => texts::NOT_KNOWN_SINCE,
            Outcome::Unchecked => texts::NOT_CHECKED,
            Outcome::Refused => texts::WAS_REFUSED,
            Outcome::NoAnswer => texts::NO_ANSWER_YET,
        };
        format!("{name}: {what}")
    };
    (title, names.iter().zip(outcomes).map(line).collect())
}

#[cfg(test)]
mod tests {
    use monirust::containers::{Compose, Entry, Usage};

    use super::*;

    /// A running container, number `number`, of `project`.
    fn reading(number: usize, name: &str, project: Option<(&str, &str)>) -> Reading {
        Reading {
            id: format!("{number:064x}"),
            name: format!("{name}-{number}"),
            image: "img".to_owned(),
            compose: project.map(|(project, folder)| Compose {
                project: project.to_owned(),
                folder: Some(folder.to_owned()),
            }),
            service: project.map(|_| name.to_owned()),
            paused: false,
            started: None,
            usage: Some(Usage {
                cpu_ns: 1,
                memory: 1,
                at_ns: 1,
            }),
        }
    }

    fn rows(tracker: &Tracker) -> Vec<Row> {
        let entries = tracker.entries(Default::default(), &Default::default());
        let row = |entry| match entry {
            Entry::Stack(id) => Row::Stack(id),
            Entry::Container(id) => Row::Container(id),
        };
        entries.into_iter().map(row).collect()
    }

    #[test]
    fn the_sheet_says_which_container_it_is() {
        let mut tracker = Tracker::new(None);
        // Two projects of one name, a copied service and one on its own.
        tracker.update(Some(vec![
            reading(1, "db", Some(("shop", "/gone/one"))),
            reading(2, "db", Some(("shop", "/gone/two"))),
            reading(3, "db", None),
        ]));
        let questions: Vec<String> = rows(&tracker)
            .into_iter()
            .flat_map(|row| {
                let inside = match row {
                    Row::Stack(id) => tracker.members(id)[0].id,
                    Row::Container(id) => id,
                    _ => unreachable!(),
                };
                [row, Row::Container(inside)]
            })
            .map(|row| asked(&tracker, row).unwrap().question)
            .collect();
        assert_eq!(
            questions[..4],
            [
                "Stop the only container of “shop (one)”?",
                "Stop “db” of “shop (one)”?",
                "Stop the only container of “shop (two)”?",
                "Stop “db” of “shop (two)”?",
            ]
        );
        assert_eq!(questions[4], "Stop the container “db-3”?");
        let asked = asked(&tracker, rows(&tracker)[0]).unwrap();
        assert_eq!(asked.project.as_deref(), Some("shop (one)"));
        assert_eq!(asked.names, ["db"]);
        assert_eq!(asked.targets[0].id, format!("{:064x}", 1));
    }

    #[test]
    fn one_stop_at_a_time_and_only_of_containers() {
        let stops = Stops::default();
        let row = Some(Row::Container(1));
        assert!(may_stop(row, false, &stops));
        assert!(may_stop(Some(Row::Stack(1)), false, &stops));
        assert!(!may_stop(row, true, &stops), "a sheet is open");
        for row in [Row::Machine(1), Row::Group(1), Row::Process(1)] {
            assert!(!may_stop(Some(row), false, &stops), "{row:?}");
        }
        assert!(!may_stop(None, false, &stops));

        assert!(stops.begin());
        assert!(!may_stop(row, false, &stops), "another one is under way");
        assert!(!stops.begin());
        stops.end();
        assert!(may_stop(row, false, &stops) && stops.begin());
    }

    #[test]
    fn leave_to_quit_during_a_stop_does_not_cover_the_next() {
        let stops = Stops::default();
        assert_eq!(stops.to_wait_for(), None);
        stops.begin();
        let first = stops.to_wait_for().expect("the first one");
        stops.abandon(first);
        assert_eq!(stops.to_wait_for(), None);
        stops.end();
        assert_eq!(stops.to_wait_for(), None);

        stops.begin();
        let second = stops.to_wait_for().expect("asked again");
        // An answer about the first that comes late.
        stops.abandon(first);
        assert_eq!(stops.to_wait_for(), Some(second));
    }

    #[test]
    fn an_answer_nobody_looks_at_is_dropped() {
        assert_eq!(arrival(false, true), Arrival::Drop);
        assert_eq!(arrival(false, false), Arrival::Drop);
        assert_eq!(arrival(true, false), Arrival::Show);
        assert_eq!(arrival(true, true), Arrival::Keep);
    }

    #[test]
    fn the_engine_is_asked_only_for_rows_in_sight() {
        assert!(on_show(true, true, true));
        assert!(!on_show(false, true, true));
        assert!(!on_show(true, false, true));
        assert!(!on_show(true, true, false));
    }

    #[test]
    fn readings_take_turns() {
        let turn = Turn::default();
        assert!(turn.take());
        assert!(!turn.take(), "a second one while the first is under way");
        turn.give_back();
        assert!(turn.take());
    }

    #[test]
    fn the_report_says_what_became_of_each() {
        let names = ["db", "web"].map(str::to_owned);
        let (title, lines) = describe(&names, &[Outcome::Stopped, Outcome::Gone]);
        assert_eq!(title, "The 2 containers have stopped");
        assert_eq!(lines, ["db: stopped", "web: was no longer running"]);
        for left in [
            Outcome::Restarted,
            Outcome::UnknownStart,
            Outcome::Unchecked,
            Outcome::Refused,
            Outcome::NoAnswer,
        ] {
            let (title, lines) = describe(&names, &[Outcome::Stopped, left]);
            assert_eq!(title, "Not every container was stopped");
            assert_eq!(lines[0], "db: stopped");
            assert!(lines[1].starts_with("web: "), "{lines:?}");
            assert_ne!(lines[1], "web: stopped");
        }
    }
}
