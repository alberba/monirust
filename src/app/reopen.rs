//! Quit and Reopen: asks an app to quit, waits for its main process to exit
//! and opens the same bundle again. The rules are in [`monirust::reopen`].
//!
//! The wait is a look at the process every [`INTERVAL_SECONDS`], as brief as
//! it is rare, and lives only in the window: quitting monirust drops it.

use std::path::Path;

use block2::RcBlock;
use libc::pid_t;
use monirust::disk;
use monirust::group::Kind;
use monirust::reopen::{self, LIMIT_SECONDS, Main, Step};
use monirust::sys::{self, Identity};
use monirust::terminate::ask_app_to_quit;
#[cfg(not(test))]
use monirust::terminate::{is_main_process, is_regular_app, open_copies};
use monirust::texts;
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse};
use objc2_foundation::{NSObject, NSObjectNSDelayedPerforming};

use super::controller::Controller;
use super::lang::ns;
use super::rows::Row;
use super::updater;
#[cfg(test)]
use stand_in::{is_main_process, is_regular_app, open_copies};

/// Seconds between looks at the app that is quitting.
const INTERVAL_SECONDS: f64 = 0.25;

/// The app the sheet names: its bundle and its main process.
#[derive(Debug, Clone)]
struct Target {
    name: String,
    bundle: String,
    pid: pid_t,
    identity: Identity,
}

/// An app that was asked to quit and is to be opened again.
pub struct Pending {
    target: Target,
    asked: bool,
    /// It has quit, and macOS was asked to open it.
    opening: bool,
    /// On the clock that keeps going while the Mac sleeps.
    deadline_ns: u64,
}

/// Whether the command applies to the current row and can open its
/// confirmation sheet now. One app at a time.
pub fn can_reopen(controller: &Controller) -> bool {
    controller.ui().window.attachedSheet().is_none()
        && !is_pending(controller)
        && target(controller).is_some()
}

pub fn is_pending(controller: &Controller) -> bool {
    controller.pending_reopen().borrow().is_some()
}

fn target(controller: &Controller) -> Option<Target> {
    let Row::Group(id) = controller.target_row()? else {
        return None;
    };
    let state = controller.state();
    let group = state.monitor.group(id).filter(|g| g.kind() == Kind::App)?;
    let bundle = group.key.bundle()?;
    let own = pid_t::try_from(std::process::id()).ok()?;
    if group.members.contains(&own) || !reopen::can_reopen_bundle(bundle) || !may_exist(bundle) {
        return None;
    }
    let mains: Vec<Main> = group
        .members
        .iter()
        .filter(|&&pid| is_main_process(pid, bundle))
        .filter_map(|&pid| state.monitor.process(pid))
        .map(|process| Main {
            pid: process.pid,
            uid: process.uid,
            regular: is_regular_app(process.pid, process.identity),
            job: sys::process_strings(process.pid).and_then(|strings| strings.launchd_job),
        })
        .collect();
    let process = state
        .monitor
        .process(reopen::main_process(&mains, sys::current_uid())?)?;
    // The last sample may be older than another copy.
    if is_open_again(bundle, process.identity) {
        return None;
    }
    Some(Target {
        name: group.shown_name.to_string(),
        bundle: bundle.to_owned(),
        pid: process.pid,
        identity: process.identity,
    })
}

fn is_open_again(bundle: &str, old: Identity) -> bool {
    open_copies(bundle).iter().any(|&id| id != old.unique_id)
}

/// Whether the bundle is there, for all that can be known without a permission
/// prompt or a wait: in a guarded folder or on another volume it is taken to
/// be, and opening it says otherwise.
fn may_exist(bundle: &str) -> bool {
    disk::readable(bundle).is_none_or(|bundle| bundle.is_dir())
}

/// Asks for confirmation for the current row in a sheet, then starts.
pub fn confirm(controller: &Controller) {
    if !can_reopen(controller) {
        return;
    }
    let Some(target) = target(controller) else {
        return;
    };
    let alert = NSAlert::new(controller.mtm());
    alert.setMessageText(&ns(texts::reopen_app_question(&target.name)));
    alert.setInformativeText(&ns(texts::reopen_app_info(LIMIT_SECONDS)));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.addButtonWithTitle(&ns(texts::QUIT_AND_REOPEN));
    // NSAlert gives a button titled Cancel the Escape key.
    alert.addButtonWithTitle(&ns(texts::CANCEL));
    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if response == NSAlertFirstButtonReturn {
            start(&this, target.clone());
        }
    });
    alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), Some(&handler));
}

fn start(controller: &Controller, target: Target) {
    let asked = ask_app_to_quit(target.pid, target.identity);
    controller.pending_reopen().replace(Some(Pending {
        target,
        asked,
        opening: false,
        deadline_ns: sys::clock().total_ns + LIMIT_SECONDS * 1_000_000_000,
    }));
    controller.refresh_soon();
    // After the confirmation has closed, as it can end in another sheet.
    look_after(controller, 0.0);
}

fn look_after(controller: &Controller, delay: f64) {
    // SAFETY: `checkReopen:` takes one object argument (ignored).
    unsafe {
        // One look at a time, should a dropped reopen have left its own.
        NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(
            controller,
            sel!(checkReopen:),
            None,
        );
        controller.performSelector_withObject_afterDelay(sel!(checkReopen:), None, delay);
    }
}

