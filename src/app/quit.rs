//! Quitting a process or a whole group, after the user confirms.
//!
//! Each target is captured with its [`Identity`] when the dialog opens, and
//! checked again before the signal goes out, so a process that exits while
//! the dialog is open, and whose pid is reused, is never hit by mistake.

use block2::RcBlock;
use libc::pid_t;
use monirust::group::Kind;
use monirust::monitor::{Filter, Sort};
use monirust::sys::{self, Identity, SignalError};
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle,
    NSApplicationActivationPolicy, NSModalResponse, NSRunningApplication,
};
use objc2_foundation::{NSObjectNSDelayedPerforming, NSString, ns_string};

use super::controller::Controller;
use super::rows::Row;

pub enum Target {
    Process {
        pid: pid_t,
        identity: Identity,
        name: String,
    },
    Group {
        name: String,
        kind: Kind,
        /// Processes of the current user; only those can be quit.
        members: Vec<(pid_t, Identity)>,
        /// Processes of other users, left running.
        others: usize,
        /// Members not shown in the table because Hide Apple Apps hides
        /// them; they are quit with the app all the same.
        hidden: usize,
    },
}

/// Whether the quit command applies to the current row. Called on every
/// menu and toolbar validation, so it allocates nothing.
pub fn can_quit(controller: &Controller) -> bool {
    let Some(row) = controller.target_row() else {
        return false;
    };
    let state = controller.state();
    let uid = sys::current_uid();
    match row {
        Row::Process(pid) => state
            .monitor
            .process(pid)
            .is_some_and(|process| pid > 1 && process.uid == uid),
        Row::Group(id) => state.monitor.group(id).is_some_and(|group| {
            // The macOS group includes loginwindow: quitting it all would
            // log the user out.
            group.kind() != Kind::System
                && group.members.iter().any(|pid| {
                    state
                        .monitor
                        .process(*pid)
                        .is_some_and(|process| process.uid == uid)
                })
        }),
    }
}

fn target(controller: &Controller) -> Option<Target> {
    if !can_quit(controller) {
        return None;
    }
    let row = controller.target_row()?;
    let state = controller.state();
    let uid = sys::current_uid();
    Some(match row {
        Row::Process(pid) => {
            let process = state.monitor.process(pid)?;
            Target::Process {
                pid,
                identity: process.identity,
                name: process.name.clone(),
            }
        }
        Row::Group(id) => {
            let group = state.monitor.group(id)?;
            let all = group
                .members
                .iter()
                .filter_map(|&pid| state.monitor.process(pid));
            let members: Vec<_> = all
                .clone()
                .filter(|process| process.uid == uid)
                .map(|process| (process.pid, process.identity))
                .collect();
            let mut shown = Vec::new();
            state.monitor.visible_members_with_hidden(
                id,
                Sort::default(),
                &Filter::default(),
                state.hidden,
                &mut shown,
            );
            Target::Group {
                name: group.name.clone(),
                kind: group.kind(),
                others: all.clone().count() - members.len(),
                hidden: all.count().saturating_sub(shown.len()),
                members,
            }
        }
    })
}

/// Asks for confirmation in a sheet, then quits.
pub fn confirm(controller: &Controller) {
    let Some(target) = target(controller) else {
        return;
    };
    let alert = NSAlert::new(controller.mtm());
    let (message, info) = describe(&target);
    alert.setMessageText(&NSString::from_str(&message));
    alert.setInformativeText(&NSString::from_str(&info));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.addButtonWithTitle(ns_string!("Quit"));
    alert.addButtonWithTitle(ns_string!("Force Quit"));
    // NSAlert gives a button titled Cancel the Escape key.
    alert.addButtonWithTitle(ns_string!("Cancel"));

    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let force = if response == NSAlertFirstButtonReturn {
            false
        } else if response == NSAlertSecondButtonReturn {
            true
        } else {
            return;
        };
        let denied = perform(&target, force);
        this.refresh_soon();
        if denied > 0 {
            let message = NSString::from_str(&format!(
                "{denied} {} could not be quit because {} to another user or to the system. \
                 Quitting {} needs administrator rights, which monirust does not ask for.",
                plural(denied, "process", "processes"),
                if denied == 1 {
                    "it belongs"
                } else {
                    "they belong"
                },
                if denied == 1 { "it" } else { "them" },
            ));
            // Wait for this sheet to close before opening the next.
            // SAFETY: `showQuitFailure:` takes one NSString.
            unsafe {
                this.performSelector_withObject_afterDelay(
                    sel!(showQuitFailure:),
                    Some(&message),
                    0.0,
                )
            };
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, Some(&handler));
}

pub fn show_failure(controller: &Controller, message: &NSString) {
    let alert = NSAlert::new(controller.mtm());
    alert.setMessageText(ns_string!("Some processes are still running"));
    alert.setInformativeText(message);
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
}

fn describe(target: &Target) -> (String, String) {
    const LOSS: &str = "Force Quit stops it at once, and any unsaved changes are lost.";
    match target {
        Target::Process { pid, name, .. } => (
            format!("Quit “{name}” (PID {pid})?"),
            format!("Quit asks the process to close as it normally would. {LOSS}"),
        ),
        Target::Group {
            name,
            kind,
            members,
            others,
            hidden,
        } => {
            let count = members.len() + others;
            let message = format!(
                "Quit “{name}” and its {count} {}?",
                plural(count, "process", "processes")
            );
            let mut info = match kind {
                Kind::App => format!("Quit asks the app to close as it normally would. {LOSS}"),
                _ => format!("Quit asks each process to close as it normally would. {LOSS}"),
            };
            if *others > 0 {
                info.push_str(&format!(
                    " {others} of them {} to another user and will keep running.",
                    if *others == 1 { "belongs" } else { "belong" }
                ));
            }
            if *hidden > 0 {
                info.push_str(&format!(
                    " {hidden} of them {} hidden by Hide Apple Apps.",
                    if *hidden == 1 { "is" } else { "are" }
                ));
            }
            (message, info)
        }
    }
}

/// Quits the target; returns how many processes refused for lack of rights.
fn perform(target: &Target, force: bool) -> usize {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    let denied = |result: Result<(), SignalError>| result == Err(SignalError::Denied);
    match target {
        Target::Process { pid, identity, .. } => {
            if !force && ask_app_to_quit(*pid, *identity) {
                return 0;
            }
            usize::from(denied(sys::signal(*pid, *identity, signal)))
        }
        Target::Group { members, .. } => {
            if !force {
                // Ask the apps to quit as from their own menu; helpers follow.
                let mut asked = false;
                for &(pid, identity) in members {
                    asked |= ask_app_to_quit(pid, identity);
                }
                if asked {
                    return 0;
                }
            }
            members
                .iter()
                .filter(|&&(pid, identity)| denied(sys::signal(pid, identity, signal)))
                .count()
        }
    }
}

/// Sends a regular app the same quit request as its Quit menu item, so it
/// can ask to save documents. `false` if the process is not such an app.
fn ask_app_to_quit(pid: pid_t, identity: Identity) -> bool {
    if sys::identity(pid) != Some(identity) {
        return false;
    }
    match NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        Some(app) if app.activationPolicy() == NSApplicationActivationPolicy::Regular => {
            app.terminate()
        }
        _ => false,
    }
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}
