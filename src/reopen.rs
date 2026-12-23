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
    /// itself and leave two copies.
    pub job: bool,
}

/// Whether the app in `bundle` can be opened again from there once it quits.
///
/// Not the parts of macOS (Finder), which it starts and stops itself, nor an
/// app that macOS runs from a temporary read-only copy (App Translocation),
/// whose path goes away with it.
pub fn can_reopen_bundle(bundle: &str) -> bool {
    !bundle.starts_with("/System/Library/") && !bundle.contains("/AppTranslocation/")
}

/// The process to quit and open again, given every main process of the app.
/// `None` with several copies open: the row does not say which one is meant,
/// and only one would come back.
pub fn main_process(mains: &[Main], uid: u32) -> Option<pid_t> {
    match mains {
        [main] if main.uid == uid && main.regular && !main.job => Some(main.pid),
        _ => None,
    }
}

/// What there is to see of the app during the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// The very process that was asked to quit is still there.
    pub running: bool,
    /// Another copy from the same bundle is open.
    pub open_again: bool,
    pub bundle_exists: bool,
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
/// whether the app got the request to quit.
pub fn step(asked: bool, deadline_ns: u64, now_ns: u64, seen: Seen) -> Step {
    let late = now_ns >= deadline_ns;
    match seen {
        Seen { running: true, .. } if !asked => Step::NotAsked,
        Seen { running: true, .. } if late => Step::StillRunning,
        Seen { running: true, .. } => Step::Wait,
        Seen {
            open_again: true, ..
        } => Step::AlreadyOpen,
        _ if late => Step::TooLate,
        Seen {
            bundle_exists: false,
            ..
        } => Step::BundleGone,
        _ => Step::Open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Main = Main {
        pid: 42,
        uid: 501,
        regular: true,
        job: false,
    };
    const RUNNING: Seen = Seen {
        running: true,
        open_again: false,
        bundle_exists: true,
    };
    const GONE: Seen = Seen {
        running: false,
        ..RUNNING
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
        assert_eq!(main_process(&[Main { job: true, ..MAIN }], 501), None);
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

    #[test]
    fn opens_only_once_the_process_has_exited() {
        assert_eq!(step(true, DEADLINE, 0, RUNNING), Step::Wait);
        assert_eq!(step(true, DEADLINE, 99, RUNNING), Step::Wait);
        assert_eq!(step(true, DEADLINE, 99, GONE), Step::Open);
        // Another copy says nothing about the one that was asked.
        let both = Seen {
            open_again: true,
            ..RUNNING
        };
        assert_eq!(step(true, DEADLINE, 50, both), Step::Wait);
    }

    #[test]
    fn an_app_that_stays_is_never_reopened_later() {
        assert_eq!(step(true, DEADLINE, 100, RUNNING), Step::StillRunning);
        // It exits between two looks, one on each side of the limit.
        assert_eq!(step(true, DEADLINE, 100, GONE), Step::TooLate);
        assert_eq!(step(true, DEADLINE, 9_000, GONE), Step::TooLate);
    }

    #[test]
    fn a_request_that_was_not_delivered_ends_at_once() {
        assert_eq!(step(false, DEADLINE, 0, RUNNING), Step::NotAsked);
        // It had exited by itself while the sheet was open.
        assert_eq!(step(false, DEADLINE, 0, GONE), Step::Open);
    }

    #[test]
    fn never_two_copies() {
        let again = Seen {
            open_again: true,
            ..GONE
        };
        for (asked, now) in [(true, 1), (false, 1), (true, 100)] {
            assert_eq!(step(asked, DEADLINE, now, again), Step::AlreadyOpen);
        }
        let moved = Seen {
            bundle_exists: false,
            ..again
        };
        assert_eq!(step(true, DEADLINE, 1, moved), Step::AlreadyOpen);
    }

    #[test]
    fn a_bundle_that_went_away_is_not_opened() {
        let missing = Seen {
            bundle_exists: false,
            ..GONE
        };
        assert_eq!(step(true, DEADLINE, 1, missing), Step::BundleGone);
    }
}
