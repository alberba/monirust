//! Builds monirust's own window, with its real controller, and checks what
//! joins the history graphs to it: the apps of each sample, the Tab key and
//! the clicks; and the menu bar item, which keeps the app without a window. What the graph does by itself is in `tests/graph.rs`.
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
    "../src/app/menu_bar.rs" menu_bar;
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
use monirust::format::MISSING;
use monirust::texts;
use monirust::views::{GraphKind, VIEWS};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags,
    NSEventTrackingRunLoopMode, NSEventType, NSMenu, NSMenuItem, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSDate, NSDefaultRunLoopMode, NSIndexSet, NSPoint, NSRunLoop, NSString,
};
use rows::Row;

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

/// Lets timers and notifications in for `seconds`, in the run-loop mode of an
/// open menu.
fn wait(seconds: f64) {
    let end = NSDate::dateWithTimeIntervalSinceNow(seconds);
    while end.timeIntervalSinceNow() > 0.0 {
        // SAFETY: reading an AppKit constant.
        let mode = unsafe { NSEventTrackingRunLoopMode };
        NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &end);
    }
}

/// What the rows of the menu of the menu bar item say: name and figure.
fn menu_rows(menu: &NSMenu) -> Vec<(String, String)> {
    let row = |item: Retained<NSMenuItem>| {
        let text = item.attributedTitle()?.string().to_string();
        let (name, figure) = text.split_once('\t')?;
        Some((name.to_owned(), figure.to_owned()))
    };
    menu.itemArray().iter().filter_map(row).collect()
}

/// The place that the user has in the table.
fn place(controller: &Controller) -> (isize, isize, f64) {
    let ui = controller.ui();
    let scrolled = ui.scroll.contentView().bounds().origin.y;
    (
        ui.outline.selectedRow(),
        ui.outline.numberOfRows(),
        scrolled,
    )
}

/// Whether the app would quit with its window closed, as AppKit asks it.
fn quits_with_the_window(controller: &Controller) -> bool {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    // SAFETY: a method of the application's delegate, with its signature.
    unsafe { msg_send![controller, applicationShouldTerminateAfterLastWindowClosed: &*app] }
}

/// The Dock icon, or the app opened again. Returns whether AppKit is left to
/// do what it does by itself.
fn reopen_app(controller: &Controller) -> bool {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    // SAFETY: as above.
    unsafe { msg_send![controller, applicationShouldHandleReopen: &*app, hasVisibleWindows: false] }
}

/// The window closes and comes back while the menu bar item is on. The item
/// has no icon here, and the window is transparent.
fn the_menu_bar_item_keeps_the_app(controller: &Controller) {
    let ui = controller.ui();
    assert!(quits_with_the_window(controller), "off, it quits as ever");
    assert!(reopen_app(controller), "off, AppKit does what it did");

    controller.set_menu_bar(true, false);
    assert!(!quits_with_the_window(controller));
    ui.window.setAlphaValue(0.0);
    ui.window.orderBack(None);
    // SAFETY: the first row is an item of this outline.
    unsafe { ui.outline.expandItem(ui.outline.itemAtRow(0).as_deref()) };
    ui.outline
        .selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(3), false);
    ui.scroll
        .contentView()
        .scrollToPoint(NSPoint::new(0.0, 30.0));
    let before = place(controller);
    assert_eq!((before.0, before.2), (3, 30.0));

    ui.window.performClose(None);
    assert!(controller.is_closed() && !ui.window.isVisible());
    assert!(!reopen_app(controller), "the window is brought back here");
    assert!(!controller.is_closed() && ui.window.isVisible());
    assert_eq!(place(controller), before, "the place in the table");

    // Off with the window closed: the app does not go on unseen.
    ui.window.performClose(None);
    controller.set_menu_bar(false, false);
    assert!(!controller.is_closed() && ui.window.isVisible());
    assert!(quits_with_the_window(controller));

    // A sheet cannot open on a window that is not there.
    controller.set_menu_bar(true, false);
    ui.window.performClose(None);
    assert!(controller.sheet_window().isVisible() && !controller.is_closed());

    // Nor does the window close with one open.
    // SAFETY: `sheet` keeps the window alive, also once closed.
    let sheet = unsafe {
        let sheet = NSWindow::new(controller.mtm());
        sheet.setReleasedWhenClosed(false);
        sheet
    };
    sheet.setAlphaValue(0.0);
    // SAFETY: a method of the window's delegate, with its signature.
    let closes = || -> bool { unsafe { msg_send![controller, windowShouldClose: &*ui.window] } };
    assert!(closes());
    ui.window.beginSheet_completionHandler(&sheet, None);
    assert!(!closes(), "a sheet is open");
    ui.window.endSheet(&sheet);
    sheet.orderOut(None);
}

/// The menu reads only while it is open, and a click on an app shows its row.
fn the_menu_shows_the_apps(controller: &Controller) {
    let menu_bar = controller.menu_bar().unwrap();
    let menu = menu_bar.ivars().menu.clone();
    controller.ui().window.performClose(None);
    // SAFETY: methods of the menu's delegate, with their signature.
    let (open, close): (&dyn Fn(), &dyn Fn()) = unsafe {
        (
            &|| msg_send![&*menu_bar, menuWillOpen: &*menu],
            &|| msg_send![&*menu_bar, menuDidClose: &*menu],
        )
    };
    let unknown = |rows: &[(String, String)]| {
        rows[0].1 == MISSING
            && rows[2..]
                .iter()
                .all(|row| row.0 == MISSING && row.1 == MISSING)
    };
    assert!(!menu_bar.is_open());

    open();
    let rows = menu_rows(&menu);
    let width = menu.size().width;
    assert_eq!(rows.len(), 5, "CPU, memory and three apps");
    assert!(unknown(&rows), "nothing has been measured yet");
    assert!(rows[1].1.ends_with(" GB"), "memory is known at once");
    wait(0.5);
    assert!(unknown(&menu_rows(&menu)), "one reading measures nothing");
    wait(1.2);
    let rows = menu_rows(&menu);
    assert!(rows.iter().all(|row| row.1 != MISSING), "two readings do");
    assert_eq!(menu.size().width, width, "the menu keeps its width");
    close();
    assert!(!menu_bar.is_open(), "a closed menu has no timer");
    wait(1.2);
    assert!(rows == menu_rows(&menu), "a closed menu is read");
    open();
    assert!(
        unknown(&menu_rows(&menu)),
        "old figures are not shown again"
    );
    wait(1.7);
    close();

    // The last app, with a search that leaves it out.
    let ui = controller.ui();
    let items = menu.itemArray();
    let item = items.iter().filter(|item| item.tag() != 0).last().unwrap();
    controller.apply_search("no app has this name");
    assert_eq!(ui.outline.numberOfRows(), 0);
    // SAFETY: an action, which takes its sender.
    let _: () = unsafe { msg_send![&*menu_bar, openApp: &*item] };
    assert!(ui.window.isVisible());
    let selected = outline::selected_row(&ui.outline);
    assert!(selected == Some(Row::Group(item.tag() as u64)));
    ui.window.orderOut(None);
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

    the_menu_bar_item_keeps_the_app(&controller);
    the_menu_shows_the_apps(&controller);
    controller.set_menu_bar(false, false);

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
