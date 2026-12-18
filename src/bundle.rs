//! Resolves `__CFBundleIdentifier` values to installed, user-facing apps.
//!
//! The answer is cached per identifier because it comes from LaunchServices
//! through AppKit and every sample may ask about the same few apps.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;

use crate::group::user_facing_bundle;

fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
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
    if let Some(cached) = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(identifier)
    {
        return cached.clone();
    }
    let resolved = autoreleasepool(|_| {
        let url = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(identifier))?;
        let path = url.path()?.to_string();
        user_facing_bundle(&path).map(str::to_owned)
    });
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(identifier.to_owned(), resolved.clone());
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
}
