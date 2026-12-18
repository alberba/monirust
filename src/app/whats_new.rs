//! The What's New sheet: the running version's notes, once on the first
//! launch after an update and at any time from Help › What's New.
//!
//! The sheet only presents the notes carried by the app; nothing is fetched
//! from the network and nothing runs while the window is hidden.

use objc2::MainThreadOnly;
use objc2_app_kit::{NSAlert, NSAlertStyle, NSWindow};
use objc2_foundation::{MainThreadMarker, NSString, NSUserDefaults, ns_string};

use monirust::release_notes;

use super::controller::Controller;

/// Defaults key holding the last version that ran.
const SEEN_KEY: &str = "LastSeenVersion";

/// Defaults keys that 0.1.0 left behind: the window frame and the process
/// table's columns and order, saved under their autosave names. A genuine
/// first install has none of them before the window is built.
const PREVIOUS_INSTALL_KEYS: [&str; 3] = [
    "NSWindow Frame MainWindow",
    "NSTableView Columns v3 Processes",
    "NSTableView Supports v2 Processes",
];

/// Whether an older version of monirust ran on this machine, judged by the
/// keys 0.1.0 left in `NSUserDefaults`. Call before building the window,
/// which can write the frame key on a first install too.
pub fn previous_install() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    PREVIOUS_INSTALL_KEYS
        .iter()
        .any(|key| defaults.objectForKey(&NSString::from_str(key)).is_some())
}

/// Shows the running version's notes the first time a new version launches,
/// including an upgrade from a version that stored no last version; a
/// first-ever install only records the version.
pub fn show_on_update(controller: &Controller, previous_install: bool) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(SEEN_KEY);
    let seen = defaults.stringForKey(&key).map(|seen| seen.to_string());
    let current = release_notes::VERSION;
    if release_notes::should_record_seen(seen.as_deref(), current) {
        let value = NSString::from_str(current);
        // SAFETY: `value` is an NSString, a valid property list object.
        unsafe { defaults.setObject_forKey(Some(&value), &key) };
    }
    if release_notes::should_show_on_launch(seen.as_deref(), previous_install, current) {
        present(
            &controller.ui().window,
            controller.mtm(),
            current,
            release_notes::NOTES,
        );
    }
}

/// Shows the running version's notes from Help › What's New.
pub fn show(controller: &Controller) {
    present(
        &controller.ui().window,
        controller.mtm(),
        release_notes::VERSION,
        release_notes::NOTES,
    );
}

/// Presents release notes in a What's New sheet on `window`. Takes any
/// version and its Markdown notes, so the update flow can reuse it.
pub fn present(window: &NSWindow, mtm: MainThreadMarker, version: &str, notes: &str) {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&format!(
        "What's New in monirust {version}"
    )));
    alert.setInformativeText(&NSString::from_str(&release_notes::render(notes)));
    alert.addButtonWithTitle(ns_string!("OK"));
    alert.beginSheetModalForWindow_completionHandler(window, None);
}
