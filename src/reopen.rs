//! Rules for quitting an app and opening it again: which apps it is offered
//! for, and what to do at each moment of the wait.
//!
//! The window reads the facts from macOS and acts; nothing here does either.
//! The app is only ever asked to quit, so it can refuse, and a reopen that
//! does not happen within [`LIMIT_SECONDS`] never does.

use libc::pid_t;

/// How long the app has to quit. Enough for a large app to shut down and for
/// the user to answer a question about unsaved changes, and short enough that
/// they still remember asking when the app comes back.
pub const LIMIT_SECONDS: u64 = 30;

/// A main process of an app's bundle, as macOS sees it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Main {
    pub pid: pid_t,
    pub uid: u32,
    /// Has a Quit command of its own: a regular app, with a Dock icon. Any
    /// other could only be stopped with a signal, which asks nothing.
    pub regular: bool,
    /// Started by launchd as one of its jobs, which may start it again by
    /// itself and leave two copies. `None` when macOS does not tell.
    pub job: Option<bool>,
}

/// Whether two paths name the same app bundle.
///
/// The kernel, AppKit and Launch Services do not always spell the path of an
/// app in a cryptex, such as Safari, the same way.
pub fn same_bundle(a: &str, b: &str) -> bool {
    a == b || without_cryptex(a) == without_cryptex(b)
}

/// `path` as a folder and the rest, with an app of the system's cryptex under
/// `/Applications`, where macOS links to it.
fn without_cryptex(path: &str) -> (&str, &str) {
    const APPLICATIONS: &str = "/Applications/";
    const CRYPTEXES: [&str; 2] = [
        "/System/Volumes/Preboot/Cryptexes/App",
        "/System/Cryptexes/App",
    ];
    let inside = CRYPTEXES
        .iter()
        .find_map(|cryptex| path.strip_prefix(cryptex))
        .filter(|rest| rest.starts_with('/'));
    let app = match inside {
        Some(rest) => rest.strip_prefix("/System/Applications/"),
        None => path.strip_prefix(APPLICATIONS),
    };
    match app {
        Some(app) => (APPLICATIONS, app),
        None => ("", inside.unwrap_or(path)),
    }
}

/// Whether the app a question was about has quit and is open again: none of
/// the main processes it `named` is among those `open` now, by unique id.
pub fn came_back(named: &[u64], open: &[u64]) -> bool {
    !named.is_empty() && !open.is_empty() && named.iter().all(|id| !open.contains(id))
}

/// Whether the app in `bundle` can be opened again from there once it quits.
///
/// Not the parts of macOS (Finder), which it starts and stops itself, nor an
/// app that macOS runs from a temporary read-only copy (App Translocation),
/// whose path goes away with it.
pub fn can_reopen_bundle(bundle: &str) -> bool {
    !without_cryptex(bundle).1.starts_with("/System/Library/")
        && !bundle.contains("/AppTranslocation/")
}

/// The process to quit and open again, given every main process of the app.
/// `None` with several copies open: the row does not say which one is meant,
/// and only one would come back.
///
/// Not knowing whether it is a job of launchd does not rule it out: ordinary
/// apps are among those that do not say, and a copy that launchd has started
/// is looked for before opening another.
pub fn main_process(mains: &[Main], uid: u32) -> Option<pid_t> {
    match mains {
        [main] if main.uid == uid && main.regular && main.job != Some(true) => Some(main.pid),
        _ => None,
    }
}

/// What to do now. Every step but [`Step::Wait`] ends the wait for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Open,
    /// The user, or the app itself, opened it first: nothing is left to do.
    AlreadyOpen,
    /// The request to quit could not be delivered.
    NotAsked,
    StillRunning,
    /// It quit, but the limit had passed when that was seen, as when the Mac
    /// slept meanwhile.
    TooLate,
    BundleGone,
}

