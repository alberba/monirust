//! Update checks and the in-place update flow.
//!
//! Requests run `/usr/bin/curl` through `NSTask` off the main thread, and
//! their completion handlers return to the main queue, so the network work
//! does not block the window. Unpacking uses `/usr/bin/ditto` through `NSTask`
//! for the same reason. The only automatic request is the single check at
//! launch, at most once every 24 hours; nothing is downloaded without a click.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, Message, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSBackingStoreType, NSColor,
    NSControlSize, NSControlStateValue, NSControlStateValueOff, NSControlStateValueOn, NSFont,
    NSFontWeightRegular, NSImage, NSMenuItem, NSModalResponse, NSProgressIndicator,
    NSProgressIndicatorStyle, NSRunningApplication, NSTextField, NSToolbarItem, NSView, NSWindow,
    NSWindowStyleMask, NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSData, NSDictionary, NSError, NSFileHandle, NSJSONReadingOptions,
    NSJSONSerialization, NSNumber, NSOperationQueue, NSPoint, NSRect, NSSize, NSString, NSTask,
    NSURL, NSUserDefaults, ns_string,
};

use monirust::lang::Text;
use monirust::release_notes;
use monirust::texts;
use monirust::update::{self, UpdateInfo};

use super::containers;
use super::controller::Controller;
use super::lang::ns;
use super::reopen;
use super::whats_new;

const AUTO_KEY: &str = "CheckForUpdatesAutomatically";
const LAST_CHECKED_KEY: &str = "UpdateLastChecked";
const MANUAL_COMMAND_HEIGHT: f64 = 58.0;
const ACCESSORY_GAP: f64 = 12.0;
/// Program used for HTTP requests, so the app loads no network stack itself.
const CURL: &str = "/usr/bin/curl";
/// Connection timeout passed to curl, in seconds.
const CURL_CONNECT_TIMEOUT_SECONDS: &str = "20";
/// Total transfer budget, matching the old session's 120 s resource timeout.
const CURL_MAX_TIME_SECONDS: &str = "120";
/// Abort a transfer that stays below this speed for
/// [`CURL_SPEED_TIME_SECONDS`], approximating the old 20 s inactivity timeout.
const CURL_SPEED_LIMIT: &str = "1";
const CURL_SPEED_TIME_SECONDS: &str = "20";

struct ActiveFetch {
    id: u64,
    task: Retained<NSTask>,
    paths: CurlPaths,
}

/// State the controller keeps for the update flow.
pub struct Runtime {
    available: RefCell<Option<UpdateInfo>>,
    check_in_flight: Cell<bool>,
    manual_pending: Cell<bool>,
    job: RefCell<Option<UpdateJob>>,
    next_token: Cell<u64>,
    progress: RefCell<Option<Retained<NSWindow>>>,
    tool_task: RefCell<Option<Retained<NSTask>>>,
    fetch_tasks: RefCell<Vec<ActiveFetch>>,
    next_fetch: Cell<u64>,
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            available: RefCell::new(None),
            check_in_flight: Cell::new(false),
            manual_pending: Cell::new(false),
            job: RefCell::new(None),
            next_token: Cell::new(0),
            progress: RefCell::new(None),
            tool_task: RefCell::new(None),
            fetch_tasks: RefCell::new(Vec::new()),
            next_fetch: Cell::new(0),
        }
    }

    fn next_token(&self) -> u64 {
        let token = self.next_token.get().wrapping_add(1);
        self.next_token.set(token);
        token
    }

    fn next_fetch_id(&self) -> u64 {
        let id = self.next_fetch.get().wrapping_add(1);
        self.next_fetch.set(id);
        id
    }

    /// Stops our own child processes and removes their temp files when the app
    /// quits. Only tasks started by this updater are signalled.
    pub fn shutdown(&self) {
        let active: Vec<ActiveFetch> = self.fetch_tasks.borrow_mut().drain(..).collect();
        for fetch in active {
            if fetch.task.isRunning() {
                fetch.task.terminate();
            }
            fetch.paths.cleanup();
        }
        if let Some(task) = self.tool_task.borrow_mut().take()
            && task.isRunning()
        {
            task.terminate();
        }
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

struct UpdateJob {
    token: u64,
    info: UpdateInfo,
    destination: PathBuf,
    staging: Option<PathBuf>,
    checksum: Option<String>,
}

#[derive(Clone, Copy)]
enum Request {
    Check { manual: bool },
    Checksum { token: u64 },
    Zip { token: u64 },
}

#[derive(Clone, Copy)]
enum Tool {
    Extract,
    Quarantine,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Extract => "ditto",
            Tool::Quarantine => "xattr",
        }
    }
}

#[derive(Debug)]
enum FetchError {
    Network(String),
    Http(isize),
    Invalid(Text),
}

impl FetchError {
    fn message(&self) -> String {
        match self {
            FetchError::Network(message) => texts::request_failed(message),
            FetchError::Http(status) => match *status {
                403 | 429 => texts::request_refused(status),
                404 => texts::NOT_FOUND.to_string(),
                _ => texts::http_status(status),
            },
            FetchError::Invalid(message) => message.to_string(),
        }
    }
}

/// The version to compare with releases. Debug builds can pretend to be an
/// older version so the update notice can be tested against a real release.
pub fn running_version() -> String {
    #[cfg(debug_assertions)]
    if let Some(version) = std::env::var_os("MONIRUST_DEBUG_VERSION") {
        let version = version.to_string_lossy();
        let version = version.trim();
        if !version.is_empty() {
            return version.to_string();
        }
    }
    release_notes::VERSION.to_string()
}

