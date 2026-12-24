//! Read-only property list parsing through CoreFoundation.
//!
//! Launchd reads XML and binary property lists, so [`parse`] hands the bytes
//! to the system's own parser (`CFPropertyListCreateWithData`) instead of
//! shelling out to `plutil` or adding a crate.

use std::ffi::{CStr, CString, c_char, c_void};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::ptr;

/// Longest declaration of a bundle read, in bytes. Real ones take a few
/// thousand.
pub(crate) const MAX_DECLARATION: u64 = 1 << 20;

type CFIndex = isize;
type CFTypeRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDataRef = *const c_void;
type CFPropertyListRef = *const c_void;
type CFStringEncoding = u32;
type CFOptionFlags = u64;

const UTF8: CFStringEncoding = 0x0800_0100;
const PROPERTY_LIST_IMMUTABLE: CFOptionFlags = 0;

/// A property list dictionary, kept alive until it is dropped.
pub struct Dictionary {
    raw: CFPropertyListRef,
}

impl Drop for Dictionary {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `raw` is a +1 object returned by
            // `CFPropertyListCreateWithData`.
            unsafe { CFRelease(self.raw) }
        }
    }
}

/// Reads the property list at `path`, what a bundle declares. The caller clears
/// the path.
#[expect(clippy::disallowed_methods, reason = "for the caller to clear")]
pub fn read(path: &Path) -> Option<Dictionary> {
    // Anyone can put anything there: a pipe would wait for a writer, and a huge
    // file would fill the memory.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_DECLARATION {
        return None;
    }
    let mut data = Vec::new();
    // It can grow after its length was read.
    file.take(MAX_DECLARATION).read_to_end(&mut data).ok()?;
    parse(&data)
}

