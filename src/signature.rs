//! Who signed a piece of code on disk, read with the Security framework.
//!
//! [`classify`] reads the static code signature of an app bundle or an
//! executable without running it. [`SignatureCache`] remembers the answer for
//! each path, so a caller that keeps seeing the same apps pays for a
//! signature only once.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::iter;
use std::path::{Path, PathBuf};
use std::ptr;

use crate::disk::{self, BUNDLE_FOLDERS, BUNDLE_ROOTS, DECLARATIONS};
use crate::{plist, texts};

/// Who signed the code at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    /// Apple's own software: platform binaries, Apple apps, and Apple's App
    /// Store apps.
    Apple,
    /// A developer with an Apple-issued signing certificate (Developer ID or
    /// a development certificate).
    DeveloperId {
        /// Signer name from the certificate, without the team suffix.
        name: String,
        /// Apple team identifier, for example `KL8N8XSYF4`.
        team: String,
    },
    /// Distributed through the Mac or iOS App Store by another developer.
    AppStore {
        /// Developer name when the certificate carries one.
        name: Option<String>,
        /// Apple team identifier of the developer.
        team: String,
    },
    /// Signed ad hoc, without a certificate (a local build).
    AdHoc,
    /// Not signed, or not signed by an Apple-issued certificate.
    Unsigned,
}

impl Signature {
    /// Whether Apple signed the code.
    pub fn is_apple(&self) -> bool {
        matches!(self, Signature::Apple)
    }

    /// Human-readable signer shown in the information sheet.
    pub fn describe(&self) -> String {
        match self {
            Signature::Apple => "Apple".to_owned(),
            Signature::DeveloperId { name, team } if name.is_empty() => {
                texts::signed_team("Developer ID", team)
            }
            Signature::DeveloperId { name, team } => texts::signed_by("Developer ID", name, team),
            Signature::AppStore { name, team } => match name {
                Some(name) if !name.is_empty() => texts::signed_by("App Store", name, team),
                _ => texts::signed_team("App Store", team),
            },
            Signature::AdHoc => texts::AD_HOC.to_string(),
            Signature::Unsigned => texts::UNSIGNED.to_string(),
        }
    }
}

/// Answers [`classify`] once per path.
#[derive(Default)]
pub struct SignatureCache {
    entries: HashMap<String, Option<Signature>>,
}

impl SignatureCache {
    /// The signature of `path`, reading it only the first time;
    /// `None` as in [`classify`].
    pub fn get(&mut self, path: &str) -> Option<&Signature> {
        if !self.entries.contains_key(path) {
            let signature = classify(path);
            self.entries.insert(path.to_owned(), signature);
        }
        self.entries.get(path)?.as_ref()
    }

    /// Forgets the answers for paths `keep` rejects.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.entries.retain(|path, _| keep(path));
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, path: &str, signature: impl Into<Option<Signature>>) {
        self.entries.insert(path.to_owned(), signature.into());
    }
}

/// Reads the code signature of `path`, an app bundle or an executable. `None`
/// when that would read, also through a link of its bundle, a place that
/// [`disk::may_read`] does not clear: nothing is known of it then, not even
/// that it is unsigned.
pub fn classify(path: &str) -> Option<Signature> {
    classify_with(path, &disk::may_read)
}

fn classify_with(path: &str, may_read: &dyn Fn(&str) -> bool) -> Option<Signature> {
    // An empty path is no place to guard.
    if !path.is_empty() {
        may_read(path).then_some(())?;
        Parts { may_read }.judge(Path::new(path))?;
    }
    Some(read(path))
}

const EXECUTABLE_KEYS: [&str; 3] = [
    "CFBundleExecutable-macos",
    "CFBundleExecutable",
    "NSExecutable",
];