/// Whether the automatic check at launch is enabled.
fn automatic_checks_enabled() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(AUTO_KEY);
    defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
}

/// Checkmark state for texts::CHECK_AUTOMATICALLY.
pub fn automatic_menu_state() -> NSControlStateValue {
    if automatic_checks_enabled() {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    }
}

/// Toggles texts::CHECK_AUTOMATICALLY and remembers the choice.
pub fn toggle_automatic(sender: Option<&AnyObject>) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(AUTO_KEY);
    let enabled = !automatic_checks_enabled();
    defaults.setBool_forKey(enabled, &key);
    if let Some(item) = sender.and_then(|sender| sender.downcast_ref::<NSMenuItem>()) {
        item.setState(if enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }
}

fn last_checked() -> Option<f64> {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(LAST_CHECKED_KEY);
    if defaults.objectForKey(&key).is_none() {
        None
    } else {
        Some(defaults.doubleForKey(&key))
    }
}

fn record_check(now: f64) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(LAST_CHECKED_KEY);
    defaults.setDouble_forKey(now, &key);
}

fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// The single automatic check when the app opens, at most once a day.
pub fn check_at_launch(controller: &Controller) {
    if let Some(bundle) = update::current_replaceable_bundle() {
        update::remove_stale_staging(&bundle);
    }
    let now = now_seconds();
    if !update::should_check_automatically(automatic_checks_enabled(), last_checked(), now) {
        return;
    }
    start_check(controller, false);
}

/// texts::CHECK_FOR_UPDATES: ignores the daily limit and reports failures.
pub fn check_manually(controller: &Controller) {
    start_check(controller, true);
}

fn start_check(controller: &Controller, manual: bool) {
    let runtime = controller.updater();
    if runtime.check_in_flight.get() {
        if manual {
            runtime.manual_pending.set(true);
        }
        return;
    }
    runtime.check_in_flight.set(true);
    if manual {
        runtime.manual_pending.set(false);
    }
    start_get(
        controller,
        &format!(
            "https://api.github.com/repos/{}/releases/latest",
            update::REPO
        ),
        Request::Check { manual },
    );
}

fn finish_check(controller: &Controller, manual: bool, result: Result<Vec<u8>, FetchError>) {
    let runtime = controller.updater();
    let report = manual || runtime.manual_pending.replace(false);
    runtime.check_in_flight.set(false);
    record_check(now_seconds());
    let outcome = result.and_then(|bytes| parse_latest_release(&bytes));
    match outcome {
        Ok(Some(info)) => {
            *runtime.available.borrow_mut() = Some(info.clone());
            show_update_item(controller);
            if debug_auto_update() {
                start_update(controller, &info);
            } else if report {
                present_available(controller, &info);
            }
        }
        Ok(None) => {
            if report {
                present_up_to_date(controller);
            }
        }
        Err(error) => {
            if report {
                present_alert(
                    controller,
                    NSAlertStyle::Warning,
                    texts::CHECK_FAILED.get(),
                    &error.message(),
                );
            }
        }
    }
}

/// Temporary files one curl request writes to before its termination
/// handler reads them.
#[derive(Clone)]
struct CurlPaths {
    body: PathBuf,
    status: PathBuf,
    stderr: PathBuf,
}

impl CurlPaths {
    fn new(id: u64) -> Self {
        let base = format!("monirust-fetch-{}-{id}", std::process::id());
        let dir = std::env::temp_dir();
        Self {
            body: dir.join(format!("{base}.body")),
            status: dir.join(format!("{base}.status")),
            stderr: dir.join(format!("{base}.stderr")),
        }
    }

    #[expect(clippy::disallowed_methods, reason = "ours, in the temporary folder")]
    fn prepare(&self) -> std::io::Result<()> {
        let prepared =
            std::fs::write(&self.status, b"").and_then(|_| std::fs::write(&self.stderr, b""));
        if let Err(error) = prepared {
            self.cleanup();
            return Err(error);
        }
        let _ = std::fs::remove_file(&self.body);
        Ok(())
    }

    #[expect(clippy::disallowed_methods, reason = "ours, in the temporary folder")]
    fn result(&self, status: i32) -> Result<Vec<u8>, FetchError> {
        let status_text = std::fs::read_to_string(&self.status).unwrap_or_default();
        let stderr_text = std::fs::read_to_string(&self.stderr).unwrap_or_default();
        let body = std::fs::read(&self.body).ok();
        interpret_curl(status, &status_text, &stderr_text, body)
    }

    #[expect(clippy::disallowed_methods, reason = "ours, in the temporary folder")]
    fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.status);
        let _ = std::fs::remove_file(&self.stderr);
        let _ = std::fs::remove_file(&self.body);
    }
}

fn curl_arguments(url: &str, body_path: &str) -> Vec<String> {
    vec![
        "-q".to_string(),
        "-fsSL".to_string(),
        "--connect-timeout".to_string(),
        CURL_CONNECT_TIMEOUT_SECONDS.to_string(),
        "--max-time".to_string(),
        CURL_MAX_TIME_SECONDS.to_string(),
        "--speed-limit".to_string(),
        CURL_SPEED_LIMIT.to_string(),
        "--speed-time".to_string(),
        CURL_SPEED_TIME_SECONDS.to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--proto-redir".to_string(),
        "=https".to_string(),
        "-H".to_string(),
        "User-Agent: monirust".to_string(),
        "-H".to_string(),
        "Accept: */*".to_string(),
        "-o".to_string(),
        body_path.to_string(),
        "-w".to_string(),
        "%{http_code}".to_string(),
        "--".to_string(),
        url.to_string(),
    ]
}

