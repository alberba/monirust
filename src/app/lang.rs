//! Which language the window is in, and the Language menu that changes it.
//!
//! The choice is macOS's own setting for the language of one app: the
//! `AppleLanguages` key in the app's defaults, the one System Settings writes.
//! So our texts, the menu, System Settings and what AppKit writes by itself
//! agree. AppKit reads it only when an app starts, and so do we: a change is
//! seen after reopening.

use std::fmt::Display;

use block2::RcBlock;
use monirust::lang::{self, Lang};
use monirust::{texts, update};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, Message};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSControlStateValue,
    NSControlStateValueOff, NSControlStateValueOn, NSModalResponse,
};
use objc2_foundation::{
    NSArray, NSBundle, NSInteger, NSLocale, NSProcessInfo, NSString, NSUserDefaults, ns_string,
};

use super::containers;
use super::controller::Controller;
use super::reopen;
use super::updater;

/// The key macOS keeps an app's languages under, best first.
const KEY: &str = "AppleLanguages";

/// A text of [`texts`] for AppKit.
pub fn ns(text: impl Display) -> Retained<NSString> {
    NSString::from_str(&text.to_string())
}

/// What the Language menu can be set to, in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    System,
    Use(Lang),
}

impl Choice {
    pub const ALL: [Choice; 3] = [Choice::System, Choice::Use(Lang::En), Choice::Use(Lang::Es)];

    pub fn title(self) -> &'static str {
        match self {
            Choice::System => texts::SYSTEM_DEFAULT.get(),
            Choice::Use(lang) => lang.own_name(),
        }
    }
}

/// Starts the window in the language macOS prefers for this app.
pub fn set_at_launch() {
    lang::set(best_match(&NSLocale::preferredLanguages()));
}

/// The language of ours macOS would pick for someone who prefers
/// `languages`: English when it finds none. It works outside a bundle too,
/// where there is nothing to say which languages the app has.
fn best_match(languages: &NSArray<NSString>) -> Lang {
    let ours: Vec<_> = Lang::ALL
        .iter()
        .map(|lang| NSString::from_str(lang.code()))
        .collect();
    NSBundle::preferredLocalizationsFromArray_forPreferences(
        &NSArray::from_retained_slice(&ours),
        Some(languages),
    )
    .firstObject()
    .and_then(|code| Lang::from_code(&code.to_string()))
    .unwrap_or(Lang::En)
}

/// The languages stored in the defaults of `domain` alone. Asking for the key
/// in the usual way would also find the system's.
fn stored(defaults: &NSUserDefaults, domain: &NSString) -> Option<Retained<NSArray<NSString>>> {
    let value = defaults
        .persistentDomainForName(domain)?
        .objectForKey(&NSString::from_str(KEY))?;
    let languages: Vec<_> = value
        .downcast_ref::<NSArray>()?
        .iter()
        .filter_map(|language| language.downcast::<NSString>().ok())
        .collect();
    (!languages.is_empty()).then(|| NSArray::from_retained_slice(&languages))
}

/// The choice stored for the app. System Settings can have written a variant
/// (`es-ES`) or a language we do not have: the choice is then the one that
/// macOS makes of it.
fn read(defaults: &NSUserDefaults, domain: &NSString) -> Choice {
    stored(defaults, domain).map_or(Choice::System, |languages| {
        Choice::Use(best_match(&languages))
    })
}

/// Stores `choice` in `defaults`, whose domain is `domain`. Choosing what is
/// already chosen keeps the variant System Settings wrote. System Default
/// always removes the key: an empty or malformed value reads as no choice, but
/// macOS still finds it.
fn write(defaults: &NSUserDefaults, domain: &NSString, choice: Choice) {
    if choice != Choice::System && read(defaults, domain) == choice {
        return;
    }
    let key = NSString::from_str(KEY);
    match choice {
        Choice::System => defaults.removeObjectForKey(&key),
        Choice::Use(lang) => {
            let languages = NSArray::from_retained_slice(&[NSString::from_str(lang.code())]);
            let value: &AnyObject = &languages;
            // SAFETY: an array of strings is a property list.
            unsafe { defaults.setObject_forKey(Some(value), &key) };
        }
    }
}

/// The name of our own defaults: the bundle identifier or, outside a bundle,
/// the name of the program.
fn own_domain() -> Retained<NSString> {
    NSBundle::mainBundle()
        .bundleIdentifier()
        .unwrap_or_else(|| NSProcessInfo::processInfo().processName())
}