/// Judges the files of a bundle that the Security framework opens to answer
/// [`read`], which follows links out of it. Apple does not document them: they
/// were seen by watching the calls made for invented bundles of each shape.
/// What it only opens to check the resources is left out, as we never ask.
///
/// Each step gives `None` for a link that may not be followed. Links are
/// looked at without following them, and nothing beyond one before it is
/// cleared.
struct Parts<'a> {
    may_read: &'a dyn Fn(&str) -> bool,
}

impl Parts<'_> {
    fn judge(&self, path: &Path) -> Option<()> {
        let bundle = bundle_of(path)?;
        let own_name = bundle.file_stem().and_then(|name| name.to_str());
        for inner in BUNDLE_ROOTS {
            let Some(root) = self.reach(bundle, inner)? else {
                continue;
            };
            let mut folders = Vec::new();
            for folder in BUNDLE_FOLDERS {
                folders.extend(self.reach(&root, folder)?);
            }
            let mut names: Vec<String> = own_name.map(str::to_owned).into_iter().collect();
            for folder in &folders {
                self.judge_loose_files(folder)?;
                for declaration in DECLARATIONS {
                    if let Some(declaration) = self.reach(folder, declaration)? {
                        // One we cannot read could name anything.
                        #[expect(clippy::disallowed_methods, reason = "`reach` cleared it")]
                        let declared = plist::read(&declaration)?;
                        names.extend(
                            EXECUTABLE_KEYS
                                .iter()
                                .filter_map(|key| declared.string(key)),
                        );
                    }
                }
            }
            for folder in &folders {
                let programs = self.reach(folder, "MacOS")?;
                for folder in iter::once(folder).chain(&programs) {
                    for name in &names {
                        self.judge_executable(folder, name)?;
                    }
                }
            }
        }
        Some(())
    }

    /// The signature of code that cannot hold it, and the notarization ticket.
    fn judge_loose_files(&self, folder: &Path) -> Option<()> {
        self.reach(folder, "CodeResources")?;
        if let Some(loose) = self.reach(folder, "_CodeSignature")? {
            // Its files can be opened by name also when it cannot be listed.
            #[expect(clippy::disallowed_methods, reason = "`reach` cleared it")]
            for file in std::fs::read_dir(loose).ok()? {
                self.step(&file.ok()?.path())?;
            }
        }
        Some(())
    }

    fn judge_executable(&self, folder: &Path, name: &str) -> Option<()> {
        let executable = folder.join(name);
        // A declared name can be a path that leaves the bundle without a link.
        if name.contains('/') {
            return (self.may_read)(executable.to_str()?).then_some(());
        }
        self.step(&executable).map(|_| ())
    }

    /// `inside` in `folder`, or `Some(None)` if there is no such thing.
    fn reach(&self, folder: &Path, inside: &str) -> Option<Option<PathBuf>> {
        let mut at = folder.to_owned();
        for name in inside.split('/').filter(|name| !name.is_empty()) {
            at.push(name);
            if !self.step(&at)? {
                return Some(None);
            }
        }
        Some(Some(at))
    }

    /// Whether there is something at `path`, whose folder was cleared.
    fn step(&self, path: &Path) -> Option<bool> {
        #[expect(
            clippy::disallowed_methods,
            reason = "its folder is cleared, and the link not followed"
        )]
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return Some(false);
        };
        let cleared = !metadata.is_symlink() || (self.may_read)(path.to_str()?);
        cleared.then_some(true)
    }
}

/// The folder that Core Foundation takes for the bundle of `path`: itself or,
/// for a file, the one that would have it as its executable.
#[expect(clippy::disallowed_methods, reason = "`classify_with` cleared it")]
fn bundle_of(path: &Path) -> Option<&Path> {
    if path.is_dir() {
        return Some(path);
    }
    let folder = path.parent()?;
    if folder.ends_with("MacOS") {
        // `Contents` or, in the old layout, `Support Files/Executables`.
        let mut contents = folder.parent()?;
        if contents.ends_with("Executables") {
            contents = contents.parent()?;
        }
        return Some(contents.parent().unwrap_or(folder));
    }
    Some(folder)
}