fn parse_curl_status(text: &str) -> Option<isize> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn curl_failure_detail(stderr: &str, exit_status: i32) -> String {
    let detail = stderr.trim();
    if detail.is_empty() {
        texts::tool_exited("curl", exit_status)
    } else {
        detail.to_string()
    }
}

fn interpret_curl(
    exit_status: i32,
    status_text: &str,
    stderr: &str,
    body: Option<Vec<u8>>,
) -> Result<Vec<u8>, FetchError> {
    let Some(status) = parse_curl_status(status_text) else {
        if exit_status != 0 {
            return Err(FetchError::Network(curl_failure_detail(
                stderr,
                exit_status,
            )));
        }
        return Err(FetchError::Invalid(texts::UNEXPECTED_RESPONSE));
    };
    if status == 0 {
        if exit_status != 0 {
            return Err(FetchError::Network(curl_failure_detail(
                stderr,
                exit_status,
            )));
        }
        return Err(FetchError::Invalid(texts::NO_ANSWER));
    }
    if status != 200 {
        return Err(FetchError::Http(status));
    }
    if exit_status != 0 {
        return Err(FetchError::Network(curl_failure_detail(
            stderr,
            exit_status,
        )));
    }
    body.ok_or(FetchError::Invalid(texts::NO_DATA))
}

fn as_any<T>(value: &T) -> &AnyObject {
    // SAFETY: Objective-C objects share the same root layout.
    unsafe { &*(value as *const T).cast::<AnyObject>() }
}

fn start_get(controller: &Controller, url: &str, request: Request) {
    if NSURL::URLWithString(&NSString::from_str(url)).is_none() {
        finish_request(
            controller,
            request,
            Err(FetchError::Invalid(texts::INVALID_ADDRESS)),
        );
        return;
    }
    let fetch_id = controller.updater().next_fetch_id();
    let paths = CurlPaths::new(fetch_id);
    if let Err(error) = paths.prepare() {
        paths.cleanup();
        finish_request(
            controller,
            request,
            Err(FetchError::Network(texts::request_unprepared(error))),
        );
        return;
    }
    let task = NSTask::new();
    task.setExecutableURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(CURL))));
    let arguments = curl_arguments(url, &path_argument(&paths.body));
    let args: Vec<Retained<NSString>> = arguments
        .iter()
        .map(|argument| NSString::from_str(argument))
        .collect();
    task.setArguments(Some(&NSArray::from_retained_slice(&args)));
    let stdout = NSFileHandle::fileHandleForWritingAtPath(&NSString::from_str(&path_argument(
        &paths.status,
    )));
    let stderr = NSFileHandle::fileHandleForWritingAtPath(&NSString::from_str(&path_argument(
        &paths.stderr,
    )));
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        paths.cleanup();
        finish_request(
            controller,
            request,
            Err(FetchError::Network(texts::CURL_OUTPUT.to_string())),
        );
        return;
    };
    // SAFETY: NSFileHandle is the object NSTask expects for stdout/stderr.
    unsafe {
        task.setStandardOutput(Some(as_any(&*stdout)));
        task.setStandardError(Some(as_any(&*stderr)));
    }
    let this = controller.retain();
    let handler_paths = paths.clone();
    let handler = RcBlock::new(move |finished: NonNull<NSTask>| {
        // SAFETY: NSTask passes its live task to the termination handler.
        let status = unsafe { finished.as_ref().terminationStatus() };
        let result = handler_paths.result(status);
        handler_paths.cleanup();
        let result = RefCell::new(Some(result));
        let this = this.clone();
        let on_main = RcBlock::new(move || {
            this.updater()
                .fetch_tasks
                .borrow_mut()
                .retain(|fetch| fetch.id != fetch_id);
            if let Some(result) = result.borrow_mut().take() {
                finish_request(&this, request, result);
            }
        });
        // SAFETY: the block is copied by the queue and runs on the main queue.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
    });
    // SAFETY: the handler is copied by the task and called when it exits.
    unsafe { task.setTerminationHandler(Some(&handler)) };
    match task.launchAndReturnError() {
        Ok(()) => controller
            .updater()
            .fetch_tasks
            .borrow_mut()
            .push(ActiveFetch {
                id: fetch_id,
                task,
                paths,
            }),
        Err(error) => {
            paths.cleanup();
            let detail = texts::tool_not_started("curl", error.localizedDescription());
            finish_request(controller, request, Err(FetchError::Network(detail)));
        }
    }
}

fn finish_request(controller: &Controller, request: Request, result: Result<Vec<u8>, FetchError>) {
    match request {
        Request::Check { manual } => finish_check(controller, manual, result),
        Request::Checksum { token } => on_checksum(controller, token, result),
        Request::Zip { token } => on_zip(controller, token, result),
    }
}