/// The step at `now_ns` of a wait that ends at `deadline_ns`. `asked` says
/// whether the app got the request to quit, and `running` whether that very
/// process is still there.
///
/// The rest is only looked at once it has gone: whether the app is open again
/// from the same bundle and last, as it can mean reading the disk, whether
/// the bundle exists.
pub fn step(
    asked: bool,
    deadline_ns: u64,
    now_ns: u64,
    running: bool,
    open_again: impl FnOnce() -> bool,
    bundle_exists: impl FnOnce() -> bool,
) -> Step {
    let late = now_ns >= deadline_ns;
    if running {
        return match (asked, late) {
            (false, _) => Step::NotAsked,
            (true, true) => Step::StillRunning,
            (true, false) => Step::Wait,
        };
    }
    if open_again() {
        Step::AlreadyOpen
    } else if late {
        Step::TooLate
    } else if bundle_exists() {
        Step::Open
    } else {
        Step::BundleGone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Main = Main {
        pid: 42,
        uid: 501,
        regular: true,
        job: Some(false),
    };
    const JOB: Main = Main {
        job: Some(true),
        ..MAIN
    };
    const DEADLINE: u64 = 100;

    #[test]
    fn offered_for_the_only_main_process_of_the_user() {
        assert_eq!(main_process(&[MAIN], 501), Some(42));
        assert_eq!(main_process(&[], 501), None, "no main process");
        assert_eq!(main_process(&[MAIN], 502), None, "another user's");
        assert_eq!(
            main_process(&[MAIN, Main { pid: 43, ..MAIN }], 501),
            None,
            "two copies"
        );
        let accessory = Main {
            regular: false,
            ..MAIN
        };
        assert_eq!(main_process(&[accessory], 501), None, "only a signal");
        assert_eq!(main_process(&[JOB], 501), None);
        let unknown = Main { job: None, ..MAIN };
        assert_eq!(main_process(&[unknown], 501), Some(42), "does not say");
    }

    #[test]
    fn not_offered_for_parts_of_macos_or_temporary_copies() {
        assert!(can_reopen_bundle("/Applications/Acme.app"));
        assert!(can_reopen_bundle("/System/Applications/TextEdit.app"));
        assert!(!can_reopen_bundle(
            "/System/Library/CoreServices/Finder.app"
        ));
        assert!(!can_reopen_bundle(
            "/private/var/folders/x/T/AppTranslocation/1234/d/Acme.app"
        ));
    }

    /// The step for an app that is still there; nothing else is looked at.
    fn running(asked: bool, now: u64) -> Step {
        let unread = || panic!("looked at too early");
        step(asked, DEADLINE, now, true, unread, unread)
    }

    /// The step once it has gone.
    fn gone(asked: bool, now: u64, open_again: bool, exists: bool) -> Step {
        step(asked, DEADLINE, now, false, || open_again, || exists)
    }

    #[test]
    fn opens_only_once_the_process_has_exited() {
        assert_eq!(running(true, 0), Step::Wait);
        assert_eq!(running(true, 99), Step::Wait);
        assert_eq!(gone(true, 99, false, true), Step::Open);
    }

    #[test]
    fn an_app_that_stays_is_never_reopened_later() {
        assert_eq!(running(true, 100), Step::StillRunning);
        // It exits between two looks, one on each side of the limit.
        assert_eq!(gone(true, 100, false, true), Step::TooLate);
        assert_eq!(gone(true, 9_000, false, true), Step::TooLate);
    }

    #[test]
    fn a_request_that_was_not_delivered_ends_at_once() {
        assert_eq!(running(false, 0), Step::NotAsked);
        // It had exited by itself while the sheet was open.
        assert_eq!(gone(false, 0, false, true), Step::Open);
    }

    #[test]
    fn never_two_copies() {
        for (asked, now) in [(true, 1), (false, 1), (true, 100)] {
            for exists in [true, false] {
                assert_eq!(gone(asked, now, true, exists), Step::AlreadyOpen);
            }
        }
    }

    #[test]
    fn a_bundle_that_went_away_is_not_opened() {
        assert_eq!(gone(true, 1, false, false), Step::BundleGone);
    }

    #[test]
    fn a_question_about_a_copy_that_was_replaced() {
        assert!(came_back(&[1], &[2]));
        assert!(!came_back(&[1], &[1]), "still open");
        assert!(!came_back(&[1], &[1, 2]), "still open, with another");
        assert!(!came_back(&[1, 2], &[2]), "one of the two named");
        assert!(!came_back(&[1], &[]), "gone for good");
        assert!(!came_back(&[], &[2]), "no app was named");
    }

    #[test]
    fn an_app_in_a_cryptex_is_one_app_however_it_is_spelled() {
        const SAFARI: [&str; 3] = [
            "/Applications/Safari.app",
            "/System/Cryptexes/App/System/Applications/Safari.app",
            "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app",
        ];
        for a in SAFARI {
            assert!(can_reopen_bundle(a), "{a}");
            for b in SAFARI {
                assert!(same_bundle(a, b), "{a} {b}");
            }
            for other in [
                "/Applications/Acme.app",
                "/Applications/Utilities/Safari.app",
                "/Users/alice/Applications/Safari.app",
                "/System/Applications/Safari.app",
                "/System/Cryptexes/Apple/System/Applications/Safari.app",
            ] {
                assert!(!same_bundle(a, other), "{a} {other}");
            }
        }
        assert!(same_bundle("/opt/Acme.app", "/opt/Acme.app"));
        assert!(!can_reopen_bundle(
            "/System/Cryptexes/App/System/Library/CoreServices/Acme.app"
        ));
    }
}
