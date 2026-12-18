//! Resolves `__CFBundleIdentifier` values to installed, user-facing apps.
//!
//! The answer is cached per identifier because it comes from LaunchServices
//! through AppKit and every sample may ask about the same few apps.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;

use crate::group::user_facing_bundle;

/// How long a failed lookup is trusted before LaunchServices is asked again,
/// so an app installed after monirust starts eventually resolves.
const NEGATIVE_TTL: Duration = Duration::from_secs(60);

struct Entry {
    path: Option<String>,
    /// When a negative entry may be looked up again; `None` for positives.
    retry_at: Option<Instant>,
}

impl Entry {
    fn fresh(&self, now: Instant) -> bool {
        self.path.is_some() || self.retry_at.is_none_or(|at| now < at)
    }
}

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bundle path of the installed, user-facing app with `identifier`, if any.
///
/// A bundle identifier that belongs to a system agent under
/// `/System/Library/` (Dock, Control Center…) is rejected the same way rule
/// 1 rejects its bundle, except Finder.
pub fn resolve(identifier: &str) -> Option<String> {
    if identifier.is_empty() {
        return None;
    }
    let now = Instant::now();
    if let Some(entry) = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(identifier)
        && entry.fresh(now)
    {
        return entry.path.clone();
    }
    let resolved = autoreleasepool(|_| {
        let url = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(identifier))?;
        let path = url.path()?.to_string();
        user_facing_bundle(&path).map(str::to_owned)
    });
    let entry = Entry {
        path: resolved.clone(),
        retry_at: resolved.is_none().then(|| Instant::now() + NEGATIVE_TTL),
    };
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(identifier.to_owned(), entry);
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_an_installed_app_and_rejects_unknown_or_system_agents() {
        let finder = resolve("com.apple.finder").expect("Finder is installed");
        assert!(finder.ends_with("/Finder.app"), "{finder}");
        assert_eq!(resolve("com.example.not-installed-monirust"), None);
        assert_eq!(resolve("com.apple.dock"), None);
        assert_eq!(resolve(""), None);
    }

    #[test]
    fn negative_cache_entries_expire() {
        let now = Instant::now();
        let missing = Entry {
            path: None,
            retry_at: Some(now + Duration::from_secs(1)),
        };
        assert!(missing.fresh(now));
        assert!(!missing.fresh(now + Duration::from_secs(2)));
        let found = Entry {
            path: Some("/Applications/Foo.app".to_owned()),
            retry_at: None,
        };
        assert!(found.fresh(now + Duration::from_secs(60)));
    }
}