#[expect(clippy::disallowed_methods, reason = "`classify_with` cleared it")]
fn read(path: &str) -> Signature {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Signature::Unsigned;
    }
    let bytes = path.as_bytes();
    let is_directory = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir());
    // SAFETY: `bytes` is valid for `bytes.len()` bytes, and a null allocator
    // asks for the default one.
    let url = unsafe {
        CFURLCreateFromFileSystemRepresentation(
            ptr::null(),
            bytes.as_ptr(),
            bytes.len() as CFIndex,
            u8::from(is_directory),
        )
    };
    if url.is_null() {
        return Signature::Unsigned;
    }
    let url = Cf(url);
    let mut code: SecStaticCodeRef = ptr::null();
    // SAFETY: `url` is a file URL and `code` is an out-pointer.
    let status = unsafe { SecStaticCodeCreateWithPath(url.0, 0, &mut code) };
    if status != ERR_SEC_SUCCESS || code.is_null() {
        return Signature::Unsigned;
    }
    let code = Cf(code);
    // SAFETY: `code` is a static code object that `Cf` keeps alive.
    classify_code(code.0)
}

fn classify_code(code: SecStaticCodeRef) -> Signature {
    let mut info: CFDictionaryRef = ptr::null();
    // SAFETY: `code` is a valid static code object and `info` an out-pointer.
    let status = unsafe { SecCodeCopySigningInformation(code, SIGNING_INFORMATION, &mut info) };
    if status != ERR_SEC_SUCCESS || info.is_null() {
        return Signature::Unsigned;
    }
    let info = Cf(info);

    // The signing identifier is always present for signed code and absent for
    // unsigned code.
    // SAFETY: `kSecCodeInfoIdentifier` is an exported CFString key.
    let identifier_key = unsafe { kSecCodeInfoIdentifier };
    let identifier = dictionary_string(info.0, identifier_key);
    let Some(identifier) = identifier.filter(|identifier| !identifier.is_empty()) else {
        return Signature::Unsigned;
    };

    // SAFETY: `info` is a CFDictionary returned by the call above.
    let flags = unsafe {
        let value = CFDictionaryGetValue(info.0, kSecCodeInfoFlags);
        if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
            0
        } else {
            let mut flags: i64 = 0;
            let read = CFNumberGetValue(
                value,
                K_CF_NUMBER_LONG_LONG_TYPE,
                (&raw mut flags).cast::<c_void>(),
            );
            if read != 0 { flags } else { 0 }
        }
    };
    if flags & K_SEC_CODE_SIGNATURE_ADHOC != 0 {
        return Signature::AdHoc;
    }

    // Everything else must chain to an Apple root to be an identified
    // signer; a locally trusted or self-signed certificate is not. The basic
    // flags skip hashing the executable and sealed resources, and the network
    // flag skips revocation lookups: the signer does not depend on them, and
    // reading an app should stay cheap. Once is enough; Apple's own code is
    // told apart from the signing information below.
    let apple_rooted = requirement(c"anchor apple generic").is_some_and(|requirement| {
        let requirement = Cf(requirement);
        // SAFETY: both objects are valid Security framework references.
        unsafe {
            SecStaticCodeCheckValidity(code, BASIC_VALIDATE_ONLY | NO_NETWORK_ACCESS, requirement.0)
                == ERR_SEC_SUCCESS
        }
    });
    if !apple_rooted {
        return Signature::Unsigned;
    }

    // SAFETY: `kSecCodeInfoTeamIdentifier` is an exported CFString key.
    let team_key = unsafe { kSecCodeInfoTeamIdentifier };
    let leaf = leaf_summary(info.0);
    let team = dictionary_string(info.0, team_key).unwrap_or_default();
    classify_certificate(leaf.as_deref(), &team, &identifier)
}

