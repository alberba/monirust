//! The name the window shows for an app, by the path of its bundle.
//!
//! An app goes by the name of its file, which for some of Apple's is not the
//! one their users know: `FindMy` is Find My, and Buscar in Spanish. The window
//! shows those as Finder does. Only it asks to, with [`use_finder_names`]:
//! `monirust-cli` never does, so its names do not depend on a language.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path};
use std::sync::{Mutex, PoisonError};

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString};

use crate::group::bundle_name;
use crate::project;

/// Where macOS keeps its own apps, which nobody else can write to. Any other
/// app could declare the name of another one, so it keeps that of its file.
const APPLES: &str = "/System/Applications/";

type Read = Box<dyn Fn(&str) -> String + Send>;

struct Names {
    read: Read,
    /// Those read, by bundle, kept until monirust quits: macOS has a few dozen
    /// apps, and their names change only with the language, on reopening.
    known: HashMap<String, String>,
}

impl Names {
    fn new(read: impl Fn(&str) -> String + Send + 'static) -> Self {
        Names {
            read: Box::new(read),
            known: HashMap::new(),
        }
    }

    fn of(&mut self, bundle: &str) -> String {
        if let Some(name) = self.known.get(bundle) {
            return name.clone();
        }
        let read = (self.read)(bundle);
        // Finder adds the suffix when it is set to show all of them.
        let name = bundle_name(&read);
        let name = if name.is_empty() {
            bundle_name(bundle)
        } else {
            name
        };
        self.known.insert(bundle.to_owned(), name.to_owned());
        name.to_owned()
    }
}

static NAMES: Mutex<Option<Names>> = Mutex::new(None);

thread_local! {
    static OVERRIDE: RefCell<Option<Names>> = const { RefCell::new(None) };
}

/// Makes [`shown`] give Apple's apps the name Finder does, for the rest of the
/// run. Call it before the first sample: a group keeps the name it started with.
///
/// macOS gives them in the language it chose for this program among those its
/// bundle declares, which is the window's. Outside a bundle it is English.
pub fn use_finder_names() {
    *NAMES.lock().unwrap_or_else(PoisonError::into_inner) = Some(Names::new(finder_name));
}

fn finder_name(bundle: &str) -> String {
    if !project::can_look_at(bundle) {
        return String::new();
    }
    autoreleasepool(|_| {
        #[expect(clippy::disallowed_methods, reason = "cleared above")]
        let name = NSFileManager::defaultManager().displayNameAtPath(&NSString::from_str(bundle));
        name.to_string()
    })
}

/// The name to show for the app at `bundle`. Each one is read once.
pub fn shown(bundle: &str) -> Cow<'_, str> {
    if !is_apples(bundle) {
        return Cow::Borrowed(bundle_name(bundle));
    }
    OVERRIDE
        .with_borrow_mut(|names| names.as_mut().map(|names| names.of(bundle)))
        .or_else(|| {
            let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
            names.as_mut().map(|names| names.of(bundle))
        })
        .map_or(Cow::Borrowed(bundle_name(bundle)), Cow::Owned)
}

fn is_apples(bundle: &str) -> bool {
    bundle.starts_with(APPLES)
        // What a launch agent opens is free text, and could lead out of there.
        && Path::new(bundle)
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

/// Runs `f` with the names that `read` gives in this thread only, for tests
/// that run beside others.
pub fn with<R>(read: impl Fn(&str) -> String + Send + 'static, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Names>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.set(self.0.take());
        }
    }
    let _restore = Restore(OVERRIDE.replace(Some(Names::new(read))));
    f()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const FIND_MY: &str = "/System/Applications/FindMy.app";

    #[test]
    fn apps_go_by_their_file_until_the_window_asks_otherwise() {
        assert_eq!(shown(FIND_MY), "FindMy");
        with(
            |_| "Buscar.app".to_owned(),
            || {
                assert_eq!(shown(FIND_MY), "Buscar");
            },
        );
        assert_eq!(shown(FIND_MY), "FindMy");
    }

    #[test]
    fn finder_is_asked_once_for_each_app() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let read = move |_: &str| {
            counted.fetch_add(1, Ordering::Relaxed);
            "Buscar".to_owned()
        };
        with(read, || {
            for _ in 0..3 {
                assert_eq!(shown(FIND_MY), "Buscar");
            }
            assert_eq!(reads.load(Ordering::Relaxed), 1);
            shown("/System/Applications/Utilities/Console.app");
            assert_eq!(reads.load(Ordering::Relaxed), 2);
        });
    }

    #[test]
    fn only_the_apps_macos_protects_can_have_another_name() {
        with(
            |path| panic!("asked for {path}"),
            || {
                for bundle in [
                    "/Applications/Acme.app",
                    "/Users/alice/System/Applications/Acme.app",
                    "/System/Applications Extra/Acme.app",
                    "/System/Library/CoreServices/Acme.app",
                    "/System/Volumes/Data/Applications/Acme.app",
                    "/System/Applications/../../Applications/Acme.app",
                ] {
                    assert_eq!(shown(bundle), "Acme", "{bundle}");
                }
            },
        );
    }

    #[test]
    fn an_app_without_a_name_keeps_that_of_its_file() {
        for nothing in ["", ".app"] {
            with(
                move |_| nothing.to_owned(),
                || assert_eq!(shown(FIND_MY), "FindMy"),
            );
        }
    }

    /// A test is no bundle, so macOS answers in English on any Mac.
    #[test]
    fn finder_gives_the_names_of_this_mac() {
        with(finder_name, || {
            assert_eq!(shown("/System/Applications/VoiceMemos.app"), "Voice Memos");
            assert_eq!(shown("/System/Applications/Nowhere.app"), "Nowhere");
        });
    }
}