fn parse_latest_release(bytes: &[u8]) -> Result<Option<UpdateInfo>, FetchError> {
    // SAFETY: `bytes` is valid for its length.
    let data = unsafe { NSData::dataWithBytes_length(bytes.as_ptr().cast(), bytes.len()) };
    let object = NSJSONSerialization::JSONObjectWithData_options_error(
        &data,
        NSJSONReadingOptions::FragmentsAllowed,
    )
    .map_err(|_| FetchError::Invalid(texts::UNREADABLE_RESPONSE))?;
    let Some(dict) = object.downcast_ref::<NSDictionary>() else {
        return Err(FetchError::Invalid(texts::UNEXPECTED_RESPONSE));
    };
    let field = |key: &str| -> Option<Retained<AnyObject>> {
        let key = NSString::from_str(key);
        // SAFETY: NSString is an NSObject key, and the dictionary holds objects.
        let key: &AnyObject = unsafe { &*(&*key as *const NSString).cast::<AnyObject>() };
        dict.objectForKey(key)
    };
    let string = |key: &str| -> Option<String> {
        field(key).and_then(|value| value.downcast_ref::<NSString>().map(ToString::to_string))
    };
    let flag = |key: &str| -> bool {
        field(key)
            .and_then(|value| {
                value
                    .downcast_ref::<NSNumber>()
                    .map(|number| number.boolValue())
            })
            .unwrap_or(false)
    };
    let Some(tag) = string("tag_name") else {
        return Err(FetchError::Invalid(texts::NO_VERSION));
    };
    let notes = string("body").unwrap_or_default();
    Ok(update::select_update(
        &running_version(),
        &tag,
        &notes,
        flag("draft"),
        flag("prerelease"),
    ))
}

/// Adds the texts::UPDATE_AVAILABLE item to the toolbar, left of the search field.
fn show_update_item(controller: &Controller) {
    let Some(toolbar) = controller.ui().window.toolbar() else {
        return;
    };
    let items = toolbar.items();
    let count = items.count();
    let search = NSString::from_str("search");
    let update = NSString::from_str("update");
    let mut insert_at = count;
    for index in 0..count {
        let identifier = items.objectAtIndex(index).itemIdentifier();
        if identifier.isEqualToString(&update) {
            return;
        }
        if identifier.isEqualToString(&search) && insert_at == count {
            insert_at = index;
        }
    }
    toolbar.insertItemWithItemIdentifier_atIndex(&update, insert_at as isize);
}

/// Toolbar delegate factory for the texts::UPDATE_AVAILABLE item.
pub fn toolbar_item(controller: &Controller, mtm: MainThreadMarker) -> Retained<NSToolbarItem> {
    let item =
        NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), ns_string!("update"));
    item.setLabel(&ns(texts::UPDATE_AVAILABLE));
    item.setPaletteLabel(&ns(texts::UPDATE_AVAILABLE));
    let tooltip = match controller.updater().available.borrow().as_ref() {
        Some(info) => texts::update_available(&info.version),
        None => texts::UPDATE_AVAILABLE.to_string(),
    };
    item.setToolTip(Some(&NSString::from_str(&tooltip)));
    item.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("arrow.down.circle"),
            Some(&ns(texts::UPDATE_AVAILABLE)),
        )
        .as_deref(),
    );
    item.setBordered(true);
    // SAFETY: `showUpdate:` takes a sender, as actions do.
    unsafe {
        item.setTarget(Some(controller));
        item.setAction(Some(sel!(showUpdate:)));
    }
    item
}

/// Opens the update sheet for the known newer release.
pub fn show_available(controller: &Controller) {
    let info = controller.updater().available.borrow().clone();
    if let Some(info) = info {
        present_available(controller, &info);
    }
}

fn present_available(controller: &Controller, info: &UpdateInfo) {
    let mtm = controller.mtm();
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&texts::version_available(
        &info.version,
    )));
    alert.setInformativeText(ns_string!(""));
    let notes = if release_notes::blocks(&info.notes).is_empty() {
        texts::NO_NOTES.get()
    } else {
        info.notes.trim()
    };
    let window_height = controller.ui().window.frame().size.height;

    if update::current_replaceable_bundle().is_some() {
        let view = whats_new::notes_view(mtm, notes, (window_height * 0.6).max(120.0));
        alert.setAccessoryView(Some(&view));
        alert.addButtonWithTitle(&ns(texts::UPDATE));
        // NSAlert maps Escape only to buttons titled Cancel or Don't Save.
        alert
            .addButtonWithTitle(&ns(texts::NOT_NOW))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        let this = controller.retain();
        let info = info.clone();
        let handler = RcBlock::new(move |response: NSModalResponse| {
            if response == NSAlertFirstButtonReturn {
                let this = this.clone();
                let info = info.clone();
                let start = RcBlock::new(move || start_update(&this, &info));
                // SAFETY: run on the main queue once this alert has dismissed.
                unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&start) };
            }
        });
        alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), Some(&handler));
        whats_new::scroll_to_top(&view);
    } else {
        let manual = manual_command_view(mtm);
        let notes_max = (window_height * 0.6 - MANUAL_COMMAND_HEIGHT - ACCESSORY_GAP).max(120.0);
        let notes_view = whats_new::notes_view(mtm, notes, notes_max);
        let width = whats_new::NOTES_WIDTH;
        let total_height = notes_view.frame().size.height + ACCESSORY_GAP + MANUAL_COMMAND_HEIGHT;
        let container = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, total_height)),
        );
        notes_view.setFrameOrigin(NSPoint::new(0.0, MANUAL_COMMAND_HEIGHT + ACCESSORY_GAP));
        container.addSubview(&notes_view);
        container.addSubview(&manual);
        alert.setAccessoryView(Some(&container));
        alert.addButtonWithTitle(&ns(texts::OK));
        alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), None);
        whats_new::scroll_to_top(&notes_view);
    }
}