/// Classifies code whose signature chains to an Apple root, from its leaf
/// certificate summary, team identifier and signing identifier.
fn classify_certificate(leaf: Option<&str>, team: &str, identifier: &str) -> Signature {
    let leaf = leaf.unwrap_or_default();
    if leaf == "macOS Software Signing" || leaf == "Software Signing" {
        return Signature::Apple;
    }
    let app_store = leaf == "Apple Mac OS Application Signing"
        || leaf == "Apple iPhone OS Application Signing"
        || leaf.starts_with("Apple Distribution: ");
    if app_store {
        if is_apple_app_store_team(team) || identifier.starts_with("com.apple.") {
            return Signature::Apple;
        }
        let name = leaf
            .strip_prefix("Apple Distribution: ")
            .map(|rest| strip_team(rest, team));
        return Signature::AppStore {
            name,
            team: team.to_owned(),
        };
    }
    let name = if leaf.starts_with("Developer ID ")
        || leaf.starts_with("Apple Development: ")
        || leaf.starts_with("Mac Developer: ")
        || leaf.starts_with("3rd Party Mac Developer ")
    {
        let rest = leaf.split_once(": ").map_or(leaf, |(_, rest)| rest);
        strip_team(rest, team)
    } else if team.is_empty() {
        return Signature::Unsigned;
    } else {
        leaf.to_owned()
    };
    Signature::DeveloperId {
        name,
        team: team.to_owned(),
    }
}

/// Apple's team identifiers for its own App Store apps (Xcode, Pages…).
fn is_apple_app_store_team(team: &str) -> bool {
    matches!(
        team,
        "K36BKF7T3D" | "74J34U3R6X" | "59GAB85EFG" | "APPLECOMPUTER"
    )
}

/// Removes the trailing ` (TEAM)` that Apple puts in certificate names.
fn strip_team(name: &str, team: &str) -> String {
    if team.is_empty() {
        return name.to_owned();
    }
    let suffix = format!(" ({team})");
    name.strip_suffix(&suffix).unwrap_or(name).to_owned()
}

/// A retained Core Foundation object released on drop.
struct Cf(*const c_void);

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: every `Cf` wraps a +1 reference from Create, Copy or
            // Retain.
            unsafe { CFRelease(self.0) }
        }
    }
}

/// A security requirement compiled from a requirement string.
fn requirement(text: &CStr) -> Option<SecRequirementRef> {
    // SAFETY: `text` is a NUL-terminated C string.
    let string = unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), UTF8) };
    if string.is_null() {
        return None;
    }
    let string = Cf(string);
    let mut requirement: SecRequirementRef = ptr::null();
    // SAFETY: `string` is a CFString and `requirement` an out-pointer.
    let status = unsafe { SecRequirementCreateWithString(string.0, 0, &mut requirement) };
    (status == ERR_SEC_SUCCESS && !requirement.is_null()).then_some(requirement)
}

/// Reads a CFString value from a signing-information dictionary.
fn dictionary_string(info: CFDictionaryRef, key: CFStringRef) -> Option<String> {
    // SAFETY: `info` is a CFDictionary and `key` one of its CFString keys.
    let value = unsafe { CFDictionaryGetValue(info, key) };
    // SAFETY: both type IDs are plain Security/CoreFoundation calls.
    let is_string =
        !value.is_null() && unsafe { CFGetTypeID(value) } == unsafe { CFStringGetTypeID() };
    if !is_string {
        return None;
    }
    // SAFETY: the type check above confirmed `value` is a CFString.
    cf_string(value)
}

