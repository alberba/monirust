//! Asking a regular app to quit the way its Quit menu item does.
//!
//! Both the window and the command line use this rule so a polite quit lets
//! an app run its own Quit path (asking to save documents) instead of dying
//! on a raw signal.

use libc::pid_t;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};

use crate::reopen::same_bundle;
use crate::sys::{self, Identity};

fn regular_app(pid: pid_t, identity: Identity) -> Option<Retained<NSRunningApplication>> {
    if sys::identity(pid) != Some(identity) {
        return None;
    }
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
}

/// Whether `pid` is still the process `identity` names and is a regular app.
pub fn is_regular_app(pid: pid_t, identity: Identity) -> bool {
    regular_app(pid, identity).is_some()
}

/// Whether `pid` is the main process of the app in `bundle`, as macOS sees it.
pub fn is_main_process(pid: pid_t, bundle: &str) -> bool {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .is_some_and(|app| is_from(&app, bundle))
}

fn is_from(app: &NSRunningApplication, bundle: &str) -> bool {
    app.bundleURL()
        .and_then(|url| url.path())
        .is_some_and(|path| same_bundle(&path.to_string(), bundle))
}

/// The unique ids of the processes the app in `bundle` is open in.
pub fn open_copies(bundle: &str) -> Vec<u64> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| is_from(app, bundle))
        .filter_map(|app| sys::identity(app.processIdentifier()))
        .map(|identity| identity.unique_id)
        .collect()
}

/// Sends a regular app the same quit request as its Quit menu item, so it
/// can ask to save documents. `false` if the process is not such an app.
pub fn ask_app_to_quit(pid: pid_t, identity: Identity) -> bool {
    regular_app(pid, identity).is_some_and(|app| app.terminate())
}
