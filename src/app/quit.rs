//! Quitting a process or a whole group, after the user confirms.
//!
//! Each target is captured with its [`Identity`] when the dialog opens, and
//! checked again before the signal goes out, so a process that exits while
//! the dialog is open, and whose pid is reused, is never hit by mistake.

use block2::RcBlock;
use libc::pid_t;
use monirust::abandoned::{self, QuitOutcome};
use monirust::group::{self, Kind};
use monirust::monitor::{Filter, Monitor, Sort};
use monirust::reopen::came_back;
use monirust::sys::{self, Identity, SignalError};
use monirust::terminate::{ask_app_to_quit, is_main_process, open_copies};
use monirust::texts;
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle, NSBorderType,
    NSButton, NSButtonType, NSColor, NSControlStateValueOn, NSFont, NSLineBreakMode,
    NSModalResponse, NSScrollView, NSTextField, NSView,
};
use objc2_foundation::{NSObjectNSDelayedPerforming, NSPoint, NSRect, NSSize, NSString};

use super::controller::Controller;
use super::lang::ns;
use super::reopen;
use super::rows::Row;
use super::updater;

pub enum Target {
    Process {
        pid: pid_t,
        identity: Identity,
        name: String,
        /// Processes folded in its row, which are not quit.
        held: usize,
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

impl Target {
    /// Whether the process is one of those to quit.
    fn includes(&self, pid: pid_t, identity: Identity) -> bool {
        match self {
            Target::Process {
                pid: own,
                identity: known,
                ..
            } => (*own, *known) == (pid, identity),
            Target::Project { members, .. } => members
                .iter()
                .any(|(member, known, _)| (*member, *known) == (pid, identity)),
            Target::Group { members, .. } => members.contains(&(pid, identity)),
        }
    }
}

/// The main processes, by unique id, that a sheet names when it asks about an
/// app, to know at the click whether a new copy has replaced them.
struct NamedApp {
    name: String,
    bundle: String,
    mains: Vec<u64>,
}

impl NamedApp {
    fn new(controller: &Controller, row: Row, target: &Target) -> Option<NamedApp> {
        let state = controller.state();
        let group = match row {
            Row::Process(pid) | Row::Holder(pid) => state.monitor.process(pid)?.group,
            Row::Group(id) => id,
            _ => return None,
        };
        let group = state.monitor.group(group)?;
        let bundle = group.key.bundle()?;
        let mains = group
            .members
            .iter()
            .filter_map(|&pid| state.monitor.process(pid))
            .filter(|process| target.includes(process.pid, process.identity))
            .filter(|process| is_main_process(process.pid, bundle))
            .map(|process| process.identity.unique_id)
            .collect();
        Some(NamedApp {
            name: group.name.clone(),
            bundle: bundle.to_owned(),
            mains,
        })
    }

    fn came_back(&self) -> bool {
        came_back(&self.mains, &open_copies(&self.bundle))
    }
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
    user_can_quit(&controller.state().monitor, row, sys::current_uid())
}

/// Whether the user `uid` can quit `row`.
fn user_can_quit(monitor: &Monitor, row: Row, uid: u32) -> bool {
    let owned = |pid: &pid_t| {
        monitor
            .process(*pid)
            .is_some_and(|process| process.uid == uid)
    };
    match row {
        Row::Process(pid) | Row::Holder(pid) => pid > 1 && owned(&pid),
        // An area is a part of the macOS group, which cannot be quit.
        Row::Project(id) => monitor
            .project(id)
            .is_some_and(|project| project.area().is_none() && project.members.iter().any(owned)),
        // The macOS group includes loginwindow: quitting it all would log the
        // user out.
        Row::Group(id) => monitor
            .group(id)
            .is_some_and(|group| group.kind() != Kind::System && group.members.iter().any(owned)),
        // No process to quit: see `containers` for how they are stopped.
        Row::Stack(_) | Row::Container(_) | Row::Machine(_) => false,
    }
}

fn target(controller: &Controller, row: Row) -> Option<Target> {
    if !can_quit_row(controller, row) {
        return None;
    }
    let state = controller.state();
    let uid = sys::current_uid();
    Some(match row {
        Row::Process(pid) | Row::Holder(pid) => {
            let process = state.monitor.process(pid)?;
            Target::Process {
                pid,
                identity: process.identity,
                name: process.display_name().to_owned(),
                held: process.held.len(),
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
        Row::Stack(_) | Row::Container(_) | Row::Machine(_) => return None,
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
    let app = NamedApp::new(controller, row, &target);
    let alert = NSAlert::new(controller.mtm());
    let (message, info) = describe(&target);
    alert.setMessageText(&NSString::from_str(&message));
    alert.setInformativeText(&NSString::from_str(&info));
    alert.setAlertStyle(NSAlertStyle::Warning);
    if let Target::Project { members, .. } = &target {
        alert.setAccessoryView(Some(&process_list(controller, members)));
    }
    alert.addButtonWithTitle(&ns(texts::QUIT));
    alert.addButtonWithTitle(&ns(texts::FORCE_QUIT));
    // NSAlert gives a button titled Cancel the Escape key.
    alert.addButtonWithTitle(&ns(texts::CANCEL));

    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let force = if response == NSAlertFirstButtonReturn {
            false
        } else if response == NSAlertSecondButtonReturn {
            true
        } else {
            return;
        };
        // The latest order wins: this app is to stay closed.
        let opening = reopen::drop_if(&this, |pid, identity| target.includes(pid, identity));
        if let Some(app) = &app
            && (opening || app.came_back())
        {
            // The sheet did not name the new copy, so it is left alone. AppKit
            // shows this once the sheet has closed.
            updater::present_alert(
                &this,
                NSAlertStyle::Informational,
                &texts::app_came_back(&app.name),
                texts::APP_CAME_BACK_INFO.get(),
            );
            this.refresh_soon();
            return;
        }
        let denied = perform(&target, force);
        this.refresh_soon();
        if denied > 0 {
            let message = NSString::from_str(&texts::not_allowed(denied));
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
    alert.setMessageText(&ns(texts::STILL_RUNNING));
    alert.setInformativeText(message);
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
}

/// The processes a project's confirmation is about to quit, one per line.
fn process_list(
    controller: &Controller,
    members: &[(pid_t, Identity, String)],
) -> objc2::rc::Retained<NSView> {
    let lines: Vec<String> = members
        .iter()
        .map(|(pid, _, name)| format!("{name} (PID {pid})"))
        .collect();
    line_list(controller, &lines, 320.0)
}

/// A list for the inside of an alert, which scrolls when it is long.
pub(super) fn line_list(
    controller: &Controller,
    lines: &[String],
    width: f64,
) -> objc2::rc::Retained<NSView> {
    const LINE_HEIGHT: f64 = 16.0;
    const MAX_LINES: usize = 10;
    let mtm = controller.mtm();
    let height = lines.len() as f64 * LINE_HEIGHT;
    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
    );
    for (index, line) in lines.iter().enumerate() {
        let label = NSTextField::labelWithString(&NSString::from_str(line), mtm);
        label.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        label.setFrame(NSRect::new(
            NSPoint::new(0.0, height - (index + 1) as f64 * LINE_HEIGHT),
            NSSize::new(width - 16.0, LINE_HEIGHT),
        ));
        label.setToolTip(Some(&NSString::from_str(line)));
        content.addSubview(&label);
    }
    let visible = lines.len().min(MAX_LINES) as f64 * LINE_HEIGHT;
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, visible)),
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
    let loss = texts::FORCE_QUIT_LOSS;
    match target {
        Target::Process {
            pid, name, held, ..
        } => {
            let mut info = format!("{} {loss}", texts::QUIT_ASKS_PROCESS);
            if *held > 0 {
                info.push(' ');
                info.push_str(&texts::only_this_process(*held));
            }
            (texts::quit_process_question(name, pid), info)
        }
        Target::Project {
            name,
            app,
            members,
            others,
            hidden,
        } => {
            let mut info = format!(
                "{} {loss} {}",
                texts::QUIT_ASKS_EACH_BELOW,
                texts::app_keeps_running(app)
            );
            note_exceptions(&mut info, *others, *hidden);
            (
                texts::quit_group_question(members.len() + others, name),
                info,
            )
        }
        Target::Group {
            name,
            kind,
            members,
            others,
            hidden,
        } => {
            let message = texts::quit_group_question(members.len() + others, name);
            let mut info = match kind {
                Kind::App => format!("{} {loss}", texts::QUIT_ASKS_APP),
                _ => format!("{} {loss}", texts::QUIT_ASKS_EACH),
            };
            note_exceptions(&mut info, *others, *hidden);
            (message, info)
        }
    }
}

fn note_exceptions(info: &mut String, others: usize, hidden: usize) {
    if others > 0 {
        info.push(' ');
        info.push_str(&texts::others_keep_running(others));
    }
    if hidden > 0 {
        info.push(' ');
        info.push_str(&texts::hidden_too(hidden, texts::HIDE_APPLE));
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
            .unwrap_or(texts::AN_APP.get())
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
    alert.setMessageText(&NSString::from_str(&texts::quit_abandoned_question(count)));
    alert.setInformativeText(&ns(texts::ABANDONED_INFO));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.addButtonWithTitle(&ns(texts::QUIT));
    alert.addButtonWithTitle(&ns(texts::CANCEL));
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
    alert.setMessageText(&ns(texts::ABANDONED_DONE));
    alert.setInformativeText(&NSString::from_str(&abandoned::outcome_text(&outcome)));
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.addButtonWithTitle(&ns(texts::OK));
    alert.beginSheetModalForWindow_completionHandler(&controller.ui().window, None);
}

#[cfg(test)]
mod tests {
    use monirust::monitor::{Hidden, Member, Needs};

    use super::*;

    #[test]
    fn macos_and_its_areas_cannot_be_quit_by_the_owner_of_their_processes() {
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        let mut groups = Vec::new();
        let (sort, filter, hidden) = (Sort::default(), Filter::default(), Hidden::default());
        monitor.visible_groups(sort, &filter, hidden, &mut groups);
        let macos = groups
            .into_iter()
            .find(|&id| monitor.group(id).unwrap().kind() == Kind::System)
            .unwrap();
        let mut areas = Vec::new();
        monitor.visible_children(macos, sort, &filter, hidden, &mut areas);
        assert!(areas.len() > 1);
        for area in areas {
            let Member::Project(id) = area else {
                panic!("a macOS process outside its area: {area:?}");
            };
            let &pid = monitor.project(id).unwrap().members.iter().max().unwrap();
            let uid = monitor.process(pid).unwrap().uid;
            assert!(user_can_quit(&monitor, Row::Process(pid), uid) || pid <= 1);
            assert!(!user_can_quit(&monitor, Row::Project(id), uid));
            assert!(!user_can_quit(&monitor, Row::Group(macos), uid));
        }
    }

    #[test]
    fn nothing_of_a_container_can_be_quit() {
        let mut monitor = Monitor::new();
        monitor.refresh(Needs::NONE);
        // A process and a group of ours with the same numbers can.
        let own = std::process::id() as pid_t;
        let uid = sys::current_uid();
        assert!(user_can_quit(&monitor, Row::Process(own), uid));
        let group = monitor.process(own).unwrap().group;
        for row in [
            Row::Container(own as u64),
            Row::Stack(own as u64),
            Row::Machine(group),
        ] {
            assert_eq!(row.pid(), None);
            assert!(!user_can_quit(&monitor, row, uid), "{row:?}");
        }
    }

    #[test]
    fn quitting_an_app_covers_its_main_process() {
        let identity = |unique_id| Identity {
            unique_id,
            version: 1,
        };
        let app = Target::Group {
            name: "Acme".to_owned(),
            kind: Kind::App,
            members: vec![(42, identity(1)), (43, identity(2))],
            others: 0,
            hidden: 0,
        };
        assert!(app.includes(42, identity(1)));
        // Another process with a pid used before, or another app's.
        assert!(!app.includes(42, identity(9)));
        assert!(!app.includes(44, identity(3)));
        let helper = Target::Process {
            pid: 43,
            identity: identity(2),
            name: "helper".to_owned(),
            held: 0,
        };
        assert!(helper.includes(43, identity(2)));
        assert!(!helper.includes(42, identity(1)));
    }

    #[test]
    fn quitting_a_process_that_holds_others_says_it_goes_alone() {
        let target = |held| Target::Process {
            pid: 42,
            identity: Identity {
                unique_id: 1,
                version: 1,
            },
            name: "tool".to_owned(),
            held,
        };
        let (question, info) = describe(&target(7));
        assert_eq!(question, "Quit “tool” (PID 42)?");
        assert!(info.ends_with("Only this process is quit, not the 7 processes it started."));
        assert!(!describe(&target(0)).1.contains("Only this process"));
    }
}
