//! The main menu bar. Items without a target travel the responder chain, so
//! AppKit handles the standard ones and [`Controller`](super::controller)
//! the rest.

use monirust::views;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSInteger, NSString};

use super::updater;

pub fn install(app: &NSApplication, mtm: MainThreadMarker, target: &AnyObject) {
    let bar = NSMenu::new(mtm);

    let app_menu = submenu(&bar, "monirust", mtm);
    add(
        &app_menu,
        "About monirust",
        sel!(orderFrontStandardAboutPanel:),
        "",
        mtm,
    );
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(
        &app_menu,
        "Check for Updates…",
        sel!(checkForUpdates:),
        "",
        mtm,
    );
    let automatic = add(
        &app_menu,
        "Check for Updates Automatically",
        sel!(toggleAutomaticUpdates:),
        "",
        mtm,
    );
    automatic.setState(updater::automatic_menu_state());
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let services = submenu(&app_menu, "Services", mtm);
    app.setServicesMenu(Some(&services));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(&app_menu, "Hide monirust", sel!(hide:), "h", mtm);
    let others = add(
        &app_menu,
        "Hide Others",
        sel!(hideOtherApplications:),
        "h",
        mtm,
    );
    others
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(&app_menu, "Show All", sel!(unhideAllApplications:), "", mtm);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(&app_menu, "Quit monirust", sel!(terminate:), "q", mtm);

    let edit = submenu(&bar, "Edit", mtm);
    add(&edit, "Undo", sel!(undo:), "z", mtm);
    add(&edit, "Redo", sel!(redo:), "Z", mtm);
    edit.addItem(&NSMenuItem::separatorItem(mtm));
    add(&edit, "Cut", sel!(cut:), "x", mtm);
    add(&edit, "Copy", sel!(copy:), "c", mtm);
    add(&edit, "Paste", sel!(paste:), "v", mtm);
    add(&edit, "Select All", sel!(selectAll:), "a", mtm);
    edit.addItem(&NSMenuItem::separatorItem(mtm));
    add(&edit, "Find", sel!(focusSearch:), "f", mtm);

    let view = submenu(&bar, "View", mtm);
    for (index, spec) in views::VIEWS.iter().enumerate() {
        let item = add(&view, spec.title, sel!(selectView:), spec.shortcut, mtm);
        item.setTag(index as NSInteger);
    }
    view.addItem(&NSMenuItem::separatorItem(mtm));
    let hide_macos = add(
        &view,
        "Hide macOS Processes",
        sel!(toggleHideMacOS:),
        "",
        mtm,
    );
    let hide_apple = add(&view, "Hide Apple Apps", sel!(toggleHideApple:), "", mtm);
    // SAFETY: the controller outlives the menu bar.
    unsafe {
        hide_macos.setTarget(Some(target));
        hide_apple.setTarget(Some(target));
    }
    view.addItem(&NSMenuItem::separatorItem(mtm));
    add(&view, "Get Info", sel!(getInfo:), "i", mtm);
    let search = add(&view, "Search the Web", sel!(searchWeb:), "g", mtm);
    search
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    view.addItem(&NSMenuItem::separatorItem(mtm));
    let quit = add(&view, "Quit Process…", sel!(quitProcess:), "q", mtm);
    quit.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(
        &view,
        "Quit Abandoned Processes…",
        sel!(quitAbandoned:),
        "",
        mtm,
    );

    let window = submenu(&bar, "Window", mtm);
    add(&window, "Minimize", sel!(performMiniaturize:), "m", mtm);
    add(&window, "Zoom", sel!(performZoom:), "", mtm);
    window.addItem(&NSMenuItem::separatorItem(mtm));
    add(
        &window,
        "Bring All to Front",
        sel!(arrangeInFront:),
        "",
        mtm,
    );
    app.setWindowsMenu(Some(&window));

    let help = submenu(&bar, "Help", mtm);
    add(&help, "What's New", sel!(whatsNew:), "", mtm);
    app.setHelpMenu(Some(&help));

    app.setMainMenu(Some(&bar));
}

fn submenu(parent: &NSMenu, title: &str, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title);
    item.setSubmenu(Some(&menu));
    parent.addItem(&item);
    menu
}

fn add(
    menu: &NSMenu,
    title: &str,
    action: Sel,
    key: &str,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: every action used here takes a single `sender` argument.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    menu.addItem(&item);
    item
}
