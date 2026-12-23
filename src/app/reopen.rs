//! Quit and Reopen: asks an app to quit, waits for its main process to exit
//! and opens the same bundle again. The rules are in [`monirust::reopen`].
//!
//! The wait is a look at the process every [`INTERVAL_SECONDS`], as brief as
//! it is rare, and lives only in the window: quitting monirust drops it.

use std::path::Path;

use block2::RcBlock;
use libc::pid_t;
use monirust::group::Kind;
use monirust::reopen::{self, LIMIT_SECONDS, Main, Seen, Step};
use monirust::sys::{self, Identity};
use monirust::terminate::{ask_app_to_quit, is_main_process, is_open_again, is_regular_app};
use monirust::texts;
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse};
use objc2_foundation::{NSObject, NSObjectNSDelayedPerforming};

use super::controller::Controller;
use super::lang::ns;
use super::rows::Row;
use super::updater;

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
    if group.members.contains(&own)
        || !reopen::can_reopen_bundle(bundle)
        || !Path::new(bundle).is_dir()
    {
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
            job: sys::process_strings(process.pid).is_some_and(|strings| strings.launchd_job),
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
        name: group.name.clone(),
        bundle: bundle.to_owned(),
        pid: process.pid,
        identity: process.identity,
    })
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
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, Some(&handler));
}

fn start(controller: &Controller, target: Target) {
    let asked = ask_app_to_quit(target.pid, target.identity);
    controller.pending_reopen().replace(Some(Pending {
        target,
        asked,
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
/// quit: `quits` says whether a process is one of those.
pub fn drop_if(controller: &Controller, quits: impl Fn(pid_t, Identity) -> bool) {
    controller
        .pending_reopen()
        .borrow_mut()
        .take_if(|pending| quits(pending.target.pid, pending.target.identity));
}

fn see(target: &Target) -> Seen {
    let Target {
        bundle,
        pid,
        identity,
        ..
    } = target;
    Seen {
        // A process that runs another program is still the same process. One
        // the kernel no longer knows must be gone for macOS too, or opening
        // the app would only bring the old copy to the front.
        running: match sys::identity(*pid) {
            Some(now) => now.unique_id == identity.unique_id,
            None => is_main_process(*pid, bundle),
        },
        open_again: is_open_again(bundle, *identity),
        bundle_exists: Path::new(bundle).is_dir(),
    }
}

/// Looks at the app that is quitting, and opens it, reports or looks again.
pub fn check(controller: &Controller) {
    // Whatever the step is, only a wait puts it back.
    let Some(pending) = controller.pending_reopen().take() else {
        return;
    };
    let step = reopen::step(
        pending.asked,
        pending.deadline_ns,
        sys::clock().total_ns,
        see(&pending.target),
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
            let name = name.clone();
            updater::open_app(controller, Path::new(bundle), move |controller, error| {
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
