//! Quitting a process or a whole group, after the user confirms.
//!
//! Each target is captured with its [`Identity`] when the dialog opens, and
//! checked again before the signal goes out, so a process that exits while
//! the dialog is open, and whose pid is reused, is never hit by mistake.

use block2::RcBlock;
use libc::pid_t;
use monirust::abandoned::{self, QuitOutcome};
use monirust::group::{self, Kind};
use monirust::monitor::{Filter, Sort};
use monirust::sys::{self, Identity, SignalError};
use monirust::terminate::{ask_app_to_quit, is_main_process};
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle, NSBorderType,
    NSButton, NSButtonType, NSColor, NSControlStateValueOn, NSFont, NSLineBreakMode,
    NSModalResponse, NSScrollView, NSTextField, NSView,
};
use objc2_foundation::{NSObjectNSDelayedPerforming, NSPoint, NSRect, NSSize, NSString, ns_string};

use super::controller::Controller;
use super::rows::Row;

pub enum Target {
    Process {
        pid: pid_t,
        identity: Identity,
        name: String,
    },
    Project {
        name: String,
        /// The app it is in, which keeps running.
        app: String,
        /// Processes of the current user, by the name shown.
        members: Vec<(pid_t, Identity, String)>,
        others: usize,
        hidden: usize,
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

/// Whether the quit command applies to the current row and can open its
/// confirmation sheet now. Called on every menu and toolbar validation, so
/// it allocates nothing.
pub fn can_quit(controller: &Controller) -> bool {
    controller.ui().window.attachedSheet().is_none()
        && controller
            .target_row()
            .is_some_and(|row| can_quit_row(controller, row))
}

/// Whether `row` can be quit by the current user.
pub fn can_quit_row(controller: &Controller, row: Row) -> bool {
    let state = controller.state();
    let uid = sys::current_uid();
    match row {
        Row::Process(pid) => state
            .monitor
            .process(pid)
            .is_some_and(|process| pid > 1 && process.uid == uid),
        Row::Project(id) => state.monitor.project(id).is_some_and(|project| {
            project.members.iter().any(|&pid| {
                state
                    .monitor
                    .process(pid)
                    .is_some_and(|process| process.uid == uid)
            })
        }),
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

fn target(controller: &Controller, row: Row) -> Option<Target> {
    if !can_quit_row(controller, row) {
        return None;
    }
    let state = controller.state();
    let uid = sys::current_uid();
    Some(match row {
        Row::Process(pid) => {
            let process = state.monitor.process(pid)?;
            Target::Process {
                pid,
                identity: process.identity,
                name: process.display_name().to_owned(),
            }
        }
        Row::Project(id) => {
            let project = state.monitor.project(id)?;
            let group = state.monitor.group(project.group)?;
            // The monitor keeps the app itself out of its projects; ask macOS
            // too, as quitting it here would be a surprise.
            let bundle = group.key.bundle()?;
            let all: Vec<_> = project
                .members
                .iter()
                .filter(|&&pid| !is_main_process(pid, bundle))
                .filter_map(|&pid| state.monitor.process(pid))
                .collect();
            let mut members: Vec<_> = all
                .iter()
                .filter(|process| process.uid == uid)
                .map(|process| {
                    let name = process.display_name().to_owned();
                    (process.pid, process.identity, name)
                })
                .collect();
            members.sort_by_key(|(pid, _, name)| (name.to_lowercase(), *pid));
            let shown = state
                .monitor
                .visible_project_figures(id, &Filter::default(), state.hidden)
                .map_or(0, |figures| figures.members);
            Target::Project {
                name: project.name.clone(),
                app: group.name.clone(),
                others: all.len() - members.len(),
                hidden: all.len().saturating_sub(shown),
                members,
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

/// Asks for confirmation for the selected row in a sheet, then quits.
pub fn confirm(controller: &Controller) {
    if controller.ui().window.attachedSheet().is_some() {
        return;
    }
    if let Some(row) = controller.target_row() {
        confirm_row(controller, row);
    }
}

/// Asks for confirmation for `row` in a sheet, then quits.
pub fn confirm_row(controller: &Controller, row: Row) {
    let Some(target) = target(controller, row) else {
        return;
    };
    let alert = NSAlert::new(controller.mtm());
    let (message, info) = describe(&target);
    alert.setMessageText(&NSString::from_str(&message));
    alert.setInformativeText(&NSString::from_str(&info));
    alert.setAlertStyle(NSAlertStyle::Warning);
    if let Target::Project { members, .. } = &target {
        alert.setAccessoryView(Some(&process_list(controller, members)));
    }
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

/// The processes a project's confirmation is about to quit, one per line.
fn process_list(
    controller: &Controller,
    members: &[(pid_t, Identity, String)],
) -> objc2::rc::Retained<NSView> {
    const WIDTH: f64 = 320.0;
    const LINE_HEIGHT: f64 = 16.0;
    const MAX_LINES: usize = 10;
    let mtm = controller.mtm();
    let lines: Vec<String> = members
        .iter()
        .map(|(pid, _, name)| format!("{name} (PID {pid})"))
        .collect();
    let height = lines.len() as f64 * LINE_HEIGHT;
    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, height)),
    );
    for (index, line) in lines.iter().enumerate() {
        let label = NSTextField::labelWithString(&NSString::from_str(line), mtm);
        label.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        label.setFrame(NSRect::new(
            NSPoint::new(0.0, height - (index + 1) as f64 * LINE_HEIGHT),
            NSSize::new(WIDTH - 16.0, LINE_HEIGHT),
        ));
        content.addSubview(&label);
    }
    let visible = lines.len().min(MAX_LINES) as f64 * LINE_HEIGHT;
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, visible)),
    );
    scroll.setHasVerticalScroller(lines.len() > MAX_LINES);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setDocumentView(Some(&content));
    // The list reads from the top.
    let clip = scroll.contentView();
    clip.scrollToPoint(NSPoint::new(0.0, height - visible));
    scroll.reflectScrolledClipView(&clip);
    objc2::rc::Retained::into_super(scroll)
}

fn describe(target: &Target) -> (String, String) {
    const LOSS: &str = "Force Quit stops it at once, and any unsaved changes are lost.";
    match target {
        Target::Process { pid, name, .. } => (
            format!("Quit “{name}” (PID {pid})?"),
            format!("Quit asks the process to close as it normally would. {LOSS}"),
        ),
        Target::Project {
            name,
            app,
            members,
            others,
            hidden,
        } => {
            let mut info = format!(
                "Quit asks each process below to close as it normally would. {LOSS} \
                 “{app}” itself keeps running."
            );
            note_exceptions(&mut info, *others, *hidden);
            (quit_question(name, members.len() + others), info)
        }
        Target::Group {
            name,
            kind,
            members,
            others,
            hidden,
        } => {
            let message = quit_question(name, members.len() + others);
            let mut info = match kind {
                Kind::App => format!("Quit asks the app to close as it normally would. {LOSS}"),
                _ => format!("Quit asks each process to close as it normally would. {LOSS}"),
            };
            note_exceptions(&mut info, *others, *hidden);
            (message, info)
        }
    }
}

fn quit_question(name: &str, count: usize) -> String {
    format!(
        "Quit “{name}” and its {count} {}?",
        plural(count, "process", "processes")
    )
}

fn note_exceptions(info: &mut String, others: usize, hidden: usize) {
    if others > 0 {
        info.push_str(&format!(
            " {others} of them {} to another user and will keep running.",
            if others == 1 { "belongs" } else { "belong" }
        ));
    }
    if hidden > 0 {
        info.push_str(&format!(
            " {hidden} of them {} hidden by Hide Apple Apps.",
            if hidden == 1 { "is" } else { "are" }
        ));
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
        // Each on its own: unlike an app's helpers, none follows another.
        Target::Project { members, .. } => members
            .iter()
            .filter(|(pid, identity, _)| {
                (force || !ask_app_to_quit(*pid, *identity))
                    && denied(sys::signal(*pid, *identity, signal))
            })
            .count(),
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

/// Seconds between SIGTERM and SIGKILL for abandoned processes that stay.
const GRACE_SECONDS: f64 = 3.0;

#[derive(Debug, Clone)]
struct AbandonedEntry {
    pid: pid_t,
    identity: Identity,
    name: String,
    app: String,
    reason: String,
    memory: Option<u64>,
}

/// State kept between confirming the sheet and sending SIGKILL.
pub struct PendingAbandoned {
    terms: Vec<(pid_t, Identity)>,
    outcome: QuitOutcome,
}

/// Whether the View command and toolbar button have anything to do. While a
/// batch is in its SIGTERM grace period the command is disabled so a second
/// confirmation cannot replace the pending batch.
pub fn has_abandoned(controller: &Controller) -> bool {
    let count = {
        let state = controller.state();
        state.monitor.abandoned_count(state.hidden)
    };
    // A second sheet would queue behind an open one and do nothing once
    // confirmed, so the command waits until no sheet is attached.
    count > 0
        && !controller.has_pending_abandoned()
        && controller.ui().window.attachedSheet().is_none()
}

fn abandoned_entries(controller: &Controller) -> Vec<AbandonedEntry> {
    let state = controller.state();
    let now = sys::now_ns();
    let mut entries = Vec::new();
    for process in state.monitor.abandoned_processes(state.hidden) {
        let Some(reason) = process.abandoned_reason(now) else {
            continue;
        };
        let app = process
            .starter_app
            .as_deref()
            .map(group::bundle_name)
            .or(process.bundle_id.as_deref())
            .unwrap_or("an app")
            .to_owned();
        entries.push(AbandonedEntry {
            pid: process.pid,
            identity: process.identity,
            name: process.display_name().to_owned(),
            app,
            reason,
            // Views without a Memory column do not read it; the sheet does.
            memory: process
                .memory
                .or_else(|| sys::usage(process.pid, false, false).map(|usage| usage.footprint)),
        });
    }
    entries.sort_by(|a, b| {
        a.app
            .to_lowercase()
            .cmp(&b.app.to_lowercase())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    entries
}

struct AbandonedList {
    view: objc2::rc::Retained<NSView>,
    checkboxes: Vec<objc2::rc::Retained<NSButton>>,
}

fn build_abandoned_list(controller: &Controller, entries: &[AbandonedEntry]) -> AbandonedList {
    const WIDTH: f64 = 560.0;
    const ROW_HEIGHT: f64 = 52.0;
    const MAX_VISIBLE_HEIGHT: f64 = 260.0;
    let mtm = controller.mtm();
    let total_height = (entries.len() as f64 * ROW_HEIGHT).max(ROW_HEIGHT);
    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, total_height)),
    );
    let mut checkboxes = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let y = total_height - (index as f64 + 1.0) * ROW_HEIGHT;
        let checkbox = NSButton::initWithFrame(
            NSButton::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, y + 31.0), NSSize::new(WIDTH, 20.0)),
        );
        checkbox.setButtonType(NSButtonType::Switch);
        let memory = controller.state().memory_text(entry.memory);
        let title = format!(
            "{} (PID {}) — {} — {memory}",
            entry.name, entry.pid, entry.app
        );
        checkbox.setTitle(&NSString::from_str(&title));
        checkbox.setState(NSControlStateValueOn);
        checkbox.setToolTip(Some(&NSString::from_str(&format!(
            "{} · {memory}",
            entry.reason
        ))));
        content.addSubview(&checkbox);

        let reason = NSTextField::wrappingLabelWithString(&NSString::from_str(&entry.reason), mtm);
        reason.setFrame(NSRect::new(
            NSPoint::new(20.0, y + 2.0),
            NSSize::new(WIDTH - 20.0, 29.0),
        ));
        reason.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        reason.setTextColor(Some(&NSColor::secondaryLabelColor()));
        reason.setMaximumNumberOfLines(2);
        reason.setUsesSingleLineMode(false);
        reason.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        content.addSubview(&reason);
        checkboxes.push(checkbox);
    }
    let visible_height = total_height.min(MAX_VISIBLE_HEIGHT);
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, visible_height)),
    );
    scroll.setHasVerticalScroller(total_height > MAX_VISIBLE_HEIGHT);
    scroll.setAutohidesScrollers(true);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setDocumentView(Some(&content));
    AbandonedList {
        view: objc2::rc::Retained::into_super(scroll),
        checkboxes,
    }
}