/// Parses an XML or binary property list whose root is a dictionary.
pub fn parse(data: &[u8]) -> Option<Dictionary> {
    if data.is_empty() {
        return None;
    }
    let length = CFIndex::try_from(data.len()).ok()?;
    // SAFETY: `data` is readable for `length` bytes and a null allocator
    // asks for the default one.
    let cf_data = unsafe { CFDataCreate(ptr::null(), data.as_ptr(), length) };
    if cf_data.is_null() {
        return None;
    }
    let cf_data = Owned(cf_data);
    // SAFETY: `cf_data` is a CFData; null format and error out-pointers are
    // accepted when the caller does not need them.
    let raw = unsafe {
        CFPropertyListCreateWithData(
            ptr::null(),
            cf_data.0,
            PROPERTY_LIST_IMMUTABLE,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if raw.is_null() {
        return None;
    }
    // SAFETY: both are plain CoreFoundation type IDs.
    let is_dictionary = unsafe { CFGetTypeID(raw) } == unsafe { CFDictionaryGetTypeID() };
    if !is_dictionary {
        // SAFETY: `raw` is a +1 CoreFoundation object.
        unsafe { CFRelease(raw) };
        return None;
    }
    Some(Dictionary { raw })
}

impl Dictionary {
    pub fn string(&self, key: &str) -> Option<String> {
        let value = self.value(key)?;
        // SAFETY: both are plain CoreFoundation type IDs.
        if unsafe { CFGetTypeID(value) } != unsafe { CFStringGetTypeID() } {
            return None;
        }
        // SAFETY: the type check confirmed `value` is a CFString.
        unsafe { cf_string(value.cast::<c_void>()) }
    }

    /// The dictionary under `key`.
    pub fn dictionary(&self, key: &str) -> Option<Dictionary> {
        let value = self.value(key)?;
        // SAFETY: both are plain CoreFoundation type IDs.
        if unsafe { CFGetTypeID(value) } != unsafe { CFDictionaryGetTypeID() } {
            return None;
        }
        // SAFETY: `value` is a valid object; the +1 it gets here is released
        // when the returned dictionary is dropped.
        let raw = unsafe { CFRetain(value) };
        Some(Dictionary { raw })
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        let value = self.value(key)?;
        // SAFETY: both are plain CoreFoundation type IDs.
        if unsafe { CFGetTypeID(value) } != unsafe { CFBooleanGetTypeID() } {
            return None;
        }
        // SAFETY: the type check confirmed `value` is a CFBoolean.
        Some(unsafe { CFBooleanGetValue(value) } != 0)
    }

    pub fn string_array(&self, key: &str) -> Option<Vec<String>> {
        let value = self.value(key)?;
        // SAFETY: both are plain CoreFoundation type IDs.
        if unsafe { CFGetTypeID(value) } != unsafe { CFArrayGetTypeID() } {
            return None;
        }
        // SAFETY: the type check confirmed `value` is a CFArray.
        let array = value.cast::<c_void>();
        // SAFETY: `array` is a valid CFArray.
        let count = unsafe { CFArrayGetCount(array) };
        if count < 0 {
            return None;
        }
        let mut items = Vec::new();
        for index in 0..count {
            // SAFETY: `index` is below the array's count.
            let item = unsafe { CFArrayGetValueAtIndex(array, index) };
            if item.is_null() {
                continue;
            }
            // SAFETY: both are plain CoreFoundation type IDs.
            if unsafe { CFGetTypeID(item) } != unsafe { CFStringGetTypeID() } {
                continue;
            }
            // SAFETY: the type check confirmed `item` is a CFString.
            if let Some(text) = unsafe { cf_string(item) } {
                items.push(text);
            }
        }
        Some(items)
    }

    fn value(&self, key: &str) -> Option<CFTypeRef> {
        let key = Owned::from_string(key)?;
        // SAFETY: `self.raw` is a CFDictionary and `key.0` a CFString.
        let value = unsafe { CFDictionaryGetValue(self.raw.cast::<c_void>(), key.0) };
        (!value.is_null()).then_some(value)
    }
}

/// A +1 CoreFoundation object released on drop.
struct Owned(CFTypeRef);

impl Owned {
    fn from_string(text: &str) -> Option<Self> {
        let text = CString::new(text).ok()?;
        // SAFETY: `text` is NUL-terminated.
        let raw = unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), UTF8) };
        (!raw.is_null()).then_some(Owned(raw))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a +1 CoreFoundation object.
            unsafe { CFRelease(self.0) }
        }
    }
}

