//! The app's persistence for the "Never mark as abandoned" choices, stored
//! in `NSUserDefaults` as arrays of `[executable path, arguments…]`.

use monirust::abandoned::IgnoreKey;
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

/// `NSUserDefaults` key for the "Never mark as abandoned" choices.
pub const IGNORED_DEFAULTS_KEY: &str = "NeverMarkAbandoned";

/// Reads the ignored programs from `defaults`.
pub fn load(defaults: &NSUserDefaults) -> Vec<IgnoreKey> {
    let Some(array) = defaults.arrayForKey(&NSString::from_str(IGNORED_DEFAULTS_KEY)) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for value in array.iter() {
        let Ok(entry) = value.downcast::<NSArray>() else {
            continue;
        };
        let mut parts = Vec::new();
        for item in entry.iter() {
            let Ok(text) = item.downcast::<NSString>() else {
                continue;
            };
            parts.push(text.to_string());
        }
        let mut parts = parts.into_iter();
        let Some(path) = parts.next() else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        keys.push(IgnoreKey {
            path,
            args: parts.collect(),
        });
    }
    keys
}

/// Writes the ignored programs to `defaults` as property-list arrays.
pub fn save(defaults: &NSUserDefaults, keys: &[IgnoreKey]) {
    let mut entries: Vec<_> = Vec::with_capacity(keys.len());
    for key in keys {
        let mut parts: Vec<_> = Vec::with_capacity(key.args.len() + 1);
        parts.push(NSString::from_str(&key.path));
        for arg in &key.args {
            parts.push(NSString::from_str(arg));
        }
        entries.push(NSArray::from_retained_slice(&parts));
    }
    let array = NSArray::from_retained_slice(&entries);
    // SAFETY: nested arrays of strings are valid property-list values.
    unsafe {
        defaults.setObject_forKey(Some(&array), &NSString::from_str(IGNORED_DEFAULTS_KEY));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::AnyThread;

    #[test]
    fn ignored_keys_round_trip_through_user_defaults() {
        let suite = "io.github.alberba.monirust.test-ignored".to_owned();
        let name = NSString::from_str(&suite);
        let Some(defaults) =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))
        else {
            panic!("suite defaults");
        };
        struct Cleanup {
            defaults: objc2::rc::Retained<NSUserDefaults>,
            name: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                self.defaults
                    .removePersistentDomainForName(&NSString::from_str(&self.name));
            }
        }
        let _cleanup = Cleanup {
            defaults: defaults.clone(),
            name: suite,
        };
        let keys = vec![
            IgnoreKey::new("/usr/bin/node", ["--profile", "acp"].map(str::to_owned)),
            IgnoreKey::new("/bin/sleep", Vec::new()),
        ];
        save(&defaults, &keys);
        // A fresh instance reads what was persisted.
        let Some(reopened) =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name))
        else {
            panic!("reopened defaults");
        };
        assert_eq!(load(&reopened), keys);
    }
}