/// The certificate summary of the leaf certificate in a signing-information
/// dictionary, if the code carries a certificate chain.
fn leaf_summary(info: CFDictionaryRef) -> Option<String> {
    // SAFETY: `info` is a CFDictionary and the key is a CFString key.
    let certificates = unsafe { CFDictionaryGetValue(info, kSecCodeInfoCertificates) };
    // SAFETY: both type IDs are plain CoreFoundation calls.
    let is_array = !certificates.is_null()
        && unsafe { CFGetTypeID(certificates) } == unsafe { CFArrayGetTypeID() };
    // SAFETY: the type check above confirmed `certificates` is a CFArray.
    if !is_array || unsafe { CFArrayGetCount(certificates) } <= 0 {
        return None;
    }
    // SAFETY: the type check above confirmed a non-empty CFArray.
    let certificate = unsafe { CFArrayGetValueAtIndex(certificates, 0) };
    if certificate.is_null() {
        return None;
    }
    // SAFETY: array elements of `kSecCodeInfoCertificates` are certificates.
    let summary = unsafe { SecCertificateCopySubjectSummary(certificate) };
    if summary.is_null() {
        return None;
    }
    let summary = Cf(summary);
    // SAFETY: `SecCertificateCopySubjectSummary` returns a CFString.
    cf_string(summary.0)
}

fn cf_string(string: CFStringRef) -> Option<String> {
    // SAFETY: `string` is a CFString.
    let max = unsafe { CFStringGetMaximumSizeForEncoding(CFStringGetLength(string), UTF8) };
    if max < 0 {
        return None;
    }
    let mut buffer = vec![0u8; usize::try_from(max).ok()?.checked_add(1)?];
    // SAFETY: `buffer` has room for `max + 1` bytes, including the terminator.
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
    // SAFETY: `CFStringGetCString` wrote a NUL-terminated C string.
    let text = unsafe { CStr::from_ptr(buffer.as_ptr().cast::<c_char>()) };
    Some(text.to_string_lossy().into_owned())
}

type CFIndex = isize;
type CFURLRef = *const c_void;
type CFStringRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFNumberRef = *const c_void;
type CFArrayRef = *const c_void;
type CFTypeRef = *const c_void;
type SecStaticCodeRef = *const c_void;
type SecRequirementRef = *const c_void;
type SecCertificateRef = *const c_void;
type SecCSFlags = u32;
type OSStatus = i32;