/// Forgets the pending reopen of an app that the user has now asked to just
/// quit: `quits` says whether a process is one of those. `true` if it is too
/// late for that, as macOS is already opening it.
pub fn drop_if(controller: &Controller, quits: impl Fn(pid_t, Identity) -> bool) -> bool {
    let mut slot = controller.pending_reopen().borrow_mut();
    let named = slot
        .as_ref()
        .filter(|pending| quits(pending.target.pid, pending.target.identity));
    let opening = named.map(|pending| pending.opening);
    if opening == Some(false) {
        *slot = None;
    }
    opening == Some(true)
}

/// Whether the very process that was asked to quit is still there.
fn is_running(target: &Target) -> bool {
    // A process that runs another program is still the same process. One the
    // kernel no longer knows must be gone for macOS too, or opening the app
    // would only bring the old copy to the front.
    match sys::identity(target.pid) {
        Some(now) => now.unique_id == target.identity.unique_id,
        None => is_main_process(target.pid, &target.bundle),
    }
}

/// Looks at the app that is quitting, and opens it, reports or looks again.
pub fn check(controller: &Controller) {
    // Whatever the step is, only a wait or the opening puts it back.
    let pending = {
        let mut slot = controller.pending_reopen().borrow_mut();
        slot.take_if(|pending| !pending.opening)
    };
    let Some(mut pending) = pending else {
        return;
    };
    let target = &pending.target;
    let step = reopen::step(
        pending.asked,
        pending.deadline_ns,
        sys::clock().total_ns,
        is_running(target),
        || is_open_again(&target.bundle, target.identity),
        || may_exist(&target.bundle),
    );
    let Target { name, bundle, .. } = &pending.target;
    let reason = match step {
        Step::Wait => {
            controller.pending_reopen().replace(Some(pending));
            look_after(controller, INTERVAL_SECONDS);
            return;
        }
        Step::AlreadyOpen => {
            controller.refresh_soon();
            return;
        }
        Step::Open => {
            let (name, bundle) = (name.clone(), bundle.clone());
            pending.opening = true;
            controller.pending_reopen().replace(Some(pending));
            updater::open_app(controller, Path::new(&bundle), move |controller, error| {
                controller.pending_reopen().take();
                controller.refresh_soon();
                if let Some(error) = error {
                    report(controller, &name, &texts::app_not_opened(error));
                }
            });
            return;
        }
        Step::NotAsked => texts::APP_NOT_ASKED.get().to_owned(),
        Step::StillRunning => texts::app_still_running(LIMIT_SECONDS),
        Step::TooLate => texts::app_quit_late(LIMIT_SECONDS),
        Step::BundleGone => texts::APP_GONE.get().to_owned(),
    };
    controller.refresh_soon();
    report(controller, name, &reason);
}

/// Says in a sheet why the app was not reopened. AppKit shows it when any
/// other sheet closes.
fn report(controller: &Controller, name: &str, reason: &str) {
    let title: &str = &texts::app_not_reopened(name);
    updater::present_alert(controller, NSAlertStyle::Warning, title, reason);
}

/// The app the sheet for the selected row would name if process `main` were the
/// only copy of its app, without showing it. For `tests/window.rs`, which opens
/// no app of macOS.
#[cfg(test)]
#[allow(dead_code)]
pub fn preview(controller: &Controller, main: pid_t) -> Option<String> {
    stand_in::MAIN.set(Some(main));
    let target = target(controller);
    stand_in::MAIN.set(None);
    target.map(|target| target.name)
}

/// What macOS says of the apps that are open, but for [`preview`].
#[cfg(test)]
mod stand_in {
    use std::cell::Cell;

    use libc::pid_t;
    use monirust::sys::{self, Identity};
    use monirust::terminate;

    thread_local! {
        pub static MAIN: Cell<Option<pid_t>> = const { Cell::new(None) };
    }

    pub fn is_main_process(pid: pid_t, bundle: &str) -> bool {
        MAIN.get().map_or_else(
            || terminate::is_main_process(pid, bundle),
            |main| main == pid,
        )
    }

    pub fn is_regular_app(pid: pid_t, identity: Identity) -> bool {
        MAIN.get().map_or_else(
            || terminate::is_regular_app(pid, identity),
            |main| main == pid,
        )
    }

    pub fn open_copies(bundle: &str) -> Vec<u64> {
        MAIN.get().map_or_else(
            || terminate::open_copies(bundle),
            |main| {
                let identity = sys::identity(main);
                identity.iter().map(|now| now.unique_id).collect()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder::TestFolder;

    #[test]
    fn an_app_replaced_by_a_link_is_not_followed_where_it_may_not() {
        let folder = TestFolder::new();
        std::fs::create_dir_all(folder.join("There.app")).unwrap();
        // Not a folder, and not on the startup disk: saying that no app is
        // there would take following the link.
        std::os::unix::fs::symlink("/dev/null", folder.join("Away.app")).unwrap();
        let seen = ["There.app", "Away.app", "Gone.app"]
            .map(|app| may_exist(folder.join(app).to_str().unwrap()));
        assert_eq!(seen, [true, true, false]);
    }
}
