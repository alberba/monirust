//! Builds monirust's own window, with its real controller, and checks what
//! joins the history graphs to it: the apps of each sample, the Tab key and
//! the clicks; the menu bar item, which keeps the app without a window; and how
//! the table cuts long names. What the graph does by itself is in
//! `tests/graph.rs`.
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

use std::ffi::CString;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use cells::Col;
use controller::Controller;
use graph::GraphView;
use menu_bar::MenuBar;
use monirust::busiest::Usage;
use monirust::format::MISSING;
use monirust::lang::{Lang, Text, with};
use monirust::texts;
use monirust::views::{GraphKind, VIEWS};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationTerminateReply, NSEvent,
    NSEventMask, NSEventModifierFlags, NSEventTrackingRunLoopMode, NSEventType, NSLineBreakMode,
    NSMenu, NSMenuItem, NSSegmentSwitchTracking, NSSegmentedControl, NSTableCellView, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDate, NSDefaultRunLoopMode, NSIndexSet, NSPoint, NSRunLoop,
    NSString,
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

/// Tells the menu's delegate that it opens, as AppKit does.
fn open_menu(menu_bar: &MenuBar) {
    // SAFETY: a method of the menu's delegate, with its signature.
    unsafe { msg_send![menu_bar, menuWillOpen: &*menu_bar.ivars().menu] }
}

fn close_menu(menu_bar: &MenuBar) {
    // SAFETY: as above.
    unsafe { msg_send![menu_bar, menuDidClose: &*menu_bar.ivars().menu] }
}

/// Lets timers in until `done`. A busy Mac can take long; only a fault takes
/// ten seconds.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        wait(0.02);
    }
}

/// A process of the test's own, which ends with it.
struct Throwaway(Child);

impl Drop for Throwaway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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
    let open = || open_menu(&menu_bar);
    let close = || close_menu(&menu_bar);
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
    let measured = || menu_rows(&menu).iter().all(|row| row.1 != MISSING);
    wait_until("two readings measure nothing", measured);
    let rows = menu_rows(&menu);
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
    wait_until("the menu is not read again", measured);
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

/// With the window closed nobody else lists the processes.
fn the_menu_finds_what_started_since(controller: &Controller) {
    let menu_bar = controller.menu_bar().unwrap();
    controller.sheet_window().performClose(None);
    assert!(controller.is_closed());
    let mut command = Command::new("/bin/sleep");
    command.arg("60").stdin(Stdio::null());
    command.stdout(Stdio::null()).stderr(Stdio::null());
    // No other test runs in this program, whose pipes it could inherit.
    #[allow(clippy::disallowed_methods)]
    let started = Throwaway(command.spawn().unwrap());
    let known = || {
        let pid = started.0.id() as i32;
        controller.state().monitor.process(pid).is_some()
    };
    wait(0.1);
    assert!(!known(), "a closed menu lists nothing");
    open_menu(&menu_bar);
    wait_until("the menu does not see a new process", known);
    close_menu(&menu_bar);
}

/// Taking the item off does not count on the menu to say that it closes.
fn removing_the_item_stops_an_open_menu(controller: &Controller) {
    let menu_bar = controller.menu_bar().unwrap();
    open_menu(&menu_bar);
    assert!(menu_bar.is_open());
    controller.set_menu_bar(false, false);
    assert!(!menu_bar.is_open(), "the menu goes on reading");
    controller.set_menu_bar(true, false);
}

/// Quitting with the window closed while containers stop. Only the note that
/// a stop is under way is real: no engine is asked anything.
fn quitting_during_a_stop_brings_the_window_back(controller: &Controller) {
    let window = &controller.ui().window;
    let runtime = controller.containers();
    controller.sheet_window().performClose(None);
    assert!(controller.is_closed());
    assert!(runtime.stops.begin());

    let app = NSApplication::sharedApplication(controller.mtm());
    // SAFETY: a method of the application's delegate, with its signature.
    let reply: NSApplicationTerminateReply =
        unsafe { msg_send![controller, applicationShouldTerminate: &*app] };
    let question = runtime.question.borrow().clone().expect("a question");
    assert_eq!(question.alphaValue(), 0.0, "the test shows its sheet");
    assert_eq!(reply, NSApplicationTerminateReply::TerminateCancel);
    assert!(!controller.is_closed() && window.isVisible());
    assert!(
        window
            .attachedSheet()
            .is_some_and(|sheet| sheet == question)
    );

    // The stop ends, and with it the question.
    runtime.stops.end();
    window.endSheet(&question);
    wait_until("the question stays", || runtime.question.borrow().is_none());
    window.orderOut(None);
}