fn manual_command_view(mtm: MainThreadMarker) -> Retained<NSView> {
    let width = whats_new::NOTES_WIDTH;
    let height = MANUAL_COMMAND_HEIGHT;
    let view = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
    );
    let hint = NSTextField::labelWithString(&ns(texts::UPDATE_BY_HAND), mtm);
    hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
    hint.setFrame(NSRect::new(
        NSPoint::new(0.0, 36.0),
        NSSize::new(width, 18.0),
    ));
    let command =
        NSTextField::wrappingLabelWithString(&NSString::from_str(update::MANUAL_COMMAND), mtm);
    // SAFETY: reading an AppKit constant.
    let weight = unsafe { NSFontWeightRegular };
    command.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
        11.0, weight,
    )));
    command.setSelectable(true);
    command.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(width, 32.0),
    ));
    view.addSubview(&hint);
    view.addSubview(&command);
    view
}

fn present_up_to_date(controller: &Controller) {
    let version = running_version();
    present_alert(
        controller,
        NSAlertStyle::Informational,
        texts::UP_TO_DATE.get(),
        &texts::latest_version(version),
    );
}

pub fn present_alert(controller: &Controller, style: NSAlertStyle, title: &str, info: &str) {
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(style);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(info));
    alert.addButtonWithTitle(&ns(texts::OK));
    alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), None);
}

/// What an update has to wait for, if anything.
fn why_wait(reopening: bool, stopping: bool) -> Option<Text> {
    if reopening {
        Some(texts::UPDATE_AFTER_REOPEN)
    } else {
        stopping.then_some(texts::UPDATE_AFTER_STOP)
    }
}

fn start_update(controller: &Controller, info: &UpdateInfo) {
    // Updating ends by quitting this copy, and with it the reopening or what
    // is being stopped. None can start later: the update's own sheet stays
    // open to the end.
    if let Some(why) = why_wait(
        reopen::is_pending(controller),
        containers::is_stopping(controller),
    ) {
        present_alert(
            controller,
            NSAlertStyle::Informational,
            texts::NOT_UPDATED_YET.get(),
            why.get(),
        );
        return;
    }
    let Some(destination) = update::current_replaceable_bundle() else {
        present_available(controller, info);
        return;
    };
    let runtime = controller.updater();
    if runtime.job.borrow().is_some() {
        return;
    }
    let token = runtime.next_token();
    *runtime.job.borrow_mut() = Some(UpdateJob {
        token,
        info: info.clone(),
        destination,
        staging: None,
        checksum: None,
    });
    present_progress(controller, &info.version);
    let checksum_url = info.checksum_url.clone();
    start_get(controller, &checksum_url, Request::Checksum { token });
}

fn present_progress(controller: &Controller, version: &str) {
    let mtm = controller.mtm();
    let width = 360.0;
    let height = 112.0;
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
    // SAFETY: released-when-closed is turned off below.
    let sheet = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `Runtime` keeps the sheet alive until it ends.
    unsafe { sheet.setReleasedWhenClosed(false) };
    sheet.setTitle(ns_string!(""));
    sheet.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let title =
        NSTextField::labelWithString(&NSString::from_str(&texts::updating_to(version)), mtm);
    title.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    title.setFrame(NSRect::new(
        NSPoint::new(20.0, 72.0),
        NSSize::new(width - 40.0, 18.0),
    ));
    let spinner = NSProgressIndicator::initWithFrame(
        NSProgressIndicator::alloc(mtm),
        NSRect::new(NSPoint::new(20.0, 28.0), NSSize::new(16.0, 16.0)),
    );
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(NSControlSize::Small);
    // SAFETY: `spinner` is retained by the sheet's content view.
    unsafe { spinner.startAnimation(None) };
    let body = NSTextField::labelWithString(&ns(texts::DOWNLOADING), mtm);
    body.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    body.setTextColor(Some(&NSColor::secondaryLabelColor()));
    body.setFrame(NSRect::new(
        NSPoint::new(44.0, 27.0),
        NSSize::new(width - 64.0, 17.0),
    ));
    content.addSubview(&title);
    content.addSubview(&spinner);
    content.addSubview(&body);
    sheet.setContentView(Some(&content));
    controller
        .sheet_window()
        .beginSheet_completionHandler(&sheet, None);
    *controller.updater().progress.borrow_mut() = Some(sheet);
}

fn dismiss_progress(controller: &Controller) {
    let sheet = controller.updater().progress.borrow_mut().take();
    if let Some(sheet) = sheet {
        if let Some(parent) = sheet.sheetParent() {
            parent.endSheet(&sheet);
        }
        sheet.orderOut(None);
    }
}

fn on_checksum(controller: &Controller, token: u64, result: Result<Vec<u8>, FetchError>) {
    if !is_current_job(controller, token) {
        return;
    }
    match result {
        Ok(bytes) => {
            let checksum = match String::from_utf8(bytes) {
                Ok(text) if update::parse_checksum(&text).is_some() => text,
                _ => {
                    fail_update(
                        controller,
                        token,
                        texts::untouched(texts::NO_CHECKSUM.to_string()),
                    );
                    return;
                }
            };
            let zip_url = {
                let mut job = controller.updater().job.borrow_mut();
                let Some(job) = job.as_mut() else { return };
                job.checksum = Some(checksum);
                job.info.zip_url.clone()
            };
            start_get(controller, &zip_url, Request::Zip { token });
        }
        Err(error) => fail_update(
            controller,
            token,
            texts::untouched(texts::checksum_not_downloaded(error.message())),
        ),
    }
}

