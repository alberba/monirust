//! OrbStack's containers in the window: when they are read, and stopping them
//! after the user confirms.
//!
//! The engine is only asked while OrbStack's row is open and the window can be
//! seen, from a thread that lives for one reading, and never by two at once.
//! What it answers comes back to the main thread. Each container is captured
//! with its id and start when the sheet opens, and [`Socket::stop`] checks
//! both again.

use std::cell::Cell;
use std::panic::catch_unwind;
use std::time::Instant;

use block2::RcBlock;
use monirust::containers::{Container, Outcome, Reading, Socket, Target, Tracker};
use monirust::sys;
use monirust::texts;
use objc2::rc::autoreleasepool;
use objc2::{MainThreadOnly, Message};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSMenuItem, NSModalResponse,
};
use objc2_foundation::{MainThreadMarker, NSOperationQueue, NSString};

use super::controller::Controller;
use super::lang::ns;
use super::quit::line_list;
use super::rows::Row;

/// Home folder whose engine a test build talks to instead of OrbStack's, set
/// when compiling. Such a build never falls back to the real one.
const TEST_HOME: Option<&str> = option_env!("MONIRUST_TEST_ENGINE_HOME");

#[derive(Default)]
pub struct Runtime {
    reading: Turn,
    /// Whether containers are being stopped.
    stopping: Cell<bool>,
}

/// Lets one reading in at a time.
#[derive(Default)]
struct Turn(Cell<bool>);

impl Turn {
    /// Takes the turn, unless a reading has it.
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

/// Called after each sample of the window.
pub fn refresh(controller: &Controller) {
    if controller.shows_containers() {
        read(controller);
    } else {
        controller.update_containers(Tracker::pause);
    }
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

fn arrived(controller: &Controller, usage: bool, readings: Option<Vec<Reading>>) {
    controller.containers().reading.give_back();
    if !controller.shows_containers() {
        controller.update_containers(Tracker::pause);
        return;
    }
    if !usage && controller.shows_container_figures() {
        // The view changed meanwhile.
        read(controller);
    }
    let was_live = controller.state().containers.is_live();
    controller.update_containers(|containers| containers.update(readings));
    let opened = !was_live && controller.state().containers.is_live();
    autoreleasepool(|_| controller.show_containers(opened));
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

/// What the sheet asks about: the question, and each container by the name
/// shown.
struct Asked {
    question: String,
    names: Vec<String>,
    targets: Vec<Target>,
}

fn asked(controller: &Controller, row: Row) -> Option<Asked> {
    let state = controller.state();
    let containers = &state.containers;
    let (question, members): (String, Vec<&Container>) = match row {
        Row::Container(id) => {
            let container = containers.container(id)?;
            let question = texts::stop_container_question(&container.name);
            (question, vec![container])
        }
        Row::Stack(id) => {
            let members = containers.members(id);
            let name = &containers.stack(id)?.name;
            (
                texts::stop_containers_question(members.len(), name),
                members,
            )
        }
        _ => return None,
    };
    let target = |container: &&Container| Target {
        id: container.reading.id.clone(),
        started: container.reading.started,
    };
    Some(Asked {
        question,
        names: members
            .iter()
            .map(|container| container.name.clone())
            .collect(),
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
    matches!(
        controller.target_row(),
        Some(Row::Container(_) | Row::Stack(_))
    ) && controller.ui().window.attachedSheet().is_none()
        && !controller.containers().stopping.get()
}

/// Asks for confirmation for the current row in a sheet, then stops its
/// containers.
pub fn confirm(controller: &Controller) {
    if !can_stop(controller) {
        return;
    }
    let asked = controller
        .target_row()
        .and_then(|row| asked(controller, row));
    let Some(Asked {
        question,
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
            stop(&this, names.clone(), targets.clone());
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, Some(&handler));
}

fn stop(controller: &Controller, names: Vec<String>, targets: Vec<Target>) {
    let Some(socket) = socket() else {
        return;
    };
    let count = targets.len();
    let started = in_background(
        move || {
            catch_unwind(|| socket.stop(&targets))
                .unwrap_or_else(|_| vec![Outcome::NoAnswer; targets.len()])
        },
        {
            let names = names.clone();
            move |controller, outcomes: Vec<Outcome>| {
                controller.containers().stopping.set(false);
                report(controller, &names, &outcomes);
            }
        },
    );
    controller.containers().stopping.set(started);
    if !started {
        report(controller, &names, &vec![Outcome::Refused; count]);
    }
}

/// Says what became of each container.
fn report(controller: &Controller, names: &[String], outcomes: &[Outcome]) {
    controller.refresh_soon();
    let (title, lines) = describe(names, outcomes);
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&title));
    alert.setAccessoryView(Some(&line_list(controller, &lines, 420.0)));
    alert.addButtonWithTitle(&ns(texts::OK));
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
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
            Outcome::Refused => texts::WAS_REFUSED,
            Outcome::NoAnswer => texts::NO_ANSWER_YET,
        };
        format!("{name}: {what}")
    };
    (title, names.iter().zip(outcomes).map(line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for left in [Outcome::Restarted, Outcome::Refused, Outcome::NoAnswer] {
            let (title, lines) = describe(&names, &[Outcome::Stopped, left]);
            assert_eq!(title, "Not every container was stopped");
            assert_eq!(lines[0], "db: stopped");
            assert!(lines[1].starts_with("web: "), "{lines:?}");
            assert_ne!(lines[1], "web: stopped");
        }
    }
}