/// A controller of its own whose window, of the view `key`, is sampled as one
/// in sight. It is never on screen: a locked Mac would say it is covered.
fn sampled(key: &str) -> Retained<Controller> {
    let controller = Controller::new(MainThreadMarker::new().unwrap());
    let index = VIEWS.iter().position(|view| view.key == key).unwrap();
    controller.build_window(index, false);
    controller.refresh();
    controller.start_timer();
    controller.set_menu_bar(true, false);
    controller
}

/// Takes the item off and leaves only the slow timer.
fn let_go(controller: &Controller) {
    controller.set_menu_bar(false, false);
    controller.pause_sampling();
}

/// The menu has the figures of a window that measures the CPU, and measures by
/// itself next to one that does not.
fn the_menu_shares_the_sample_of_the_window() {
    let measured = |rows: &[(String, String)]| rows[0].1 != MISSING;

    let controller = sampled("cpu");
    let menu_bar = controller.menu_bar().unwrap();
    let rows = || menu_rows(&menu_bar.ivars().menu);
    let of_window = || {
        let state = controller.state();
        let usage = Usage::of_sample(&state.monitor, state.hidden)?;
        let percent = |cpu| monirust::format::percent(cpu, controller.decimal());
        let apps = usage.apps.iter();
        let mut all = vec![format!("{:.0} %", usage.total.unwrap())];
        all.extend(apps.map(|app| percent(app.cpu)));
        Some(all)
    };
    // Without memory, which this view does not read.
    let of_menu = || {
        let figures = rows().into_iter().map(|row| row.1).enumerate();
        let figures = figures.filter(|(index, _)| *index != 1);
        Some(figures.map(|(_, figure)| figure).collect::<Vec<_>>())
    };
    open_menu(&menu_bar);
    wait_until("the menu has no figures", || measured(&rows()));
    assert!(of_menu() == of_window(), "the menu measures by itself");
    for _ in 0..2 {
        // Asked too often, macOS repeats its counters, and that measures
        // nothing.
        wait_until("the window has no new sample", || {
            wait(0.5);
            controller.refresh();
            of_window().is_some()
        });
        assert!(of_menu() == of_window(), "the menu does not follow");
    }
    close_menu(&menu_bar);
    let_go(&controller);

    let controller = sampled("memory");
    let menu_bar = controller.menu_bar().unwrap();
    open_menu(&menu_bar);
    wait_until("the menu does not measure by itself", || {
        measured(&menu_rows(&menu_bar.ivars().menu))
    });
    let state = controller.state();
    assert!(!state.monitor.summary().fresh.system_cpu);
    assert!(
        state
            .monitor
            .processes()
            .all(|process| process.cpu.is_none())
    );
    drop(state);
    close_menu(&menu_bar);
    let_go(&controller);
}

/// An invented app, in a folder of its own that goes with it.
struct Bundle {
    folder: PathBuf,
    name: String,
}

impl Bundle {
    const MAIN: &str = "Contents/MacOS/Lamps";
    const WIDGET: &str = "Contents/PlugIns/LampsWidget.appex/Contents/MacOS/LampsWidget";

    fn new() -> Self {
        let name = format!("Lamps {}", std::process::id());
        let folder = std::env::temp_dir().join(format!("monirust-window-{}", std::process::id()));
        let bundle = Bundle { folder, name };
        fs::create_dir_all(&bundle.folder).unwrap();
        // A copy of a program of macOS only runs if it is signed again. It is
        // signed out of the bundle, which has nothing else that codesign wants.
        let program = bundle.folder.join("sleep");
        fs::copy("/bin/sleep", &program).unwrap();
        let mut codesign = Command::new("/usr/bin/codesign");
        codesign.args(["--force", "--sign", "-"]).arg(&program);
        codesign.stdout(Stdio::null()).stderr(Stdio::null());
        // No other test runs in this program, whose pipes it could inherit.
        #[allow(clippy::disallowed_methods)]
        let signed = codesign.status().unwrap();
        assert!(signed.success());
        for path in [Self::MAIN, Self::WIDGET] {
            let path = bundle.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::copy(&program, path).unwrap();
        }
        bundle
    }