fn on_zip(controller: &Controller, token: u64, result: Result<Vec<u8>, FetchError>) {
    if !is_current_job(controller, token) {
        return;
    }
    let bytes = match result {
        Ok(bytes) => apply_debug_overrides(bytes),
        Err(error) => {
            fail_update(
                controller,
                token,
                texts::untouched(texts::not_downloaded(error.message())),
            );
            return;
        }
    };
    let (checksum, destination) = {
        let job = controller.updater().job.borrow();
        let Some(job) = job.as_ref() else { return };
        (
            job.checksum.clone().unwrap_or_default(),
            job.destination.clone(),
        )
    };
    if let Err(message) = update::verify_checksum(&bytes, &checksum) {
        fail_update(controller, token, texts::untouched(message));
        return;
    }
    let staging = match create_staging(&destination, token) {
        Ok(staging) => staging,
        Err(message) => {
            fail_update(controller, token, texts::untouched(message));
            return;
        }
    };
    {
        let mut job = controller.updater().job.borrow_mut();
        if let Some(job) = job.as_mut() {
            job.staging = Some(staging.clone());
        }
    }
    let zip_path = staging.join("monirust.zip");
    #[expect(
        clippy::disallowed_methods,
        reason = "in our staging folder, beside the bundle that was cleared"
    )]
    let saved = std::fs::write(&zip_path, &bytes);
    if let Err(error) = saved {
        fail_update(controller, token, texts::untouched(texts::not_saved(error)));
        return;
    }
    let extract_dir = staging.join("extract");
    let arguments = vec![
        "-x".to_string(),
        "-k".to_string(),
        path_argument(&zip_path),
        path_argument(&extract_dir),
    ];
    run_tool(
        controller,
        "/usr/bin/ditto",
        &arguments,
        token,
        Tool::Extract,
    );
}

#[cfg_attr(
    debug_assertions,
    expect(
        clippy::disallowed_methods,
        reason = "only in a debug build, a file its developer names"
    )
)]
fn apply_debug_overrides(bytes: Vec<u8>) -> Vec<u8> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("MONIRUST_DEBUG_TAMPERED_ZIP")
        && let Ok(tampered) = std::fs::read(path)
    {
        return tampered;
    }
    bytes
}

/// Debug-only: starts the update without a click so the flow can be tested
/// on a locked or headless screen.
fn debug_auto_update() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var_os("MONIRUST_DEBUG_AUTO_UPDATE").is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

fn create_staging(destination: &Path, token: u64) -> Result<PathBuf, String> {
    let parent = destination
        .parent()
        .ok_or_else(|| texts::NO_PARENT_FOLDER.to_string())?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("monirust.app");
    let staging = parent.join(format!(".{name}.update-{}-{token}", std::process::id()));
    update::remove_staging(&staging);
    #[expect(
        clippy::disallowed_methods,
        reason = "in our staging folder, beside the bundle that was cleared"
    )]
    let made = std::fs::create_dir_all(staging.join("extract"));
    made.map_err(texts::no_staging)?;
    Ok(staging)
}

fn path_argument(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn run_tool(controller: &Controller, program: &str, arguments: &[String], token: u64, tool: Tool) {
    let task = NSTask::new();
    task.setExecutableURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(program))));
    let args: Vec<Retained<NSString>> = arguments
        .iter()
        .map(|argument| NSString::from_str(argument))
        .collect();
    task.setArguments(Some(&NSArray::from_retained_slice(&args)));
    let this = controller.retain();
    let handler = RcBlock::new(move |finished: NonNull<NSTask>| {
        // SAFETY: NSTask passes its live task to the termination handler.
        let status = unsafe { finished.as_ref().terminationStatus() };
        let this = this.clone();
        let on_main = RcBlock::new(move || finish_tool(&this, token, tool, status));
        // SAFETY: the block is copied by the queue and runs on the main queue.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
    });
    // SAFETY: the handler is copied by the task and called when it exits.
    unsafe { task.setTerminationHandler(Some(&handler)) };
    match task.launchAndReturnError() {
        Ok(()) => *controller.updater().tool_task.borrow_mut() = Some(task),
        Err(error) => {
            let detail = texts::tool_not_started(tool.name(), error.localizedDescription());
            fail_update(
                controller,
                token,
                texts::untouched(tool_error(tool, &detail)),
            );
        }
    }
}

fn tool_error(tool: Tool, detail: &str) -> String {
    match tool {
        Tool::Extract => texts::not_unpacked(detail),
        Tool::Quarantine => texts::not_prepared(detail),
    }
}

fn finish_tool(controller: &Controller, token: u64, tool: Tool, status: i32) {
    controller.updater().tool_task.borrow_mut().take();
    if !is_current_job(controller, token) {
        return;
    }
    if status != 0 {
        let detail = texts::tool_exited(tool.name(), status);
        fail_update(
            controller,
            token,
            texts::untouched(tool_error(tool, &detail)),
        );
        return;
    }
    match tool {
        Tool::Extract => {
            let new_app = match current_new_app(controller, token) {
                Some(path) => path,
                None => return,
            };
            if !update::is_app_bundle(&new_app) {
                fail_update(
                    controller,
                    token,
                    texts::untouched(texts::NO_BUNDLE_IN_ARCHIVE.to_string()),
                );
                return;
            }
            let arguments = vec![
                "-dr".to_string(),
                "com.apple.quarantine".to_string(),
                path_argument(&new_app),
            ];
            run_tool(
                controller,
                "/usr/bin/xattr",
                &arguments,
                token,
                Tool::Quarantine,
            );
        }
        Tool::Quarantine => finish_install(controller, token),
    }
}

