//! The main menu bar. Items without a target travel the responder chain, so
//! AppKit handles the standard ones and [`Controller`](super::controller)
//! the rest.

use std::fmt::Display;

use monirust::{texts, views};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSInteger, NSString};

use super::lang::{self, ns};
use super::updater;

pub fn install(app: &NSApplication, mtm: MainThreadMarker, target: &AnyObject) {
    let bar = NSMenu::new(mtm);

    let app_menu = submenu(&bar, "monirust", mtm);
    add(
        &app_menu,
        texts::ABOUT,
        sel!(orderFrontStandardAboutPanel:),
        "",
        mtm,
    );
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(
        &app_menu,
        texts::CHECK_FOR_UPDATES,
        sel!(checkForUpdates:),
        "",
        mtm,
    );
    let automatic = add(
        &app_menu,
        texts::CHECK_AUTOMATICALLY,
        sel!(toggleAutomaticUpdates:),
        "",
        mtm,
    );
    automatic.setState(updater::automatic_menu_state());
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let language = submenu(&app_menu, texts::LANGUAGE, mtm);
    for (index, choice) in lang::Choice::ALL.into_iter().enumerate() {
        let item = add(&language, choice.title(), sel!(chooseLanguage:), "", mtm);
        item.setTag(index as NSInteger);
    }
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let services = submenu(&app_menu, texts::SERVICES, mtm);
    app.setServicesMenu(Some(&services));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(&app_menu, texts::HIDE, sel!(hide:), "h", mtm);
    let others = add(
        &app_menu,
        texts::HIDE_OTHERS,
        sel!(hideOtherApplications:),
        "h",
        mtm,
    );
    others
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(
        &app_menu,
        texts::SHOW_ALL,
        sel!(unhideAllApplications:),
        "",
        mtm,
    );
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add(&app_menu, texts::QUIT_MONIRUST, sel!(terminate:), "q", mtm);

    let edit = submenu(&bar, texts::EDIT, mtm);
    add(&edit, texts::UNDO, sel!(undo:), "z", mtm);
    add(&edit, texts::REDO, sel!(redo:), "Z", mtm);
    edit.addItem(&NSMenuItem::separatorItem(mtm));
    add(&edit, texts::CUT, sel!(cut:), "x", mtm);
    add(&edit, texts::COPY, sel!(copy:), "c", mtm);
    add(&edit, texts::PASTE, sel!(paste:), "v", mtm);
    add(&edit, texts::SELECT_ALL, sel!(selectAll:), "a", mtm);
    edit.addItem(&NSMenuItem::separatorItem(mtm));
    add(&edit, texts::FIND, sel!(focusSearch:), "f", mtm);

    let view = submenu(&bar, texts::VIEW, mtm);
    for (index, spec) in views::VIEWS.iter().enumerate() {
        let item = add(&view, spec.title, sel!(selectView:), spec.shortcut, mtm);
        item.setTag(index as NSInteger);
    }
    view.addItem(&NSMenuItem::separatorItem(mtm));
    let hide_macos = add(&view, texts::HIDE_MACOS, sel!(toggleHideMacOS:), "", mtm);
    let hide_apple = add(&view, texts::HIDE_APPLE, sel!(toggleHideApple:), "", mtm);
    view.addItem(&NSMenuItem::separatorItem(mtm));
    let show = add(
        &view,
        texts::SHOW_IN_MENU_BAR,
        sel!(toggleMenuBarItem:),
        "",
        mtm,
    );
    // SAFETY: the controller outlives the menu bar.
    unsafe {
        hide_macos.setTarget(Some(target));
        hide_apple.setTarget(Some(target));
        show.setTarget(Some(target));
    }
    view.addItem(&NSMenuItem::separatorItem(mtm));
    add(&view, texts::GET_INFO, sel!(getInfo:), "i", mtm);
    let search = add(&view, texts::SEARCH_WEB, sel!(searchWeb:), "g", mtm);
    search
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    view.addItem(&NSMenuItem::separatorItem(mtm));
    let quit = add(
        &view,
        texts::QUIT_PROCESS_MENU,
        sel!(quitProcess:),
        "q",
        mtm,
    );
    quit.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(
        &view,
        texts::QUIT_AND_REOPEN_MENU,
        sel!(quitAndReopen:),
        "",
        mtm,
    );
    add(
        &view,
        texts::STOP_CONTAINERS_MENU,
        sel!(stopContainers:),
        "",
        mtm,
    );
    add(&view, texts::CLEAN_UP_MENU, sel!(cleanUp:), "", mtm);

    let window = submenu(&bar, texts::WINDOW, mtm);
    add(
        &window,
        texts::MINIMIZE,
        sel!(performMiniaturize:),
        "m",
        mtm,
    );
    add(&window, texts::ZOOM, sel!(performZoom:), "", mtm);
    window.addItem(&NSMenuItem::separatorItem(mtm));
    add(
        &window,
        texts::BRING_ALL_TO_FRONT,
        sel!(arrangeInFront:),
        "",
        mtm,
    );
    app.setWindowsMenu(Some(&window));

    let help = submenu(&bar, texts::HELP, mtm);
    add(&help, texts::WHATS_NEW, sel!(whatsNew:), "", mtm);
    app.setHelpMenu(Some(&help));

    app.setMainMenu(Some(&bar));
}

fn submenu(parent: &NSMenu, title: impl Display, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let title = ns(title);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title);
    item.setSubmenu(Some(&menu));
    parent.addItem(&item);
    menu
}

fn add(
    menu: &NSMenu,
    title: impl Display,
    action: Sel,
    key: &str,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: every action used here takes a single `sender` argument.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    menu.addItem(&item);
    item
}