    fn path(&self, inside: &str) -> PathBuf {
        self.folder.join(format!("{}.app", self.name)).join(inside)
    }

    fn start(&self, program: &str) -> Throwaway {
        let mut command = Command::new(self.path(program));
        command.arg("120").stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        // As above.
        #[allow(clippy::disallowed_methods)]
        Throwaway(command.spawn().unwrap())
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A process of ours, at work in an invented repository, that joins an app of
/// macOS by its environment, without opening the app. It must be nobody's child and answer for itself, or it
/// would join whatever opened the tests.
struct Joined(libc::pid_t);

impl Joined {
    fn new(bundle: &Bundle, identifier: &str) -> Self {
        unsafe extern "C" {
            fn responsibility_spawnattrs_setdisclaim(
                attrs: *mut libc::posix_spawnattr_t,
                disclaim: libc::c_int,
            ) -> libc::c_int;
        }
        let output = bundle.folder.join("pid");
        let repository = bundle.folder.join("shop");
        fs::create_dir_all(repository.join(".git")).unwrap();
        fs::write(repository.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let text = |text: &str| CString::new(text).unwrap();
        let arguments = [
            text("sh"),
            text("-c"),
            text("cd \"$2\"; \"$0\" 120 </dev/null >/dev/null 2>&1 & echo $! >\"$1\""),
            text(bundle.folder.join("sleep").to_str().unwrap()),
            text(output.to_str().unwrap()),
            text(repository.to_str().unwrap()),
        ];
        let environment = [text(&format!("__CFBundleIdentifier={identifier}"))];
        let pointers = |texts: &[CString]| -> Vec<*mut libc::c_char> {
            let texts = texts.iter().map(|text| text.as_ptr().cast_mut());
            texts.chain([std::ptr::null_mut()]).collect()
        };
        let mut shell = 0;
        let mut attrs: libc::posix_spawnattr_t = std::ptr::null_mut();
        // SAFETY: the attributes are initialised before use and destroyed after,
        // and every string outlives the call. As for `Bundle`, no other test
        // runs in this program.
        #[allow(clippy::disallowed_methods)]
        unsafe {
            assert_eq!(libc::posix_spawnattr_init(&mut attrs), 0);
            assert_eq!(responsibility_spawnattrs_setdisclaim(&mut attrs, 1), 0);
            let status = libc::posix_spawn(
                &mut shell,
                c"/bin/sh".as_ptr(),
                std::ptr::null(),
                &attrs,
                pointers(&arguments).as_ptr(),
                pointers(&environment).as_ptr(),
            );
            libc::posix_spawnattr_destroy(&mut attrs);
            assert_eq!(status, 0);
            assert_eq!(libc::waitpid(shell, &mut 0, 0), shell);
        }
        Joined(fs::read_to_string(output).unwrap().trim().parse().unwrap())
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        // SAFETY: it lives longer than these tests, so the number is still its.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

/// The window names an app of Apple as Finder does, finds it by either name
/// and searches the web for that of its file.
fn an_app_of_apple_has_the_name_finder_gives_it() {
    let bundle = Bundle::new();
    let joined = Joined::new(&bundle, "com.apple.Chess");
    let read = |path: &str| match path {
        "/System/Applications/Chess.app" => "Ajedrez de prueba.app".to_owned(),
        other => other.rsplit('/').next().unwrap().to_owned(),
    };
    monirust::app_names::with(read, || {
        const NAME: &str = "Ajedrez de prueba";
        let controller = sampled("all");
        controller.ui().window.setAlphaValue(0.0);
        let group = || {
            let state = controller.state();
            state.monitor.process(joined.0).map(|process| process.group)
        };
        wait_until("the process is not seen", || {
            controller.refresh();
            group().is_some()
        });
        let row = Row::Group(group().unwrap());
        for text in [NAME, "Chess"] {
            controller.apply_search(text);
            assert!(shown_rows(&controller).contains(&row), "not found: {text}");
        }
        controller.apply_search(NAME);
        assert!(shown_rows(&controller) == [row]);
        let table = &controller.ui().outline;
        let cell = table.viewAtColumn_row_makeIfNecessary(0, 0, true).unwrap();
        let cell = cell.downcast::<NSTableCellView>().unwrap();
        // SAFETY: the cell keeps its text field.
        let text = unsafe { cell.textField() }.unwrap().stringValue();
        assert!(text.to_string() == NAME, "the row has another name");
        assert!(web::row_name(&controller, row).as_deref() == Some("Chess"));
        for (row, label) in [(row, texts::NAME), (Row::Process(joined.0), texts::APP)] {
            let (text, _) = info::preview(&controller, row).unwrap();
            let line = format!("{label}: {NAME}");
            assert!(text.lines().any(|found| found == line), "{label}");
        }

        // What the sheets that quit it would say.
        let project = || {
            let state = controller.state();
            state.monitor.process(joined.0)?.project
        };
        wait_until("the repository is not seen", || {
            controller.refresh();
            project().is_some()
        });
        let (question, _, app) = quit::preview(&controller, row).unwrap();
        assert!(question.contains(NAME) && app.as_deref() == Some(NAME));
        let row = Row::Project(project().unwrap());
        let (_, info, _) = quit::preview(&controller, row).unwrap();
        assert!(info.contains(&texts::app_keeps_running(NAME)));
        controller.show_app(group().unwrap());
        assert!(reopen::preview(&controller, joined.0).as_deref() == Some(NAME));

        controller.apply_search("");
        controller.ui().window.orderOut(None);
        let_go(&controller);
    });
}

fn shown_rows(controller: &Controller) -> Vec<Row> {
    let table = &controller.ui().outline;
    (0..table.numberOfRows())
        .filter_map(|row| Row::from_item(&*table.itemAtRow(row)?))
        .collect()
}

/// An app of which only a widget runs is in the row of such apps, where the
/// menu bar item finds it, and leaves it while the app is open.
fn apps_with_only_extensions_have_their_row() {
    let bundle = Bundle::new();
    let widget = bundle.start(Bundle::WIDGET);
    let controller = sampled("all");
    let ui = controller.ui();
    ui.window.setAlphaValue(0.0);
    let app = || {
        let state = controller.state();
        let mut groups = state.monitor.groups();
        let group = groups.find(|group| *group.name == *bundle.name)?;
        Some((group.id, group.only_extensions, group.members.len()))
    };
    let refresh_until = |what, wanted: &dyn Fn(Option<(u64, bool, usize)>) -> bool| {
        wait_until(what, || {
            controller.refresh();
            wanted(app())
        });
    };
    refresh_until("the widget is not seen", &|app| app.is_some());
    let (id, only_extensions, _) = app().unwrap();
    assert!(only_extensions);
    let app_row = Row::Group(id);
    let shown = || shown_rows(&controller);
    let selected = || outline::selected_row(&ui.outline);
    let at = |row| shown().iter().position(|&shown| shown == row);
    assert!(shown().contains(&Row::Extensions) && !shown().contains(&app_row));

    let select = |row| {
        let index = NSIndexSet::indexSetWithIndex(at(row).unwrap());
        ui.outline
            .selectRowIndexes_byExtendingSelection(&index, false);
    };

    // As picked in the menu bar item.
    controller.show_app(id);
    assert!(selected() == Some(app_row), "it is not found in its row");
    assert!(quit::can_quit(&controller), "it keeps its commands");

    // The app opens and closes.
    let main = bundle.start(Bundle::MAIN);
    refresh_until("the app is not seen to open", &|app| {
        app.is_some_and(|app| app.2 == 2)
    });
    assert!(app() == Some((id, false, 2)));
    let level = |row| ui.outline.levelForRow(at(row).unwrap() as isize);
    assert!(level(app_row) == 0 && selected() == Some(app_row));
    drop(main);
    refresh_until("the app is not seen to close", &|app| {
        app.is_some_and(|app| app.2 == 1)
    });
    assert!(app() == Some((id, true, 1)));
    assert!(level(app_row) == 1 && selected() == Some(app_row));

    // The search opens the row, or finds it by its own name with all it has.
    controller.apply_search(&bundle.name);
    assert!(shown() == [Row::Extensions, app_row]);
    controller.apply_search("");

    // It closes while a search shows it: it stays in sight, and selected.
    // SAFETY: the row is one of this outline.
    let close_row = |row| unsafe {
        let item = ui.outline.itemAtRow(at(row).unwrap() as isize);
        ui.outline.collapseItem(item.as_deref());
    };
    close_row(Row::Extensions);
    let main = bundle.start(Bundle::MAIN);
    refresh_until("the app is not seen to open again", &|app| {
        app.is_some_and(|app| app.2 == 2)
    });
    controller.apply_search(&bundle.name);
    assert!(shown() == [app_row]);
    select(app_row);
    drop(main);
    refresh_until("the app is not seen to close again", &|app| {
        app.is_some_and(|app| app.2 == 1)
    });
    assert!(shown() == [Row::Extensions, app_row], "the match is hidden");
    assert!(selected() == Some(app_row));
    // One that the user closes is not opened again.
    close_row(Row::Extensions);
    controller.refresh();
    assert!(shown() == [Row::Extensions]);
    controller.apply_search("");

    // Without a search the row that the search opened closes, and stands for
    // the app that was selected in it.
    controller.apply_search(&bundle.name);
    select(app_row);
    controller.apply_search("");
    assert!(!shown().contains(&app_row));
    assert!(selected() == Some(Row::Extensions), "the selection is lost");
    controller.show_app(id);
    controller.apply_search(texts::EXTENSIONS.get());
    assert!(shown().contains(&app_row));
    // SAFETY: the row is one of this outline.
    unsafe {
        let item = ui.outline.itemAtRow(at(app_row).unwrap() as isize);
        ui.outline.expandItem(item.as_deref());
    }
    assert!(shown().contains(&Row::Process(widget.0.id() as i32)));
    controller.apply_search("");

    // The row itself is no app.
    select(Row::Extensions);
    assert!(!quit::can_quit(&controller) && !reopen::can_reopen(&controller));
    assert!(web::row_name(&controller, Row::Extensions).is_none());
    assert!(info::can_open_selected(&controller));
    for language in Lang::ALL {
        with(language, || {
            let (text, buttons) = info::preview(&controller, Row::Extensions).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let says = |label: Text, value: &str| {
                let line = format!("{label}: {value}");
                assert!(lines.contains(&line.as_str()), "{language:?}: {label}");
            };
            says(texts::NAME, texts::EXTENSIONS.get());
            says(texts::WHAT_IT_IS, texts::EXTENSIONS_ARE.get());
            let state = controller.state();
            let figures = state.monitor.extension_figures(state.hidden).unwrap();
            says(texts::PROCESSES, &figures.members.to_string());
            says(texts::MEMORY, &state.memory_text(figures.readable_memory()));
            for label in [texts::CPU_PERCENT, texts::CPU_TIME] {
                let start = format!("{label}: ");
                let line = lines.iter().find(|line| line.starts_with(&start));
                assert!(line.is_some_and(|line| !line.ends_with(MISSING)), "{label}");
            }
            assert_eq!(buttons, [texts::COPY.get(), texts::CLOSE.get()]);
        });
    }

    ui.window.orderOut(None);
    let_go(&controller);
}

/// The view selector leaves room for the other items of the toolbar at the
/// default width of the window, in every language, also while the button of the
/// abandoned processes is there. At the minimum width macOS
/// moves it to the overflow menu, as it did before.
fn the_selector_fits(mtm: MainThreadMarker) {
    // The title, the quit button, the filter, the search field, and what the
    // toolbar adds around each item, measured on macOS 27.
    const OTHERS: f64 = 555.0;
    // The button of the abandoned processes with a count of two digits.
    const ABANDONED: f64 = 72.0;
    for language in Lang::ALL {
        let width = with(language, || {
            let titles: Vec<_> = VIEWS
                .iter()
                .map(|view| NSString::from_str(view.title.get()))
                .collect();
            let titles = NSArray::from_retained_slice(&titles);
            // SAFETY: a control without a target or an action.
            let control = unsafe {
                NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                    &titles,
                    NSSegmentSwitchTracking::SelectOne,
                    None,
                    None,
                    mtm,
                )
            };
            window::fit_segments(&control);
            control.frame().size.width
        });
        assert!(
            width + OTHERS + ABANDONED <= window::DEFAULT_WIDTH,
            "{language:?}: {width}"
        );
        println!("the selector takes {width} points in {language:?}");
    }
}

/// What a cell draws, without a window.
fn drawn(cell: &NSTableCellView) -> Vec<u8> {
    let bounds = cell.bounds();
    let image = cell.bitmapImageRepForCachingDisplayInRect(bounds).unwrap();
    cell.cacheDisplayInRect_toBitmapImageRep(bounds, &image);
    image.TIFFRepresentation().unwrap().to_vec()
}

/// Names that differ only at their end are drawn differently at the default
/// width, also in a cell that had another name before.
fn long_names_keep_their_end(mtm: MainThreadMarker) {
    // What the outline takes from the column for a row two levels down.
    const INDENT: f64 = 40.0;
    let make = || Col::Name.make_cell(Col::Name.width() - INDENT, mtm);
    let write = |cell: &NSTableCellView, name: &str| {
        // SAFETY: reading the outlet set up in `Col::make_cell`.
        let text = unsafe { cell.textField() }.unwrap();
        text.setStringValue(&NSString::from_str(name));
        text.intrinsicContentSize().width > text.frame().size.width
    };
    let reused = make();
    let helper = "Acme Browser Helper (Beta Renderer)";
    let ends = [
        "Acme Browser Helper (Beta Renderer, Extension)",
        "Acme Browser Helper (Beta Renderer) — Abandoned",
        "Acme Browser Helper (Beta Renderer) — new-menu",
    ];
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for name in [helper].into_iter().chain(ends) {
        let new = make();
        assert!(write(&new, name), "{name} fits, and proves nothing");
        assert!(!write(&reused, "Acme"));
        write(&reused, name);
        let image = drawn(&new);
        assert!(image == drawn(&reused), "{name} in a reused cell");
        assert!(!seen.contains(&image), "{name} looks like another name");
        seen.push(image);
    }
}

/// Only the names are cut in the middle, in the cells of the real table.
fn only_names_are_cut_in_the_middle(controller: &Controller) {
    let outline = &controller.ui().outline;
    let columns = outline.tableColumns();
    assert!(outline.numberOfRows() > 0 && columns.len() > 1);
    for (index, column) in columns.iter().enumerate() {
        let view = outline
            .viewAtColumn_row_makeIfNecessary(index as isize, 0, true)
            .unwrap();
        let cell = view.downcast::<NSTableCellView>().unwrap();
        // SAFETY: reading the outlet set up in `Col::make_cell`.
        let text = unsafe { cell.textField() }.unwrap();
        let expected = match Col::from_identifier(&column.identifier()).unwrap() {
            Col::Name => NSLineBreakMode::ByTruncatingMiddle,
            _ => NSLineBreakMode::ByTruncatingTail,
        };
        assert_eq!(text.lineBreakMode(), expected, "column {index}");
    }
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

    long_names_keep_their_end(mtm);
    only_names_are_cut_in_the_middle(&controller);
    tab_reaches_the_graphs(&controller, &[GraphKind::Cpu, GraphKind::Memory]);

    the_menu_bar_item_keeps_the_app(&controller);
    the_menu_shows_the_apps(&controller);
    the_menu_finds_what_started_since(&controller);
    removing_the_item_stops_an_open_menu(&controller);
    quitting_during_a_stop_brings_the_window_back(&controller);
    controller.set_menu_bar(false, false);
    the_menu_shares_the_sample_of_the_window();
    apps_with_only_extensions_have_their_row();
    an_app_of_apple_has_the_name_finder_gives_it();

    // Another view brings its own graph.
    let cpu = VIEWS.iter().find(|view| view.key == "cpu").unwrap();
    window::replace_summary(controller.ui(), cpu, mtm);
    tab_reaches_the_graphs(&controller, &[GraphKind::Cpu]);
    the_selector_fits(mtm);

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