fn current_new_app(controller: &Controller, token: u64) -> Option<PathBuf> {
    let job = controller.updater().job.borrow();
    let job = job.as_ref()?;
    if job.token != token {
        return None;
    }
    let staging = job.staging.as_ref()?;
    Some(staging.join("extract").join("monirust.app"))
}

fn finish_install(controller: &Controller, token: u64) {
    let (new_app, destination) = {
        let job = controller.updater().job.borrow();
        let Some(job) = job.as_ref() else { return };
        let Some(staging) = job.staging.as_ref() else {
            return;
        };
        (
            staging.join("extract").join("monirust.app"),
            job.destination.clone(),
        )
    };
    if let Err(message) = update::swap_bundle(&new_app, &destination) {
        fail_update(controller, token, texts::untouched(message));
        return;
    }
    open_new_copy(controller, &destination, move |controller, error| {
        finish_relaunch(controller, token, error);
    });
}

/// Opens another copy of the app at `bundle` and then calls `done`, on the
/// main thread, with the reason if macOS could not.
pub fn open_new_copy(
    controller: &Controller,
    bundle: &Path,
    done: impl Fn(&Controller, Option<String>) + 'static,
) {
    let configuration = NSWorkspaceOpenConfiguration::new();
    configuration.setCreatesNewApplicationInstance(true);
    open_with(controller, bundle, &configuration, done);
}

/// Opens the app at `bundle`, that one and no other with its identifier, or
/// brings it to the front if it is open. Calls `done` as [`open_new_copy`].
pub fn open_app(
    controller: &Controller,
    bundle: &Path,
    done: impl Fn(&Controller, Option<String>) + 'static,
) {
    let configuration = NSWorkspaceOpenConfiguration::new();
    configuration.setAllowsRunningApplicationSubstitution(false);
    open_with(controller, bundle, &configuration, done);
}

fn open_with(
    controller: &Controller,
    bundle: &Path,
    configuration: &NSWorkspaceOpenConfiguration,
    done: impl Fn(&Controller, Option<String>) + 'static,
) {
    // Saying that it is a folder saves looking at the disk, which can wait.
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path_argument(bundle)), true);
    let this = controller.retain();
    let done = Rc::new(done);
    let handler = RcBlock::new(
        move |_app: *mut NSRunningApplication, error: *mut NSError| {
            let error =
                unsafe { error.as_ref() }.map(|error| error.localizedDescription().to_string());
            let this = this.clone();
            let done = done.clone();
            let on_main = RcBlock::new(move || done(&this, error.clone()));
            // SAFETY: the block is copied by the queue and runs on the main queue.
            unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&on_main) };
        },
    );
    // SAFETY: the completion handler runs after Launch Services handles the request.
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
        &url,
        configuration,
        Some(&handler),
    );
}

fn finish_relaunch(controller: &Controller, token: u64, error: Option<String>) {
    if !is_current_job(controller, token) {
        return;
    }
    let staging = {
        let job = controller.updater().job.borrow();
        let Some(staging) = job.as_ref().and_then(|job| job.staging.clone()) else {
            return;
        };
        staging
    };
    if let Some(error) = error {
        let new_app = staging.join("extract").join("monirust.app");
        let destination = {
            let job = controller.updater().job.borrow();
            match job.as_ref() {
                Some(job) => job.destination.clone(),
                None => return,
            }
        };
        let restored = update::swap_bundle(&new_app, &destination).is_ok();
        let message = if restored {
            texts::reopen_restored(error)
        } else {
            texts::reopen_installed(error)
        };
        fail_update(controller, token, message);
        return;
    }
    controller.updater().job.borrow_mut().take();
    update::remove_staging(&staging);
    dismiss_progress(controller);
    NSApplication::sharedApplication(controller.mtm()).terminate(None);
}

fn is_current_job(controller: &Controller, token: u64) -> bool {
    controller
        .updater()
        .job
        .borrow()
        .as_ref()
        .is_some_and(|job| job.token == token)
}

fn fail_update(controller: &Controller, token: u64, message: String) {
    if !is_current_job(controller, token) {
        return;
    }
    let runtime = controller.updater();
    if let Some(job) = runtime.job.borrow_mut().take()
        && let Some(staging) = job.staging
    {
        update::remove_staging(&staging);
    }
    runtime.tool_task.borrow_mut().take();
    dismiss_progress(controller);
    let this = controller.retain();
    let present = RcBlock::new(move || present_update_failure(&this, &message));
    // SAFETY: run on the main queue after the progress sheet is dismissed.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&present) };
}

