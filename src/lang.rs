//! The language of the window's texts.
//!
//! The texts themselves are in [`crate::texts`]. The language is English
//! until [`set`] says otherwise, and only the window does: `monirust-cli`
//! never calls it, so whatever the library writes for both stays in English
//! there.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

/// A language the window is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
}

impl Lang {
    /// Every language, the fallback first.
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    /// The code macOS knows it by, as in the bundle's `CFBundleLocalizations`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }

    /// Its name in itself, the same whatever language the window is in.
    pub fn own_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|lang| lang.code() == code)
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static OVERRIDE: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Sets the language for the rest of the run. Call it before showing any
/// text: nothing on screen is rewritten.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    OVERRIDE.get().unwrap_or_else(|| {
        if CURRENT.load(Ordering::Relaxed) == Lang::Es as u8 {
            Lang::Es
        } else {
            Lang::En
        }
    })
}

/// Runs `f` with `lang` as the language of this thread only, for tests that
/// run beside others.
pub fn with<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let _restore = Restore(OVERRIDE.replace(Some(lang)));
    f()
}

/// A fixed text in every language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    pub en: &'static str,
    pub es: &'static str,
}

impl Text {
    pub fn get(self) -> &'static str {
        match current() {
            Lang::En => self.en,
            Lang::Es => self.es,
        }
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_english_until_a_language_is_set() {
        let text = Text {
            en: "Quit",
            es: "Salir",
        };
        assert_eq!(current(), Lang::En);
        assert_eq!(text.get(), "Quit");
        assert_eq!(with(Lang::Es, || text.get()), "Salir");
        assert_eq!(text.to_string(), "Quit");
    }

    #[test]
    fn codes_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Lang::from_code("fr"), None);
    }
}