/// The language the next launch will be in with `choice`.
fn next_language(defaults: &NSUserDefaults, choice: Choice) -> Lang {
    match choice {
        Choice::Use(lang) => lang,
        Choice::System => stored(defaults, ns_string!("NSGlobalDomain"))
            .map_or(Lang::En, |languages| best_match(&languages)),
    }
}

/// Checkmark of the Language menu's item `tag`.
pub fn menu_state(tag: NSInteger) -> NSControlStateValue {
    let current = read(&NSUserDefaults::standardUserDefaults(), &own_domain());
    let choice = usize::try_from(tag)
        .ok()
        .and_then(|index| Choice::ALL.get(index));
    if choice == Some(&current) {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    }
}

/// Whether the language can be changed now: reopening would cut short an open
/// sheet, a clean-up that is still quitting processes, containers
/// being stopped, or the wait for an app that is to be opened again.
pub fn can_choose(controller: &Controller) -> bool {
    nothing_under_way([
        controller.ui().window.attachedSheet().is_some(),
        controller.is_cleaning_up(),
        containers::is_stopping(controller),
        reopen::is_pending(controller),
    ])
}

/// Of a sheet, a clean-up, a stop of containers and a reopening.
fn nothing_under_way(under_way: [bool; 4]) -> bool {
    under_way == [false; 4]
}

/// Stores the choice of the Language menu's item `tag` and, if it changes the
/// language on screen, asks whether to reopen monirust now.
pub fn choose(controller: &Controller, tag: NSInteger) {
    let choice = usize::try_from(tag)
        .ok()
        .and_then(|index| Choice::ALL.get(index));
    let Some(&choice) = choice.filter(|_| can_choose(controller)) else {
        return;
    };
    let defaults = NSUserDefaults::standardUserDefaults();
    write(&defaults, &own_domain(), choice);
    let next = next_language(&defaults, choice);
    if next == lang::current() {
        return;
    }
    let bundle = std::env::current_exe()
        .ok()
        .and_then(|executable| update::enclosing_app(&executable));
    let alert = NSAlert::new(controller.mtm());
    alert.setAlertStyle(NSAlertStyle::Informational);
    let Some(bundle) = bundle else {
        // Only an app bundle can be opened again as an app.
        alert.setMessageText(&ns(texts::language_chosen(next.own_name())));
        alert.setInformativeText(&ns(texts::REOPEN_BY_HAND));
        alert.addButtonWithTitle(&ns(texts::OK));
        alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), None);
        return;
    };
    alert.setMessageText(&ns(texts::reopen_question(next.own_name())));
    alert.setInformativeText(&ns(texts::REOPEN_INFO));
    alert.addButtonWithTitle(&ns(texts::REOPEN_NOW));
    alert
        .addButtonWithTitle(&ns(texts::LATER))
        .setKeyEquivalent(ns_string!("\u{1b}"));
    let this = controller.retain();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if response == NSAlertFirstButtonReturn {
            reopen(&this, &bundle);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(controller.sheet_window(), Some(&handler));
}

/// Opens a new copy of the app and quits this one, which stays if macOS could
/// not open it.
fn reopen(controller: &Controller, bundle: &std::path::Path) {
    // The rest of what the window remembers is stored as it changes.
    controller.persist_columns();
    updater::open_new_copy(controller, bundle, |controller, error| {
        let window = &controller.ui().window;
        // A sheet opened meanwhile would keep this copy from quitting.
        if let Some(sheet) = window.attachedSheet() {
            window.endSheet(&sheet);
        }
        match error {
            None => NSApplication::sharedApplication(controller.mtm()).terminate(None),
            Some(error) => updater::present_alert(
                controller,
                NSAlertStyle::Warning,
                texts::REOPEN_FAILED.get(),
                &error,
            ),
        }
    });
}

/// Width of the widest line of `text` in the system font, for the tests that
/// check that every language fits.
#[cfg(test)]
pub fn text_width(text: &str, size: f64) -> f64 {
    width_in_font(text, objc2_app_kit::NSFont::systemFontOfSize(size))
}