fn present_update_failure(controller: &Controller, message: &str) {
    present_alert(
        controller,
        NSAlertStyle::Warning,
        texts::UPDATE_FAILED.get(),
        message,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder::TestFolder;

    #[test]
    fn an_update_waits_for_a_reopening_and_for_a_stop() {
        let why = |reopening, stopping| why_wait(reopening, stopping).map(|text| text.en);
        assert_eq!(why(false, false), None);
        assert_eq!(why(true, false), Some(texts::UPDATE_AFTER_REOPEN.en));
        assert_eq!(why(false, true), Some(texts::UPDATE_AFTER_STOP.en));
    }

    #[test]
    fn curl_arguments_use_safe_arguments_and_keep_headers() {
        let args = curl_arguments(
            "https://api.github.com/repos/alberba/monirust/releases/latest",
            "/tmp/body",
        );
        assert_eq!(
            args,
            [
                "-q",
                "-fsSL",
                "--connect-timeout",
                "20",
                "--max-time",
                "120",
                "--speed-limit",
                "1",
                "--speed-time",
                "20",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "-H",
                "User-Agent: monirust",
                "-H",
                "Accept: */*",
                "-o",
                "/tmp/body",
                "-w",
                "%{http_code}",
                "--",
                "https://api.github.com/repos/alberba/monirust/releases/latest",
            ]
        );
    }

    #[test]
    fn curl_paths_prepare_and_cleanup_remove_temp_files() {
        let dir = TestFolder::new();
        let paths = CurlPaths {
            body: dir.join("request.body"),
            status: dir.join("request.status"),
            stderr: dir.join("request.stderr"),
        };
        paths.prepare().expect("prepare temp files");
        std::fs::write(&paths.body, b"body").expect("write body");
        assert!(paths.status.exists());
        assert!(paths.stderr.exists());
        assert!(paths.body.exists());
        paths.cleanup();
        assert!(!paths.status.exists());
        assert!(!paths.stderr.exists());
        assert!(!paths.body.exists());
    }

    #[test]
    fn curl_paths_prepare_failure_cleans_up_partial_files() {
        let dir = TestFolder::new();
        let paths = CurlPaths {
            body: dir.join("request.body"),
            status: dir.join("request.status"),
            stderr: dir.join("request.stderr"),
        };
        std::fs::write(&paths.body, b"stale body").expect("write stale body");
        // `status` is written first, then writing `stderr` fails because it is
        // a directory: preparation must remove the already-created status file
        // and the stale body.
        std::fs::create_dir_all(&paths.stderr).expect("make stderr a directory");
        let error = paths.prepare().expect_err("stderr path is a directory");
        assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(!paths.status.exists());
        assert!(!paths.body.exists());
        assert!(paths.stderr.is_dir());
    }

    #[test]
    fn shutdown_clears_active_fetches_and_removes_their_temp_files() {
        let dir = TestFolder::new();
        let paths = CurlPaths {
            body: dir.join("request.body"),
            status: dir.join("request.status"),
            stderr: dir.join("request.stderr"),
        };
        paths.prepare().expect("prepare temp files");
        std::fs::write(&paths.body, b"body").expect("write body");
        let check = paths.clone();
        let runtime = Runtime::new();
        runtime.fetch_tasks.borrow_mut().push(ActiveFetch {
            id: 1,
            // Not launched: shutdown still drops and cleans the stored fetch
            // without signalling anything.
            task: NSTask::new(),
            paths,
        });
        *runtime.tool_task.borrow_mut() = Some(NSTask::new());
        runtime.shutdown();
        assert!(!check.status.exists());
        assert!(!check.stderr.exists());
        assert!(!check.body.exists());
        assert!(runtime.fetch_tasks.borrow().is_empty());
        assert!(runtime.tool_task.borrow().is_none());
    }

    #[test]
    fn curl_http_failures_keep_their_messages() {
        let refused = FetchError::Http(403).message();
        assert_eq!(
            refused,
            "GitHub refused the request (HTTP 403), most likely because its limit on requests \
             without an account was reached. Try again later."
        );
        assert_eq!(
            interpret_curl(
                22,
                "403",
                "curl: (22) The requested URL returned error: 403",
                None
            )
            .unwrap_err()
            .message(),
            refused
        );
        assert_eq!(
            interpret_curl(
                22,
                "429",
                "curl: (22) The requested URL returned error: 429",
                None
            )
            .unwrap_err()
            .message(),
            "GitHub refused the request (HTTP 429), most likely because its limit on requests \
             without an account was reached. Try again later."
        );
        assert_eq!(
            interpret_curl(
                22,
                "404",
                "curl: (22) The requested URL returned error: 404",
                None
            )
            .unwrap_err()
            .message(),
            "GitHub has no published release at that address (HTTP 404)."
        );
        assert_eq!(
            interpret_curl(
                22,
                "500",
                "curl: (22) The requested URL returned error: 500",
                None
            )
            .unwrap_err()
            .message(),
            "GitHub answered with HTTP 500."
        );
    }

    #[test]
    fn curl_network_failures_stay_network_errors() {
        let error = interpret_curl(
            6,
            "000",
            "curl: (6) Could not resolve host: api.github.com\n",
            None,
        )
        .unwrap_err();
        assert_eq!(
            error.message(),
            "The request to GitHub failed: curl: (6) Could not resolve host: api.github.com"
        );
        let empty = interpret_curl(28, "", "", None).unwrap_err();
        assert_eq!(
            empty.message(),
            "The request to GitHub failed: curl exited with status 28"
        );
    }

    #[test]
    fn curl_success_returns_the_body_and_checks_the_status() {
        let body = b"{\"tag_name\":\"v0.2.0\"}".to_vec();
        assert_eq!(
            interpret_curl(0, "200\n", "", Some(body.clone())).unwrap(),
            body
        );
        assert_eq!(
            interpret_curl(0, "200", "", None).unwrap_err().message(),
            "GitHub sent no data."
        );
        assert_eq!(
            interpret_curl(0, "000", "", None).unwrap_err().message(),
            "GitHub did not answer."
        );
        assert_eq!(
            interpret_curl(0, "not-a-code", "", None)
                .unwrap_err()
                .message(),
            "GitHub sent an unexpected response."
        );
        assert_eq!(
            interpret_curl(18, "200", "curl: (18) transfer closed", Some(vec![1]))
                .unwrap_err()
                .message(),
            "The request to GitHub failed: curl: (18) transfer closed"
        );
        assert_eq!(parse_curl_status(" 204 "), Some(204));
        assert_eq!(parse_curl_status(""), None);
        assert_eq!(parse_curl_status("200\n"), Some(200));
    }
}