/// Lists the abandoned processes in a confirmation sheet; confirming checks
/// them again before signalling.
pub fn confirm_abandoned(controller: &Controller) {
    if controller.has_pending_abandoned() {
        return;
    }
    let entries = abandoned_entries(controller);
    if entries.is_empty() {
        return;
    }
    let mtm = controller.mtm();
    let alert = NSAlert::new(mtm);
    let count = entries.len();
    alert.setMessageText(&NSString::from_str(&format!(
        "Quit {count} abandoned {}?",
        plural(count, "process", "processes")
    )));
    alert.setInformativeText(ns_string!(
        "monirust checks each selected process again, asks it to quit, and stops it by force a few seconds later if it is still running. Unsaved changes in them may be lost."
    ));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.addButtonWithTitle(ns_string!("Quit"));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let list = build_abandoned_list(controller, &entries);
    alert.setAccessoryView(Some(&list.view));

    let buttons = list.checkboxes;
    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        let mut ticked = Vec::new();
        for (entry, checkbox) in entries.iter().zip(buttons.iter()) {
            if checkbox.state() == NSControlStateValueOn {
                ticked.push((entry.pid, entry.identity));
            }
        }
        quit_ticked(&this, ticked);
    });
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, Some(&handler));
}

fn quit_ticked(controller: &Controller, targets: Vec<(pid_t, Identity)>) {
    if controller.has_pending_abandoned() {
        return;
    }
    let uid = sys::current_uid();
    let ignored = controller.state().monitor.ignored().clone();
    let stopping = abandoned::terminate_abandoned(&targets, uid, &ignored);
    let has_terms = stopping.has_terms();
    controller.set_pending_abandoned(Some(PendingAbandoned {
        terms: stopping.terms,
        outcome: stopping.outcome,
    }));
    let delay = if has_terms { GRACE_SECONDS } else { 0.0 };
    // SAFETY: `finishAbandonedQuit:` takes one object argument (ignored).
    unsafe {
        controller.performSelector_withObject_afterDelay(sel!(finishAbandonedQuit:), None, delay);
    }
}

/// Sends SIGKILL to those still alive after the grace period and reports.
pub fn finish_abandoned(controller: &Controller) {
    let Some(pending) = controller.take_pending_abandoned() else {
        return;
    };
    let outcome = abandoned::force_abandoned(&pending.terms, pending.outcome);
    controller.refresh_soon();
    let mtm = controller.mtm();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("Abandoned processes"));
    alert.setInformativeText(&NSString::from_str(&abandoned::outcome_text(&outcome)));
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.addButtonWithTitle(ns_string!("OK"));
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}