const ERR_SEC_SUCCESS: OSStatus = 0;
const UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_LONG_LONG_TYPE: CFIndex = 11;
/// `kSecCSDoNotValidateExecutable | kSecCSDoNotValidateResources`.
const BASIC_VALIDATE_ONLY: SecCSFlags = (1 << 1) | (1 << 2);
/// `kSecCSNoNetworkAccess`: skips revocation lookups.
const NO_NETWORK_ACCESS: SecCSFlags = 1 << 29;
/// `kSecCSSigningInformation`.
const SIGNING_INFORMATION: SecCSFlags = 1 << 1;
/// `kSecCodeSignatureAdhoc`.
const K_SEC_CODE_SIGNATURE_ADHOC: i64 = 0x0002;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecStaticCodeCreateWithPath(
        path: CFURLRef,
        flags: SecCSFlags,
        static_code: *mut SecStaticCodeRef,
    ) -> OSStatus;
    fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: SecCSFlags,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;
    fn SecStaticCodeCheckValidity(
        static_code: SecStaticCodeRef,
        flags: SecCSFlags,
        requirement: SecRequirementRef,
    ) -> OSStatus;
    fn SecRequirementCreateWithString(
        text: CFStringRef,
        flags: SecCSFlags,
        requirement: *mut SecRequirementRef,
    ) -> OSStatus;
    fn SecCertificateCopySubjectSummary(certificate: SecCertificateRef) -> CFStringRef;

    static kSecCodeInfoCertificates: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: CFTypeRef,
        buffer: *const u8,
        buf_len: CFIndex,
        is_directory: u8,
    ) -> CFURLRef;
    fn CFStringCreateWithCString(
        allocator: CFTypeRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> u8;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
    fn CFNumberGetValue(number: CFNumberRef, the_type: CFIndex, value_ptr: *mut c_void) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFRelease(cf: CFTypeRef);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::test_folder::TestFolder;

    #[test]
    fn apple_binaries_are_apple() {
        assert_eq!(classify("/bin/ls"), Some(Signature::Apple));
    }

    #[test]
    fn missing_and_plain_files_are_unsigned() {
        assert_eq!(
            classify("/nonexistent/monirust-test"),
            Some(Signature::Unsigned)
        );
        assert_eq!(classify(""), Some(Signature::Unsigned));
        let folder = TestFolder::new();
        let path = folder.join("unsigned.txt");
        std::fs::write(&path, b"not code").expect("write temp file");
        let signature = classify(path.to_str().expect("utf-8 path"));
        assert_eq!(signature, Some(Signature::Unsigned));
    }

    #[test]
    fn local_test_binary_is_not_signed_by_apple() {
        let path = std::env::current_exe().expect("test executable");
        let signature = classify(path.to_str().expect("utf-8 path")).expect("read");
        assert!(!signature.is_apple());
        assert!(!matches!(
            signature,
            Signature::DeveloperId { .. } | Signature::AppStore { .. }
        ));
        if cfg!(target_arch = "aarch64") {
            // The linker signs arm64 builds ad hoc.
            assert_eq!(signature, Signature::AdHoc);
        }
    }

    /// An invented app in a temporary folder, beside a folder that may not be
    /// read.
    struct Bundle {
        root: TestFolder,
    }

    impl Bundle {
        fn new() -> Self {
            let bundle = Bundle {
                root: TestFolder::new(),
            };
            for folder in [
                "App.app/Contents/MacOS",
                "App.app/Contents/_CodeSignature",
                "guarded",
            ] {
                fs::create_dir_all(bundle.root.join(folder)).unwrap();
            }
            bundle.declare("App.app/Contents/Info.plist", "CFBundleExecutable", "Tool");
            fs::copy("/bin/ls", bundle.at("Contents/MacOS/Tool")).unwrap();
            bundle
        }

        fn at(&self, inside: &str) -> PathBuf {
            self.root.join("App.app").join(inside)
        }

        fn declare(&self, file: &str, key: &str, executable: &str) {
            let text = format!(
                "<plist version=\"1.0\"><dict><key>{key}</key><string>{executable}</string></dict></plist>"
            );
            fs::write(self.root.join(file), text).unwrap();
        }

        /// Puts a link to the guarded folder at `inside`, in place of what is
        /// there.
        fn link_out(&self, inside: &str) {
            let link = self.at(inside);
            let _ = fs::remove_file(&link);
            let _ = fs::remove_dir_all(&link);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(self.root.join("guarded/thing"), link).unwrap();
        }

        /// The signature read at `inside`, following no link to the guarded
        /// folder.
        fn classify(&self, inside: &str) -> Option<Signature> {
            let guarded = self.root.join("guarded");
            let may_read = |path: &str| {
                let target = fs::read_link(path).unwrap_or_else(|_| path.into());
                !target.starts_with(&guarded) && !path.contains("..")
            };
            let path = self.at(inside);
            classify_with(path.to_str().unwrap().trim_end_matches('/'), &may_read)
        }
    }

    #[test]
    fn a_link_out_of_the_bundle_leaves_it_unread() {
        for part in [
            "Contents",
            "Contents/Info.plist",
            "Contents/Info-macos.plist",
            "Contents/MacOS",
            "Contents/MacOS/Tool",
            "Contents/MacOS/App",
            "Contents/Tool",
            "Tool",
            "Contents/CodeResources",
            "Contents/_CodeSignature",
            "Contents/_CodeSignature/CodeDirectory",
            "Resources",
            "Support Files",
            "Support Files/Info.plist",
            "Support Files/Executables",
            "Versions/Current",
            "WrappedBundle",
        ] {
            let bundle = Bundle::new();
            assert_eq!(bundle.classify(""), Some(Signature::Apple), "{part}");
            bundle.link_out(part);
            assert_eq!(bundle.classify(""), None, "{part}");
        }
    }

    #[test]
    fn a_loose_signature_that_cannot_be_listed_leaves_it_unread() {
        use std::os::unix::fs::PermissionsExt;
        let bundle = Bundle::new();
        bundle.link_out("Contents/_CodeSignature/CodeDirectory");
        let loose = bundle.at("Contents/_CodeSignature");
        let set_mode = |mode| {
            fs::set_permissions(&loose, fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o311);
        let signature = bundle.classify("");
        // So that the folder can be removed.
        set_mode(0o755);
        assert_eq!(signature, None);
    }

    #[test]
    fn an_executable_is_read_with_its_bundle() {
        let bundle = Bundle::new();
        assert_eq!(
            bundle.classify("Contents/MacOS/Tool"),
            Some(Signature::Apple)
        );
        fs::copy("/bin/ls", bundle.at("Contents/helper")).unwrap();
        bundle.link_out("Contents/Info.plist");
        assert_eq!(bundle.classify("Contents/MacOS/Tool"), None);
        assert_eq!(bundle.classify("Contents/helper"), None);
    }

    #[test]
    fn an_executable_in_the_old_layout_is_read_with_its_bundle() {
        let bundle = Bundle::new();
        let program = "Support Files/Executables/MacOS/Tool";
        fs::create_dir_all(bundle.at("Support Files/Executables/MacOS")).unwrap();
        fs::copy("/bin/ls", bundle.at(program)).unwrap();
        assert_eq!(bundle.classify(program), Some(Signature::Apple));
        bundle.link_out("Contents");
        assert_eq!(bundle.classify(program), None);
    }

    #[test]
    fn a_declared_executable_cannot_leave_the_bundle() {
        let bundle = Bundle::new();
        let declaration = "App.app/Contents/Info.plist";
        for key in EXECUTABLE_KEYS {
            bundle.declare(declaration, key, "../../../guarded/thing");
            assert_eq!(bundle.classify(""), None, "{key}");
        }
        fs::write(bundle.root.join(declaration), "not a declaration").unwrap();
        assert_eq!(bundle.classify(""), None, "could name anything");
    }

    #[test]
    fn links_that_may_be_followed_or_are_not_leave_it_read() {
        let bundle = Bundle::new();
        // The signature does not open these.
        bundle.link_out("Contents/Resources");
        bundle.link_out("Contents/Frameworks/Part.framework");
        bundle.link_out("Contents/MacOS/other");
        fs::rename(bundle.at("Contents/MacOS/Tool"), bundle.root.join("tool")).unwrap();
        symlink(bundle.root.join("tool"), bundle.at("Contents/MacOS/Tool")).unwrap();
        assert_eq!(bundle.classify(""), Some(Signature::Apple));
    }

    #[test]
    fn frameworks_on_another_volume_of_macos_are_read() {
        let webkit = "/System/Library/Frameworks/WebKit.framework";
        assert!(classify(webkit).is_some());
    }

    #[test]
    fn says_nothing_of_what_may_not_be_read() {
        use crate::test_support::{REFUSED_APP, Scratch};
        assert_eq!(read(REFUSED_APP), Signature::Apple, "it is there");
        let root = Scratch::new();
        std::os::unix::fs::symlink(REFUSED_APP, root.path("Link.app")).unwrap();
        let mut cache = SignatureCache::default();
        for path in [REFUSED_APP, &root.path("Link.app")] {
            assert_eq!(classify(path), None);
            assert_eq!(cache.get(path), None);
            assert_eq!(cache.get(path), None);
        }
        assert_eq!(cache.len(), 2, "looked into only once");
        let app = "/System/Cryptexes/App/System/Applications/Safari.app";
        assert_eq!(classify(app), Some(Signature::Apple));
    }

    #[test]
    fn cache_reads_each_path_once() {
        let mut cache = SignatureCache::default();
        assert_eq!(cache.get("/bin/ls"), Some(&Signature::Apple));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("/bin/ls"), Some(&Signature::Apple));
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get("/nonexistent/monirust-test"),
            Some(&Signature::Unsigned)
        );
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn cache_retain_forgets_unused_paths() {
        let mut cache = SignatureCache::default();
        assert_eq!(cache.get("/bin/ls"), Some(&Signature::Apple));
        cache.get("/nonexistent/monirust-test");
        assert_eq!(cache.len(), 2);
        cache.retain(|path| path == "/bin/ls");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("/bin/ls"), Some(&Signature::Apple));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn classifies_developer_id_names_and_teams() {
        assert_eq!(
            classify_certificate(
                Some("Developer ID Application: Brave Software, Inc. (KL8N8XSYF4)"),
                "KL8N8XSYF4",
                "com.brave.Browser"
            ),
            Signature::DeveloperId {
                name: "Brave Software, Inc.".to_owned(),
                team: "KL8N8XSYF4".to_owned(),
            }
        );
        assert_eq!(
            classify_certificate(
                Some("Developer ID Application: Orbital Labs, LLC (U.S.) (HUAQ24HBR6)"),
                "HUAQ24HBR6",
                "dev.orbital.app"
            ),
            Signature::DeveloperId {
                name: "Orbital Labs, LLC (U.S.)".to_owned(),
                team: "HUAQ24HBR6".to_owned(),
            }
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Development: Albert (ABCDE12345)"),
                "ABCDE12345",
                "dev.albert.app"
            ),
            Signature::DeveloperId {
                name: "Albert".to_owned(),
                team: "ABCDE12345".to_owned(),
            }
        );
    }

    #[test]
    fn describes_signers_for_the_info_sheet() {
        assert_eq!(Signature::Apple.describe(), "Apple");
        assert_eq!(
            Signature::DeveloperId {
                name: "Brave Software, Inc.".to_owned(),
                team: "KL8N8XSYF4".to_owned(),
            }
            .describe(),
            "Developer ID: Brave Software, Inc. (Team KL8N8XSYF4)"
        );
        assert_eq!(
            Signature::AppStore {
                name: Some("FABRICA NACIONAL".to_owned()),
                team: "S4KN4A57KH".to_owned(),
            }
            .describe(),
            "App Store: FABRICA NACIONAL (Team S4KN4A57KH)"
        );
        assert_eq!(
            Signature::AppStore {
                name: None,
                team: "UBF8T346G9".to_owned(),
            }
            .describe(),
            "App Store (Team UBF8T346G9)"
        );
        assert_eq!(Signature::AdHoc.describe(), "Ad hoc");
        assert_eq!(Signature::Unsigned.describe(), "Unsigned");
    }

    #[test]
    fn classifies_app_store_apps_and_apple_teams() {
        assert_eq!(
            classify_certificate(Some("macOS Software Signing"), "", "com.apple.ls"),
            Signature::Apple
        );
        assert_eq!(
            classify_certificate(Some("Software Signing"), "", "com.apple.ls"),
            Signature::Apple
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Mac OS Application Signing"),
                "UBF8T346G9",
                "com.microsoft.Excel"
            ),
            Signature::AppStore {
                name: None,
                team: "UBF8T346G9".to_owned(),
            }
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Mac OS Application Signing"),
                "59GAB85EFG",
                "com.apple.dt.Xcode"
            ),
            Signature::Apple
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Mac OS Application Signing"),
                "APPLECOMPUTER",
                "com.apple.something"
            ),
            Signature::Apple
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Mac OS Application Signing"),
                "UNKNOWNTEAM",
                "com.apple.reservedByApple"
            ),
            Signature::Apple
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Distribution: FABRICA NACIONAL DE MONEDA Y TIMBRE (S4KN4A57KH)"),
                "S4KN4A57KH",
                "es.gob.fnmt.cert.certrerquest"
            ),
            Signature::AppStore {
                name: Some("FABRICA NACIONAL DE MONEDA Y TIMBRE".to_owned()),
                team: "S4KN4A57KH".to_owned(),
            }
        );
        assert_eq!(
            classify_certificate(
                Some("Apple Distribution: Apple Inc. (K36BKF7T3D)"),
                "K36BKF7T3D",
                "com.apple.dt.Xcode"
            ),
            Signature::Apple
        );
    }
}
