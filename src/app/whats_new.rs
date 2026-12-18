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

/// Shows the running version's notes the first time a new version launches;
/// a first-ever install only records the version.
pub fn show_on_update(controller: &Controller) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(SEEN_KEY);
    let seen = defaults.stringForKey(&key).map(|seen| seen.to_string());
    let current = release_notes::VERSION;
    if seen.as_deref() == Some(current) {
        return;
    }
    let value = NSString::from_str(current);
    // SAFETY: `value` is an NSString, a valid property list object.
    unsafe { defaults.setObject_forKey(Some(&value), &key) };
    if release_notes::should_show_on_launch(seen.as_deref(), current) {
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