/// [`text_width`] in any font.
#[cfg(test)]
pub fn width_in_font(text: &str, font: Retained<objc2_app_kit::NSFont>) -> f64 {
    use objc2_app_kit::{NSFontAttributeName, NSStringDrawing};
    use objc2_foundation::NSDictionary;
    let font: Retained<AnyObject> = font.into();
    // SAFETY: reading an AppKit constant.
    let key = unsafe { NSFontAttributeName };
    let attributes = NSDictionary::from_retained_objects(&[key], &[font]);
    text.split('\n')
        .map(|line| {
            // SAFETY: the attribute has the documented type.
            unsafe { NSString::from_str(line).sizeWithAttributes(Some(&attributes)) }.width
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use objc2::AnyThread;

    use super::*;

    fn languages(codes: &[&str]) -> Retained<NSArray<NSString>> {
        let codes: Vec<_> = codes.iter().map(|code| NSString::from_str(code)).collect();
        NSArray::from_retained_slice(&codes)
    }

    #[test]
    fn the_language_waits_for_whatever_is_under_way() {
        assert!(nothing_under_way([false; 4]));
        for one in 0..4 {
            assert!(!nothing_under_way(std::array::from_fn(|at| at == one)));
        }
    }

    #[test]
    fn the_first_preferred_language_we_have_is_used() {
        for (preferred, lang) in [
            (&["es"][..], Lang::Es),
            (&["es-ES", "en-GB"], Lang::Es),
            (&["es-419"], Lang::Es),
            (&["es-MX"], Lang::Es),
            (&["en-GB", "es-ES"], Lang::En),
            (&["en"], Lang::En),
            (&["fr-FR", "es-ES", "en"], Lang::Es),
            (&["fr-FR", "en-US", "es-ES"], Lang::En),
            (&["fr-FR"], Lang::En),
            (&["ja-JP", "de-DE"], Lang::En),
            (&[], Lang::En),
        ] {
            assert_eq!(best_match(&languages(preferred)), lang, "{preferred:?}");
        }
    }

    #[test]
    fn the_choice_is_the_setting_of_macos() {
        // Defaults of the test's own, never the app's.
        let name = NSString::from_str("io.github.alberba.monirust.test-language");
        let defaults =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name)).unwrap();
        defaults.removePersistentDomainForName(&name);
        let key = NSString::from_str(KEY);
        let put = |value: &AnyObject| {
            // SAFETY: the values below are property lists.
            unsafe { defaults.setObject_forKey(Some(value), &key) };
        };
        let raw = || {
            stored(&defaults, &name).map(|languages| {
                languages
                    .iter()
                    .map(|language| language.to_string())
                    .collect::<Vec<_>>()
            })
        };

        // The system's languages are not a choice.
        assert_eq!(read(&defaults, &name), Choice::System);
        for choice in [
            Choice::Use(Lang::Es),
            Choice::Use(Lang::En),
            Choice::System,
            Choice::Use(Lang::En),
        ] {
            write(&defaults, &name, choice);
            assert_eq!(read(&defaults, &name), choice);
        }
        assert_eq!(raw(), Some(vec!["en".to_owned()]));
        write(&defaults, &name, Choice::System);
        assert_eq!(raw(), None);

        // What System Settings can have written.
        for (codes, choice) in [
            (&["es-ES"][..], Choice::Use(Lang::Es)),
            (&["en-GB"], Choice::Use(Lang::En)),
            (&["fr-FR"], Choice::Use(Lang::En)),
            (&["fr-FR", "es-ES"], Choice::Use(Lang::Es)),
            (&[], Choice::System),
        ] {
            put(&languages(codes));
            assert_eq!(read(&defaults, &name), choice, "{codes:?}");
        }
        put(ns_string!("es"));
        assert_eq!(read(&defaults, &name), Choice::System, "not a list");

        // System Default leaves nothing behind, not even what is no choice.
        let left = || {
            let domain = defaults.persistentDomainForName(&name);
            domain.is_some_and(|domain| domain.objectForKey(&key).is_some())
        };
        let malformed: [&AnyObject; 2] = [ns_string!("es"), &languages(&[])];
        for value in malformed {
            put(value);
            assert!(left(), "{value:?}");
            write(&defaults, &name, Choice::System);
            assert!(!left(), "{value:?}");
        }

        // Choosing the same keeps the variant; another replaces it.
        put(&languages(&["es-ES"]));
        write(&defaults, &name, Choice::Use(Lang::Es));
        assert_eq!(raw(), Some(vec!["es-ES".to_owned()]));
        write(&defaults, &name, Choice::Use(Lang::En));
        assert_eq!(raw(), Some(vec!["en".to_owned()]));

        defaults.removePersistentDomainForName(&name);
    }

    #[test]
    fn languages_are_named_in_themselves() {
        let titles = |lang| lang::with(lang, || Choice::ALL.map(Choice::title));
        assert_eq!(titles(Lang::En), ["System Default", "English", "Español"]);
        assert_eq!(titles(Lang::Es)[1..], ["English", "Español"]);
    }
}
