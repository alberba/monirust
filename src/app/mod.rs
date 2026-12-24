//! The native window, built on AppKit.

mod cells;
mod clean_up;
mod containers;
mod controller;
mod graph;
mod graph_panel;
mod ignored;
mod info;
mod lang;
mod menu;
mod menu_bar;
mod outline;
mod prefs;
mod quit;
mod reopen;
mod rows;
mod updater;
mod web;
mod whats_new;
mod window;

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::MainThreadMarker;

use controller::Controller;

pub fn run() {
    let mtm = MainThreadMarker::new().expect("AppKit must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Gives a Dock icon and menu bar even when started outside a bundle.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    lang::set_at_launch();
    monirust::app_names::use_finder_names();
    let controller = Controller::new(mtm);
    menu::install(&app, mtm, &controller);
    app.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    app.run();
}
