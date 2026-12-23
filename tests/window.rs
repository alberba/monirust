//! Builds monirust's own window, with its real controller, and checks what
//! joins the history graphs to it: the apps of each sample, the Tab key and
//! the clicks. What the graph does by itself is in `tests/graph.rs`.
//!
//! AppKit only works on the main thread, which the usual test harness does not
//! give, so this is a plain program. Its window is never seen: it is on screen
//! only for the clicks, transparent and behind the others. It holds the
//! processes of this Mac, so no message here quotes what it says.

macro_rules! modules {
    ($($path:literal $name:ident;)*) => {
        $(#[path = $path]
        #[allow(dead_code, unused_imports)]
        mod $name;)*
    };
}

modules! {
    "../src/app/cells.rs" cells;
    "../src/app/clean_up.rs" clean_up;
    "../src/app/containers.rs" containers;
    "../src/app/controller.rs" controller;
    "../src/app/graph.rs" graph;
    "../src/app/graph_panel.rs" graph_panel;
    "../src/app/ignored.rs" ignored;
    "../src/app/info.rs" info;
    "../src/app/lang.rs" lang;
    "../src/app/menu.rs" menu;
    "../src/app/outline.rs" outline;
    "../src/app/prefs.rs" prefs;
    "../src/app/quit.rs" quit;
    "../src/app/reopen.rs" reopen;
    "../src/app/rows.rs" rows;
    "../src/app/updater.rs" updater;
    "../src/app/web.rs" web;
    "../src/app/whats_new.rs" whats_new;
    "../src/app/window.rs" window;
}

use controller::Controller;
use graph::GraphView;
use monirust::texts;
use monirust::views::{GraphKind, VIEWS};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags,
    NSEventType,
};
use objc2_foundation::{MainThreadMarker, NSDate, NSDefaultRunLoopMode, NSPoint, NSString};

fn graph_of(controller: &Controller, kind: GraphKind) -> Retained<GraphView> {
    let bar = controller.ui().summary.borrow();
    let (_, graph) = bar.graphs.iter().find(|(of, _)| *of == kind).unwrap();
    graph.clone()
}

fn table_has_focus(controller: &Controller) -> bool {
    let ui = controller.ui();
    ui.window
        .firstResponder()
        .is_some_and(|responder| std::ptr::addr_eq(&raw const *responder, &raw const *ui.outline))
}

/// Presses Tab in the table and then in each graph.
fn tab_reaches_the_graphs(controller: &Controller, kinds: &[GraphKind]) {
    let ui = controller.ui();
    ui.window.makeFirstResponder(Some(&ui.outline));
    assert!(table_has_focus(controller));
    for &kind in kinds {
        ui.window.selectNextKeyView(None);
        assert!(graph_of(controller, kind).has_focus(), "Tab to {kind:?}");
    }
    ui.window.makeFirstResponder(Some(&ui.outline));
}

/// Takes a click on `graph` from the queue of the app, as a real one is.
fn click(controller: &Controller, graph: &GraphView, kind: NSEventType, mask: NSEventMask) {
    let ui = controller.ui();
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        graph.convertPoint_toView(NSPoint::new(5.0, 5.0), None),
        NSEventModifierFlags::empty(),
        0.0,
        ui.window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .unwrap();
    app.postEvent_atStart(&event, true);
    // SAFETY: reading a Foundation constant.
    let mode = unsafe { NSDefaultRunLoopMode };
    let event = app
        .nextEventMatchingMask_untilDate_inMode_dequeue(mask, Some(&NSDate::now()), mode, true)
        .expect("the click that was just posted");
    ui.window.sendEvent(&event);
}

fn main() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    let controller = Controller::new(mtm);
    let all = VIEWS.iter().position(|view| view.key == "all").unwrap();
    controller.build_window(all, false);

    // A sample of the timer keeps the apps of the list it has read.
    controller.refresh_from_timer();
    let memory = graph_of(&controller, GraphKind::Memory);
    // SAFETY: the graph answers with a string.
    let value: Option<Retained<AnyObject>> = unsafe { msg_send![&*memory, accessibilityValue] };
    let value = value.unwrap().downcast::<NSString>().unwrap().to_string();
    assert!(
        value.ends_with(texts::POINT_MEMORY.get()),
        "a sample of the visible window has no apps"
    );

    tab_reaches_the_graphs(&controller, &[GraphKind::Cpu, GraphKind::Memory]);

    // Another view brings its own graph.
    let cpu = VIEWS.iter().find(|view| view.key == "cpu").unwrap();
    window::replace_summary(controller.ui(), cpu, mtm);
    tab_reaches_the_graphs(&controller, &[GraphKind::Cpu]);

    // Last, as the click stays the current event of the app. AppKit gives a
    // click only to a window on screen that takes itself for the key one; the
    // app is not made active, and the delegate would start the timer.
    let window = &controller.ui().window;
    window.setDelegate(None);
    window.setAlphaValue(0.0);
    window.orderBack(None);
    window.becomeKeyWindow();
    let graph = graph_of(&controller, GraphKind::Cpu);
    for (kind, mask) in [
        (NSEventType::LeftMouseDown, NSEventMask::LeftMouseDown),
        (NSEventType::RightMouseDown, NSEventMask::RightMouseDown),
    ] {
        click(&controller, &graph, kind, mask);
        assert!(table_has_focus(&controller), "{kind:?} took the focus");
    }
    controller.ui().window.orderOut(None);
    println!("the graphs are joined to the window");
}
