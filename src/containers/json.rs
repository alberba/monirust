//! Reads the few fields we need out of a JSON reply, and steps over the rest
//! without keeping it.
//!
//! The text comes from a socket and is not trusted: anything that is not JSON,
//! or is nested too deep, gives `None`.

use std::borrow::Cow;

/// Deepest nesting followed; the engine's replies stay under ten.
const MAX_DEPTH: usize = 32;

pub struct Json<'t> {
    text: &'t [u8],
    at: usize,
    depth: usize,
}

impl<'t> Json<'t> {
    pub fn new(text: &'t [u8]) -> Self {
        Json {
            text,
            at: 0,
            depth: 0,
        }
    }

    /// Whether nothing but blanks is left.
    pub fn is_over(&mut self) -> bool {
        self.peek().is_none()
    }

    /// Calls `field` with each key of an object. It must read or skip the
    /// value. `null` counts as an empty object.
    pub fn object(&mut self, mut field: impl FnMut(&str, &mut Self) -> Option<()>) -> Option<()> {
        self.items(b'{', b'}', |json| {
            let key = json.text()?;
            (json.next()? == b':').then_some(())?;
            field(&key, json)
        })
    }

    /// Calls `item` at each item of an array. It must read or skip it. `null`
    /// counts as an empty array.
    pub fn array(&mut self, item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.items(b'[', b']', item)
    }

    /// A string; `null` counts as an empty one.
    pub fn string(&mut self) -> Option<String> {
        if self.peek()? == b'n' {
            self.word("null")?;
            return Some(String::new());
        }
        self.text().map(Cow::into_owned)
    }

    /// A whole number that fits, or `Some(None)` for any other value.
    pub fn number(&mut self) -> Option<Option<u64>> {
        self.peek()?;
        let start = self.at;
        self.skip()?;
        let value = std::str::from_utf8(&self.text[start..self.at]).ok()?;
        Some(value.parse().ok())
    }

    /// Steps over a value of any kind.
    pub fn skip(&mut self) -> Option<()> {
        match self.peek()? {
            b'{' => self.items(b'{', b'}', |json| {
                json.raw_text()?;
                (json.next()? == b':').then_some(())?;
                json.skip()
            }),
            b'[' => self.array(Json::skip),
            b'"' => self.raw_text().map(|_| ()),
            b't' => self.word("true"),
            b'f' => self.word("false"),
            b'n' => self.word("null"),
            b'-' | b'0'..=b'9' => {
                let rest = &self.text[self.at..];
                let is_part = |b: &u8| matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E');
                self.at += rest.iter().take_while(|b| is_part(b)).count();
                Some(())
            }
            _ => None,
        }
    }

    fn items(
        &mut self,
        open: u8,
        close: u8,
        mut item: impl FnMut(&mut Self) -> Option<()>,
    ) -> Option<()> {
        if self.peek()? == b'n' {
            return self.word("null");
        }
        (self.next()? == open && self.depth < MAX_DEPTH).then_some(())?;
        self.depth += 1;
        if self.peek()? == close {
            self.at += 1;
        } else {
            loop {
                item(self)?;
                match self.next()? {
                    b',' => {}
                    end if end == close => break,
                    _ => return None,
                }
            }
        }
        self.depth -= 1;
        Some(())
    }

    /// The next byte that is not a blank, without taking it.
    fn peek(&mut self) -> Option<u8> {
        let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
        let rest = self.text.get(self.at..)?;
        self.at += rest.iter().take_while(|b| blank(b)).count();
        self.text.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn word(&mut self, word: &str) -> Option<()> {
        self.text[self.at..]
            .starts_with(word.as_bytes())
            .then(|| self.at += word.len())
    }

    /// What is between the quotes of a string, as written.
    fn raw_text(&mut self) -> Option<&'t [u8]> {
        (self.next()? == b'"').then_some(())?;
        let start = self.at;
        loop {
            match self.text.get(self.at)? {
                b'"' => break,
                b'\\' => self.at += 2,
                _ => self.at += 1,
            }
        }
        self.at += 1;
        Some(&self.text[start..self.at - 1])
    }

    fn text(&mut self) -> Option<Cow<'t, str>> {
        let raw = std::str::from_utf8(self.raw_text()?).ok()?;
        if !raw.contains('\\') {
            return Some(Cow::Borrowed(raw));
        }
        let mut text = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some((before, after)) = rest.split_once('\\') {
            text.push_str(before);
            let kind = after.chars().next()?;
            rest = &after[kind.len_utf8()..];
            text.push(match kind {
                '"' | '\\' | '/' => kind,
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let mut unit = hex(rest)?;
                    rest = &rest[4..];
                    if (0xd800..0xdc00).contains(&unit)
                        && let Some(low) = rest.strip_prefix("\\u").and_then(hex)
                        && (0xdc00..0xe000).contains(&low)
                    {
                        unit = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                        rest = &rest[6..];
                    }
                    char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER)
                }
                _ => return None,
            });
        }
        text.push_str(rest);
        Some(Cow::Owned(text))
    }
}

/// The four hexadecimal digits `text` starts with.
fn hex(text: &str) -> Option<u32> {
    let digits = text.get(..4)?;
    let all = digits.bytes().all(|b| b.is_ascii_hexdigit());
    all.then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skips(text: &str) -> bool {
        let mut json = Json::new(text.as_bytes());
        json.skip().is_some() && json.is_over()
    }

    #[test]
    fn any_value_can_be_stepped_over() {
        for text in [
            "{}",
            "[]",
            " { \"a\" : [ 1 , -2.5e+3 , true , false , null , \"\\\"}\" ] } ",
            "18446744073709551615",
        ] {
            assert!(skips(text), "{text}");
        }
        for text in [
            "", "{", "[1,", "[1 2]", "{\"a\"}", "{\"a\":}", "{a:1}", "\"open", "\"open\\", "nul",
            "[]]", "<html>",
        ] {
            assert!(!skips(text), "{text}");
        }
    }

    #[test]
    fn deep_nesting_is_refused() {
        let nested = |depth| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(skips(&nested(MAX_DEPTH)));
        assert!(!skips(&nested(MAX_DEPTH + 1)));
        assert!(!skips(&"[".repeat(1_000_000)));
    }

    #[test]
    fn strings_are_unescaped() {
        let read = |text: &str| Json::new(text.as_bytes()).string();
        assert_eq!(read(r#""a\"\\\/\n\u00e9""#).as_deref(), Some("a\"\\/\né"));
        assert_eq!(read(r#""\ud83d\ude00""#).as_deref(), Some("😀"));
        assert_eq!(read(r#""\ud83dx""#).as_deref(), Some("\u{fffd}x"));
        assert_eq!(read("null").as_deref(), Some(""));
        for bad in [r#""\u12""#, r#""\u+123""#, r#""\x""#, "\"\\é\"", "7"] {
            assert_eq!(read(bad), None, "{bad}");
        }
        assert_eq!(Json::new(b"\"\xff\"").string(), None);
    }

    #[test]
    fn a_number_that_does_not_fit_is_none() {
        let read = |text: &str| Json::new(text.as_bytes()).number();
        assert_eq!(read("42"), Some(Some(42)));
        assert_eq!(read("18446744073709551615"), Some(Some(u64::MAX)));
        assert_eq!(read("18446744073709551616"), Some(None));
        assert_eq!(read("-1"), Some(None));
        assert_eq!(read("1.5"), Some(None));
        assert_eq!(read("null"), Some(None));
        assert_eq!(read("}"), None);
    }
}