/// Copies a CFString into a Rust string.
///
/// # Safety
///
/// `string` must be a valid CFString.
unsafe fn cf_string(string: CFTypeRef) -> Option<String> {
    let string = string.cast::<c_void>();
    // SAFETY: the caller guarantees `string` is a CFString.
    let max = unsafe { CFStringGetMaximumSizeForEncoding(CFStringGetLength(string), UTF8) };
    if max < 0 {
        return None;
    }
    let mut buffer = vec![0u8; usize::try_from(max).ok()?.checked_add(1)?];
    // SAFETY: `buffer` has room for `max + 1` bytes including the terminator.
    let ok = unsafe {
        CFStringGetCString(
            string,
            buffer.as_mut_ptr().cast::<c_char>(),
            buffer.len() as CFIndex,
            UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString wrote a NUL-terminated C string.
    let text = unsafe { CStr::from_ptr(buffer.as_ptr().cast::<c_char>()) };
    Some(text.to_string_lossy().into_owned())
}

type CFBooleanRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
    fn CFPropertyListCreateWithData(
        allocator: CFTypeRef,
        data: CFDataRef,
        options: CFOptionFlags,
        format: *mut u64,
        error: *mut CFTypeRef,
    ) -> CFPropertyListRef;
    fn CFStringCreateWithCString(
        allocator: CFTypeRef,
        c_str: *const c_char,
        encoding: CFStringEncoding,
    ) -> CFStringRef;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: CFStringEncoding) -> CFIndex;
    fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> u8;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
    fn CFBooleanGetValue(boolean: CFBooleanRef) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFRetain(object: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>io.github.alberba.test</string>
    <key>ProgramArguments</key>
    <array><string>/bin/sleep</string><string>5</string></array>
    <key>RunAtLoad</key><true/>
    <key>Disabled</key><false/>
    <key>Count</key><integer>3</integer>
</dict>
</plist>
"#;

    const BINARY: [u8; 147] = [
        0x62, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x30, 0x30, 0xd4, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
        0x07, 0x0a, 0x58, 0x44, 0x69, 0x73, 0x61, 0x62, 0x6c, 0x65, 0x64, 0x55, 0x4c, 0x61, 0x62,
        0x65, 0x6c, 0x5f, 0x10, 0x10, 0x50, 0x72, 0x6f, 0x67, 0x72, 0x61, 0x6d, 0x41, 0x72, 0x67,
        0x75, 0x6d, 0x65, 0x6e, 0x74, 0x73, 0x59, 0x52, 0x75, 0x6e, 0x41, 0x74, 0x4c, 0x6f, 0x61,
        0x64, 0x08, 0x5f, 0x10, 0x16, 0x69, 0x6f, 0x2e, 0x67, 0x69, 0x74, 0x68, 0x75, 0x62, 0x2e,
        0x61, 0x6c, 0x62, 0x65, 0x72, 0x62, 0x61, 0x2e, 0x74, 0x65, 0x73, 0x74, 0xa2, 0x08, 0x09,
        0x5a, 0x2f, 0x62, 0x69, 0x6e, 0x2f, 0x73, 0x6c, 0x65, 0x65, 0x70, 0x51, 0x35, 0x09, 0x08,
        0x11, 0x1a, 0x20, 0x33, 0x3d, 0x3e, 0x57, 0x5a, 0x65, 0x67, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0b, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x68,
    ];

    #[test]
    fn a_dictionary_inside_outlives_the_one_it_was_in() {
        let xml = r#"<plist version="1.0"><dict><key>Inner</key><dict>
            <key>Label</key><string>lamp</string></dict><key>Label</key><string>x</string>
            </dict></plist>"#;
        let inner = {
            let outer = parse(xml.as_bytes()).unwrap();
            assert!(outer.dictionary("Label").is_none());
            assert!(outer.dictionary("Missing").is_none());
            outer.dictionary("Inner").unwrap()
        };
        assert_eq!(inner.string("Label").as_deref(), Some("lamp"));
    }

    #[test]
    fn parses_xml_property_lists() {
        let dict = parse(XML.as_bytes()).expect("XML plist");
        assert_eq!(
            dict.string("Label").as_deref(),
            Some("io.github.alberba.test")
        );
        assert_eq!(
            dict.string_array("ProgramArguments"),
            Some(vec!["/bin/sleep".to_owned(), "5".to_owned()])
        );
        assert_eq!(dict.bool("RunAtLoad"), Some(true));
        assert_eq!(dict.bool("Disabled"), Some(false));
        assert_eq!(dict.string("Count"), None);
        assert_eq!(dict.string("Missing"), None);
        assert_eq!(dict.bool("Label"), None);
        assert_eq!(dict.string_array("Label"), None);
    }

    #[test]
    fn parses_binary_property_lists() {
        let dict = parse(&BINARY).expect("binary plist");
        assert_eq!(
            dict.string("Label").as_deref(),
            Some("io.github.alberba.test")
        );
        assert_eq!(
            dict.string_array("ProgramArguments"),
            Some(vec!["/bin/sleep".to_owned(), "5".to_owned()])
        );
        assert_eq!(dict.bool("RunAtLoad"), Some(true));
        assert_eq!(dict.bool("Disabled"), Some(false));
    }

    #[test]
    fn rejects_garbage_and_non_dictionaries() {
        assert!(parse(&[]).is_none());
        assert!(parse(b"not a plist").is_none());
        assert!(parse(b"<plist version=\"1.0\"><array/></plist>").is_none());
    }
}
