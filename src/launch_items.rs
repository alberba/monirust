//! Launch agents and daemons defined by property lists, plus the rules for
//! flagging their programs and deciding which ones may be changed.

use std::collections::BTreeMap;
use std::fs::ReadDir;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::disk;
use crate::lang::Text;
use crate::signature::Signature;
use crate::texts;
use crate::unknown::{self, Reason as UnknownReason};

/// Where a launch item's property list lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// `~/Library/LaunchAgents`: the current user's agents, the only items
    /// that can be disabled or enabled.
    UserAgent,
    /// `/Library/LaunchAgents`: machine-wide agents.
    LocalAgent,
    /// `/Library/LaunchDaemons`: machine-wide daemons.
    LocalDaemon,
    /// `/System/Library/LaunchAgents`: Apple's agents.
    SystemAgent,
    /// `/System/Library/LaunchDaemons`: Apple's daemons.
    SystemDaemon,
}

impl Scope {
    pub const ALL: [Scope; 5] = [
        Scope::UserAgent,
        Scope::LocalAgent,
        Scope::LocalDaemon,
        Scope::SystemAgent,
        Scope::SystemDaemon,
    ];

    /// Stable identifier used by the command line's JSON output.
    pub fn id(self) -> &'static str {
        match self {
            Scope::UserAgent => "user_agent",
            Scope::LocalAgent => "local_agent",
            Scope::LocalDaemon => "local_daemon",
            Scope::SystemAgent => "system_agent",
            Scope::SystemDaemon => "system_daemon",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Scope::UserAgent => "user launch agent",
            Scope::LocalAgent => "local launch agent (machine-wide)",
            Scope::LocalDaemon => "local launch daemon (machine-wide)",
            Scope::SystemAgent => "system launch agent (Apple)",
            Scope::SystemDaemon => "system launch daemon (Apple)",
        }
    }

    pub fn directory(self, home: &str) -> String {
        match self {
            Scope::UserAgent => {
                let home = home.trim_end_matches('/');
                if home.is_empty() {
                    String::new()
                } else {
                    format!("{home}/Library/LaunchAgents")
                }
            }
            Scope::LocalAgent => "/Library/LaunchAgents".to_owned(),
            Scope::LocalDaemon => "/Library/LaunchDaemons".to_owned(),
            Scope::SystemAgent => "/System/Library/LaunchAgents".to_owned(),
            Scope::SystemDaemon => "/System/Library/LaunchDaemons".to_owned(),
        }
    }

    pub fn is_user_agent(self) -> bool {
        self == Scope::UserAgent
    }

    /// Apple's own launch items under `/System/Library`.
    pub fn is_apple(self) -> bool {
        matches!(self, Scope::SystemAgent | Scope::SystemDaemon)
    }

    /// Non-Apple items in `/Library`, shared by every user.
    pub fn is_machine_wide(self) -> bool {
        matches!(self, Scope::LocalAgent | Scope::LocalDaemon)
    }

    /// Whether the item belongs to the GUI domain (`gui/<uid>`), as opposed to
    /// the system domain.
    pub fn is_gui(self) -> bool {
        matches!(
            self,
            Scope::UserAgent | Scope::LocalAgent | Scope::SystemAgent
        )
    }
}

/// One launch agent or daemon defined by a property list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchItem {
    pub label: String,
    pub plist: String,
    pub scope: Scope,
    pub program: Option<String>,
    pub arguments: Vec<String>,
    pub disabled_in_plist: bool,
    /// Tells whether the file has changed since it was read.
    pub digest: u64,
}

/// Parses one launchd property list. Returns `None` when the data is not a
/// dictionary with a non-empty string `Label`.
pub fn parse_plist(plist: &str, scope: Scope, data: &[u8]) -> Option<LaunchItem> {
    let dict = crate::plist::parse(data)?;
    let label = dict.string("Label").filter(|label| !label.is_empty())?;
    let arguments = dict.string_array("ProgramArguments").unwrap_or_default();
    let program = dict
        .string("Program")
        .filter(|program| !program.is_empty())
        .or_else(|| arguments.first().cloned());
    let disabled_in_plist = dict.bool("Disabled").unwrap_or(false);
    Some(LaunchItem {
        label,
        plist: plist.to_owned(),
        scope,
        program,
        arguments,
        disabled_in_plist,
        digest: digest(data),
    })
}

fn digest(data: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

/// Finds the scope of a property list path, when it is in one of the known
/// launch item directories.
pub fn scope_for_plist(plist: &str, home: &str) -> Option<Scope> {
    for scope in Scope::ALL {
        let dir = scope.directory(home);
        if dir.is_empty() {
            continue;
        }
        let prefix = format!("{dir}/");
        if let Some(name) = plist.strip_prefix(&prefix)
            && !name.is_empty()
            && !name.contains('/')
            && name.ends_with(".plist")
        {
            return Some(scope);
        }
    }
    None
}

/// Reads every `.plist` in the directories of `scopes`, sorted by scope,
/// label and path.
pub fn discover_in(home: &str, scopes: &[Scope]) -> Vec<LaunchItem> {
    let mut items = Vec::new();
    for &scope in scopes {
        let dir = scope.directory(home);
        if dir.is_empty() {
            continue;
        }
        let mut paths = if scope != Scope::UserAgent {
            machine_plists_in(&dir)
        } else if may_read_user_agents(home) {
            #[expect(clippy::disallowed_methods, reason = "cleared by the condition")]
            let entries = std::fs::read_dir(&dir);
            plists_in(entries, false)
        } else {
            Vec::new()
        };
        paths.sort();
        for path in paths {
            let Some(path_text) = path.to_str() else {
                continue;
            };
            #[expect(clippy::disallowed_methods, reason = "`plists_in` cleared the links")]
            let Ok(data) = std::fs::read(&path) else {
                continue;
            };
            if let Some(item) = parse_plist(path_text, scope, &data) {
                items.push(item);
            }
        }
    }
    items.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.plist.cmp(&b.plist))
    });
    items
}

/// The property lists among the `entries` of a folder. In the user's folder
/// links are not followed: one pointing elsewhere, for example at a `/Library`
/// plist, must not become a user agent anyone may change. Root-owned folders
/// follow them, since macOS ships Apple agents as links into its cryptexes; the
/// item keeps the link's path.
fn plists_in(entries: std::io::Result<ReadDir>, follow_links: bool) -> Vec<PathBuf> {
    let Ok(entries) = entries else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let path = entry.path();
            let is_plist = path
                .extension()
                .is_some_and(|extension| extension == "plist");
            is_plist
                && entry.file_type().is_ok_and(|kind| {
                    kind.is_file()
                        || (follow_links
                            && kind.is_symlink()
                            && disk::readable(&path).is_some_and(|path| path.is_file()))
                })
        })
        .map(|entry| entry.path())
        .collect()
}

/// The same in a root-owned folder, if it may be read.
fn machine_plists_in(folder: &str) -> Vec<PathBuf> {
    disk::readable(folder).map_or_else(Vec::new, |folder| plists_in(folder.read_dir(), true))
}

/// Whether the launch agents of the user whose home is `home` may be read. They
/// are in a folder macOS does not guard, although `Library` holds others it
/// does, so what counts is where the home and a link in its place lead. In a
/// home on another volume there is nothing that may be read.
pub(crate) fn may_read_user_agents(home: &str) -> bool {
    let Some(home) = disk::readable(home) else {
        return false;
    };
    let Ok(home) = home.canonicalize() else {
        // Nothing to read.
        return true;
    };
    let library = home.join("Library");
    for (folder, name, rest) in [
        (&home, "Library", "LaunchAgents"),
        (&library, "LaunchAgents", ""),
    ] {
        #[expect(
            clippy::disallowed_methods,
            reason = "its folder is cleared, and the link not followed"
        )]
        match std::fs::read_link(folder.join(name)) {
            Ok(target) => {
                return disk::resolve(folder, &target)
                    .is_some_and(|target| target.join(rest).to_str().is_some_and(disk::may_read));
            }
            // Not a link, or not there.
            Err(error) if matches!(error.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound) => {
            }
            // It could be one.
            Err(_) => return false,
        }
    }
    true
}

/// Reads every launch item in all known directories.
pub fn discover(home: &str) -> Vec<LaunchItem> {
    discover_in(home, &Scope::ALL)
}

/// Roots and directories that must never be treated as the user's own launch
/// agents: Apple's and machine-wide launch items, and their parent folders.
const PROTECTED_ROOTS: [&str; 6] = [
    "/System/Library",
    "/Library",
    "/System/Library/LaunchAgents",
    "/System/Library/LaunchDaemons",
    "/Library/LaunchAgents",
    "/Library/LaunchDaemons",
];

/// The protected root that contains `path` (assumed canonical), if any. A path
/// equal to a protected root counts as contained.
pub fn protected_root_containing(path: &Path) -> Option<&'static str> {
    PROTECTED_ROOTS
        .into_iter()
        .find(|root| path.starts_with(Path::new(root)))
}

/// Canonicalises `path`, resolving symlinks in the longest existing prefix and
/// keeping any missing trailing components. The caller clears it.
#[expect(clippy::disallowed_methods, reason = "for the caller to clear")]
pub fn canonical_path(path: &Path) -> Option<PathBuf> {
    let mut pending = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = current.canonicalize() {
            let mut result = canonical;
            for part in pending.iter().rev() {
                result.push(part);
            }
            return Some(result);
        }
        pending.push(current.file_name()?.to_os_string());
        current = current.parent()?;
    }
}

/// Whether `path` lies in one of the cryptexes macOS mounts for its own
/// components (Safari's agents, for example): those items are Apple's.
pub fn is_apple_cryptex(path: &str) -> bool {
    ["/System/Volumes/Preboot/Cryptexes/", "/System/Cryptexes/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// Whether `reported`, by launchd, is the property list `expected`, one that was
/// read, also under another name. One that may not be looked at is not.
pub fn same_plist_path(reported: &str, expected: &str) -> bool {
    #[expect(clippy::disallowed_methods, reason = "it was read, so it was cleared")]
    let Ok(real) = Path::new(expected).canonicalize() else {
        return false;
    };
    let reported = Path::new(reported);
    reported == Path::new(expected)
        || reported == real
        || disk::readable(reported)
            .and_then(|reported| reported.canonicalize().ok())
            .is_some_and(|reported| reported == real)
}

/// Why a launch item's program is flagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The property list names no program, or its program does not exist.
    MissingProgram,
    /// One of the rules shared with `unknown`.
    Unknown(UnknownReason),
}

impl Reason {
    /// Stable identifier used by the command line's JSON output.
    pub fn id(self) -> &'static str {
        match self {
            Reason::MissingProgram => "missing_program",
            Reason::Unknown(reason) => reason.id(),
        }
    }

    /// Written once for the command line, which is always in English, and
    /// the window.
    pub fn text(self) -> Text {
        match self {
            Reason::MissingProgram => texts::PROGRAM_MISSING,
            Reason::Unknown(UnknownReason::Unsigned) => texts::PROGRAM_UNSIGNED,
            Reason::Unknown(UnknownReason::AdHoc) => texts::PROGRAM_AD_HOC,
            Reason::Unknown(UnknownReason::SignatureNotChecked) => {
                texts::PROGRAM_SIGNATURE_NOT_CHECKED
            }
            Reason::Unknown(UnknownReason::TemporaryDirectory) => texts::PROGRAM_TEMPORARY,
            Reason::Unknown(UnknownReason::DownloadsDirectory) => texts::PROGRAM_DOWNLOADS,
            Reason::Unknown(UnknownReason::HiddenDirectory) => texts::PROGRAM_HIDDEN,
            Reason::Unknown(UnknownReason::OutsideAppOrSystem) => texts::PROGRAM_OUTSIDE,
        }
    }

    pub fn description(self) -> &'static str {
        self.text().en
    }
}

/// Reasons a launch item is marked, in a stable order. `program_exists` and
/// `signature` are ignored when there is no program path; without a `signature`
/// it could not be read.
pub fn classify_program(
    program: Option<&str>,
    program_exists: bool,
    signature: Option<&Signature>,
) -> Vec<Reason> {
    let Some(program) = program else {
        return vec![Reason::MissingProgram];
    };
    if !program_exists {
        return vec![Reason::MissingProgram];
    }
    signature
        .map_or_else(
            || unknown::unread_reasons(program),
            |signature| unknown::app_reasons(program, signature),
        )
        .into_iter()
        .map(Reason::Unknown)
        .collect()
}

/// Reasons a launch item is marked when its program is not looked at: those its
/// path alone gives.
pub fn classify_path(program: &str) -> Vec<Reason> {
    unknown::location_reasons(program)
        .into_iter()
        .map(Reason::Unknown)
        .collect()
}

/// The same for one that could not be looked at, although it should.
pub fn classify_unread(program: &str) -> Vec<Reason> {
    unknown::unread_reasons(program)
        .into_iter()
        .map(Reason::Unknown)
        .collect()
}

/// Why a launch item may not be disabled or enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `/Library/LaunchAgents` or `/Library/LaunchDaemons`: shared by every
    /// user on the machine.
    MachineWide,
    /// `/System/Library/...`: Apple's own launch items.
    Apple,
    /// The user's own, but its label is not a plain name, and `launchctl`
    /// could take it for another item: it reads `X/anything` as `X`.
    UnsafeLabel,
}

impl Refusal {
    pub fn id(self) -> &'static str {
        match self {
            Refusal::MachineWide => "machine_wide",
            Refusal::Apple => "apple",
            Refusal::UnsafeLabel => "unsafe_label",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Refusal::MachineWide => 3,
            Refusal::Apple => 4,
            Refusal::UnsafeLabel => 5,
        }
    }
}

/// Only the current user's launch agents may be changed.
pub fn refusal(scope: Scope) -> Option<Refusal> {
    if scope.is_apple() {
        Some(Refusal::Apple)
    } else if scope.is_machine_wide() {
        Some(Refusal::MachineWide)
    } else {
        None
    }
}

/// Whether `launchctl` takes `label` whole, as one component of the target
/// `gui/<uid>/<label>`.
fn is_plain_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.contains(|c: char| c == '/' || c.is_whitespace() || c.is_control())
}

/// Why `item` may not be changed, whatever others there are.
pub fn item_refusal(item: &LaunchItem) -> Option<Refusal> {
    refusal(item.scope).or_else(|| (!is_plain_label(&item.label)).then_some(Refusal::UnsafeLabel))
}

/// What `disable` or `enable` may do with a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution<'a> {
    Allowed(&'a LaunchItem),
    Refused(Refusal, &'a LaunchItem),
    NotFound,
}

/// Finds the item a label refers to. If the same label exists in several
/// places, a protected scope wins: Apple's item is refused before a
/// machine-wide one, even when a user agent uses the same label, because
/// `launchctl` acts on whatever job is loaded under the label. A user agent is
/// allowed only when the label exists nowhere else.
pub fn resolve<'a>(items: &'a [LaunchItem], label: &str) -> Resolution<'a> {
    let mut apple = None;
    let mut machine_wide = None;
    let mut user_agent = None;
    for item in items {
        if item.label != label {
            continue;
        }
        if apple.is_none() && item.scope.is_apple() {
            apple = Some(item);
        }
        if machine_wide.is_none() && item.scope.is_machine_wide() {
            machine_wide = Some(item);
        }
        if user_agent.is_none() && item.scope.is_user_agent() {
            user_agent = Some(item);
        }
    }
    if let Some(item) = apple {
        return Resolution::Refused(Refusal::Apple, item);
    }
    if let Some(item) = machine_wide {
        return Resolution::Refused(Refusal::MachineWide, item);
    }
    if let Some(item) = user_agent {
        return match item_refusal(item) {
            Some(refusal) => Resolution::Refused(refusal, item),
            None => Resolution::Allowed(item),
        };
    }
    Resolution::NotFound
}

/// Why the window offers no way to turn a listed item off or on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    Refused(Refusal),
    /// The user's own, but its label also names another item, and `launchctl`
    /// acts on labels.
    SharedLabel,
}

/// Whether [`resolve`] would not take `item` for its label among `items`,
/// which must cover every scope.
pub fn locked(items: &[LaunchItem], item: &LaunchItem) -> Option<Locked> {
    if let Some(refusal) = item_refusal(item) {
        return Some(Locked::Refused(refusal));
    }
    match resolve(items, &item.label) {
        Resolution::Allowed(found) if found.plist == item.plist => None,
        _ => Some(Locked::SharedLabel),
    }
}

/// Loaded services parsed from `launchctl print` or `launchctl print-disabled`:
/// label to running PID (`None` when loaded but not running).
pub fn parse_services(output: &str) -> BTreeMap<String, Option<i32>> {
    let mut services = BTreeMap::new();
    let mut inside = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if !inside {
            if trimmed == "services = {" {
                inside = true;
            }
            continue;
        }
        if trimmed == "}" {
            inside = false;
            continue;
        }
        let Some((prefix, label)) = line.rsplit_once('\t') else {
            continue;
        };
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        let pid = prefix
            .split_whitespace()
            .next()
            .and_then(|token| token.parse::<i32>().ok())
            .filter(|pid| *pid > 0);
        services.insert(label.to_owned(), pid);
    }
    services
}

/// Disabled overrides parsed from `launchctl print` or `launchctl
/// print-disabled`: label to whether it is disabled.
pub fn parse_disabled(output: &str) -> BTreeMap<String, bool> {
    let mut disabled = BTreeMap::new();
    let mut inside = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if !inside {
            if trimmed == "disabled services = {" {
                inside = true;
            }
            continue;
        }
        if trimmed == "}" {
            inside = false;
            continue;
        }
        let Some(rest) = trimmed.strip_prefix('"') else {
            continue;
        };
        let Some((label, state)) = rest.rsplit_once("\" => ") else {
            continue;
        };
        let value = match state.trim() {
            "disabled" => true,
            "enabled" => false,
            _ => continue,
        };
        disabled.insert(label.to_owned(), value);
    }
    disabled
}

/// The property list path from `launchctl print <domain>/<label>`, when the
/// job is backed by a file (otherwise launchctl prints `(submitted by ...)`).
pub fn parse_item_path(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("path = ") {
            let value = value.trim();
            if value.starts_with('/') {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Whether `launchctl print` says that a job has been told to stop and has not
/// yet: `state = SIGTERMed`, for instance.
pub fn is_stopping(output: &str) -> bool {
    // The job's own state comes first; those of its parts are further in.
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("state = "))
        .is_some_and(|state| state.starts_with("SIG"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder::TestFolder;
    use crate::unknown::Reason as U;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key><string>io.github.alberba.test</string>
    <key>ProgramArguments</key>
    <array><string>/bin/sleep</string><string>30</string></array>
    <key>Disabled</key><true/>
</dict>
</plist>
"#;

    fn developer_id() -> Signature {
        Signature::DeveloperId {
            name: "Example Developer".to_owned(),
            team: "ABCDE12345".to_owned(),
        }
    }

    fn item(label: &str, scope: Scope) -> LaunchItem {
        LaunchItem {
            label: label.to_owned(),
            plist: format!("{}/{label}.plist", scope.directory("/home/alice")),
            scope,
            program: Some("/bin/sleep".to_owned()),
            arguments: vec!["/bin/sleep".to_owned()],
            disabled_in_plist: false,
            digest: 0,
        }
    }

    #[test]
    fn parses_plists_and_picks_the_program() {
        let item = parse_plist(
            "/Users/alice/Library/LaunchAgents/test.plist",
            Scope::UserAgent,
            XML.as_bytes(),
        )
        .expect("plist item");
        assert_eq!(item.label, "io.github.alberba.test");
        assert_eq!(item.program.as_deref(), Some("/bin/sleep"));
        assert_eq!(item.arguments, ["/bin/sleep", "30"]);
        assert!(item.disabled_in_plist);
        assert_eq!(item.scope, Scope::UserAgent);
        assert!(parse_plist("x.plist", Scope::UserAgent, b"garbage").is_none());
        assert!(
            parse_plist(
                "x.plist",
                Scope::UserAgent,
                br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Program</key><string>/bin/ls</string></dict></plist>"#
            )
            .is_none()
        );
    }

    #[test]
    fn program_prefers_program_key_over_arguments() {
        let xml = br#"<?xml version="1.0"?><plist version="1.0"><dict>
            <key>Label</key><string>test</string>
            <key>Program</key><string>/usr/bin/true</string>
            <key>ProgramArguments</key><array><string>/bin/false</string></array>
        </dict></plist>"#;
        let item = parse_plist("x.plist", Scope::UserAgent, xml).expect("item");
        assert_eq!(item.program.as_deref(), Some("/usr/bin/true"));
        assert_eq!(item.arguments, ["/bin/false"]);
    }

    #[test]
    fn directories_and_scopes_are_distinct() {
        assert_eq!(
            Scope::UserAgent.directory("/home/alice/"),
            "/home/alice/Library/LaunchAgents"
        );
        assert_eq!(Scope::UserAgent.directory(""), "");
        assert_eq!(
            scope_for_plist("/home/alice/Library/LaunchAgents/a.plist", "/home/alice"),
            Some(Scope::UserAgent)
        );
        assert_eq!(
            scope_for_plist("/Library/LaunchDaemons/a.plist", "/home/alice"),
            Some(Scope::LocalDaemon)
        );
        assert_eq!(
            scope_for_plist("/System/Library/LaunchAgents/a.plist", "/home/alice"),
            Some(Scope::SystemAgent)
        );
        assert_eq!(
            scope_for_plist("/Library/LaunchAgents/sub/a.plist", "/home/alice"),
            None
        );
        assert_eq!(
            scope_for_plist("/Library/LaunchAgents/a.txt", "/home/alice"),
            None
        );
    }

    #[test]
    fn discovers_plists_under_a_fake_home() {
        let root = TestFolder::new();
        let agents = root.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).expect("create fake home");
        std::fs::write(agents.join("test.plist"), XML).expect("write plist");
        std::fs::write(agents.join("notes.txt"), b"not a plist").expect("write notes");
        let items = discover_in(root.to_str().expect("utf-8 path"), &[Scope::UserAgent]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "io.github.alberba.test");
        assert_eq!(items[0].scope, Scope::UserAgent);
    }

    #[test]
    fn classifies_missing_unsigned_and_unknown_programs() {
        assert_eq!(
            classify_program(None, false, None),
            [Reason::MissingProgram]
        );
        assert_eq!(
            classify_program(Some("/bin/nope"), false, None),
            [Reason::MissingProgram]
        );
        assert_eq!(
            classify_program(Some("/bin/ls"), true, Some(&Signature::Unsigned)),
            [Reason::Unknown(U::Unsigned)]
        );
        assert_eq!(
            classify_program(Some("/bin/ls"), true, Some(&Signature::AdHoc)),
            [Reason::Unknown(U::AdHoc)]
        );
        assert_eq!(
            classify_program(Some("/bin/ls"), true, None),
            [Reason::Unknown(U::SignatureNotChecked)]
        );
        assert!(classify_program(Some("/bin/ls"), true, Some(&Signature::Apple)).is_empty());
        assert!(classify_program(Some("/bin/ls"), true, Some(&developer_id())).is_empty());
        assert_eq!(
            classify_program(
                Some("/Users/alice/Downloads/.build/tool"),
                true,
                Some(&Signature::Unsigned)
            ),
            [
                Reason::Unknown(U::Unsigned),
                Reason::Unknown(U::DownloadsDirectory),
                Reason::Unknown(U::HiddenDirectory)
            ]
        );
        assert_eq!(
            classify_program(Some("/tmp/tool"), true, Some(&developer_id())),
            [Reason::Unknown(U::TemporaryDirectory)]
        );
    }

    #[test]
    fn reason_ids_match_unknown_and_are_stable() {
        assert_eq!(Reason::MissingProgram.id(), "missing_program");
        assert_eq!(Reason::Unknown(U::Unsigned).id(), "unsigned");
        assert_eq!(Reason::Unknown(U::AdHoc).id(), "ad_hoc");
        assert_eq!(
            Reason::Unknown(U::TemporaryDirectory).id(),
            "temporary_directory"
        );
        assert_eq!(
            Reason::Unknown(U::DownloadsDirectory).id(),
            "downloads_directory"
        );
        assert_eq!(Reason::Unknown(U::HiddenDirectory).id(), "hidden_directory");
        for reason in [
            Reason::MissingProgram,
            Reason::Unknown(U::Unsigned),
            Reason::Unknown(U::AdHoc),
            Reason::Unknown(U::TemporaryDirectory),
            Reason::Unknown(U::DownloadsDirectory),
            Reason::Unknown(U::HiddenDirectory),
        ] {
            assert!(!reason.description().is_empty());
        }
    }

    #[test]
    fn refuses_machine_wide_and_apple_items() {
        assert_eq!(refusal(Scope::UserAgent), None);
        assert_eq!(refusal(Scope::LocalAgent), Some(Refusal::MachineWide));
        assert_eq!(refusal(Scope::LocalDaemon), Some(Refusal::MachineWide));
        assert_eq!(refusal(Scope::SystemAgent), Some(Refusal::Apple));
        assert_eq!(refusal(Scope::SystemDaemon), Some(Refusal::Apple));
        assert_eq!(Refusal::MachineWide.exit_code(), 3);
        assert_eq!(Refusal::Apple.exit_code(), 4);
        assert_ne!(Refusal::MachineWide.exit_code(), Refusal::Apple.exit_code());
        assert_eq!(Refusal::MachineWide.id(), "machine_wide");
        assert_eq!(Refusal::Apple.id(), "apple");
    }

    #[test]
    fn resolves_labels_across_scopes() {
        let items = vec![
            item("same", Scope::UserAgent),
            item("same", Scope::SystemAgent),
            item("same", Scope::LocalAgent),
            item("user", Scope::UserAgent),
            item("machine_user", Scope::UserAgent),
            item("machine_user", Scope::LocalDaemon),
            item("machine", Scope::LocalDaemon),
            item("apple", Scope::SystemDaemon),
            item("mixed", Scope::LocalAgent),
            item("mixed", Scope::SystemAgent),
        ];
        // A protected scope sharing the label wins over the user's plist.
        assert!(matches!(
            resolve(&items, "same"),
            Resolution::Refused(Refusal::Apple, item) if item.scope == Scope::SystemAgent
        ));
        assert!(matches!(
            resolve(&items, "user"),
            Resolution::Allowed(item) if item.scope == Scope::UserAgent
        ));
        assert!(matches!(
            resolve(&items, "machine_user"),
            Resolution::Refused(Refusal::MachineWide, item) if item.scope == Scope::LocalDaemon
        ));
        assert!(matches!(
            resolve(&items, "machine"),
            Resolution::Refused(Refusal::MachineWide, item) if item.label == "machine"
        ));
        assert!(matches!(
            resolve(&items, "apple"),
            Resolution::Refused(Refusal::Apple, item) if item.label == "apple"
        ));
        assert!(matches!(
            resolve(&items, "mixed"),
            Resolution::Refused(Refusal::Apple, _)
        ));
        assert_eq!(resolve(&items, "missing"), Resolution::NotFound);
    }

    #[test]
    fn ignores_symlinks_pointing_outside_a_launch_directory() {
        use std::os::unix::fs::symlink;

        let root = TestFolder::new();
        let home = root.join("home");
        let agents = home.join("Library/LaunchAgents");
        let outside = root.join("outside");
        std::fs::create_dir_all(&agents).expect("create fake home");
        std::fs::create_dir_all(&outside).expect("create outside dir");
        std::fs::write(agents.join("test.plist"), XML).expect("write plist");
        let target = outside.join("elsewhere.plist");
        std::fs::write(
            &target,
            XML.replace("io.github.alberba.test", "io.github.alberba.escape"),
        )
        .expect("write outside plist");
        symlink(&target, agents.join("escape.plist")).expect("create symlink");
        // A symlink to another file inside the same directory is skipped too;
        // the real file is already discovered under its own path.
        symlink(agents.join("test.plist"), agents.join("alias.plist"))
            .expect("create inner symlink");
        let items = discover_in(home.to_str().expect("utf-8 path"), &[Scope::UserAgent]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "io.github.alberba.test");
        assert_eq!(items[0].plist, agents_display(&home));
    }

    fn agents_display(home: &std::path::Path) -> String {
        format!("{}/Library/LaunchAgents/test.plist", home.display())
    }

    #[test]
    fn links_are_followed_only_where_the_disk_may_be_read() {
        use crate::test_support::{REFUSED_AGENTS, Scratch};
        use std::os::unix::fs::symlink;

        let refused = std::fs::read_dir(REFUSED_AGENTS)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .find(|name| name.ends_with(".plist"))
            .expect("Safari has launch agents");
        let root = Scratch::new();
        let folder = root.path("agents");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.path("real.plist"), XML).unwrap();
        symlink("../real.plist", root.path("agents/near.plist")).unwrap();
        let away = format!("{REFUSED_AGENTS}/{refused}");
        symlink(&away, root.path("agents/away.plist")).unwrap();
        // As macOS writes those of Safari.
        let safari = format!("/System/Cryptexes/App/System/Library/LaunchAgents/{refused}");
        symlink(safari, root.path("agents/safari.plist")).unwrap();
        assert!(Path::new(&root.path("agents/away.plist")).is_file());
        assert!(machine_plists_in(REFUSED_AGENTS).is_empty());
        let mut found = machine_plists_in(&folder);
        found.sort();
        let paths = ["near", "safari"].map(|name| root.path(&format!("agents/{name}.plist")));
        assert_eq!(found, paths.map(PathBuf::from));

        // launchd can report any path.
        assert!(!same_plist_path(&away, &root.path("agents/away.plist")));
    }

    #[test]
    fn a_link_in_place_of_the_users_agents_is_followed_only_where_it_may() {
        use crate::test_support::{REFUSED_AGENTS, Scratch};
        use std::os::unix::fs::symlink;

        let root = Scratch::new();
        std::fs::create_dir_all(root.path("dotfiles/LaunchAgents")).unwrap();
        std::fs::write(root.path("dotfiles/LaunchAgents/a.plist"), XML).unwrap();
        let above = REFUSED_AGENTS.strip_suffix("/LaunchAgents").unwrap();
        for (home, link, target, count) in [
            (
                "one",
                "Library/LaunchAgents",
                "../../dotfiles/LaunchAgents",
                1,
            ),
            ("two", "Library", "../dotfiles", 1),
            ("three", "Library/LaunchAgents", REFUSED_AGENTS, 0),
            ("four", "Library", above, 0),
        ] {
            let link = root.path(&format!("{home}/{link}"));
            std::fs::create_dir_all(Path::new(&link).parent().unwrap()).unwrap();
            symlink(target, &link).unwrap();
            let folder = root.path(&format!("{home}/Library/LaunchAgents"));
            assert!(std::fs::read_dir(folder).unwrap().count() > 0, "{home}");
            let found = discover_in(&root.path(home), &[Scope::UserAgent]);
            assert_eq!(found.len(), count, "{home}");
        }

        // The home itself: above it, the parent of `Library` again.
        let above = Path::new(REFUSED_AGENTS).ancestors().nth(2).unwrap();
        symlink(above, root.path("six")).unwrap();
        let folder = root.path("six/Library/LaunchAgents");
        assert!(std::fs::read_dir(folder).unwrap().count() > 0);
        assert!(discover_in(&root.path("six"), &[Scope::UserAgent]).is_empty());

        // Without a way in, nobody can tell whether it is a link.
        use std::os::unix::fs::PermissionsExt;
        let library = root.path("five/Library");
        std::fs::create_dir_all(&library).unwrap();
        let set_mode = |mode| {
            std::fs::set_permissions(&library, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o600);
        let cleared = may_read_user_agents(&root.path("five"));
        set_mode(0o755);
        assert!(!cleared);
    }

    #[test]
    fn compares_canonical_plist_paths() {
        use std::os::unix::fs::symlink;

        let root = TestFolder::new();
        let real = root.join("real.plist");
        let other = root.join("other.plist");
        let alias = root.join("alias.plist");
        std::fs::write(&real, XML).expect("write real");
        std::fs::write(&other, XML).expect("write other");
        symlink(&real, &alias).expect("create symlink");
        let real_text = real.to_str().expect("utf-8 path");
        let other_text = other.to_str().expect("utf-8 path");
        let alias_text = alias.to_str().expect("utf-8 path");
        assert!(same_plist_path(alias_text, real_text));
        assert!(same_plist_path(real_text, real_text));
        assert!(!same_plist_path(real_text, other_text));
        assert!(!same_plist_path("/nonexistent/x.plist", real_text));
    }

    #[test]
    fn detects_paths_inside_protected_scopes() {
        assert_eq!(
            protected_root_containing(Path::new("/System/Library/LaunchAgents")),
            Some("/System/Library")
        );
        assert_eq!(
            protected_root_containing(Path::new("/System/Library")),
            Some("/System/Library")
        );
        assert_eq!(
            protected_root_containing(Path::new("/Library/LaunchDaemons")),
            Some("/Library")
        );
        assert_eq!(
            protected_root_containing(Path::new("/Library")),
            Some("/Library")
        );
        assert_eq!(
            protected_root_containing(Path::new("/Users/alice/Library/LaunchAgents")),
            None
        );
        assert_eq!(
            protected_root_containing(Path::new("/System/Library2/LaunchAgents")),
            None
        );
    }

    #[test]
    fn canonicalises_missing_trailing_components() {
        let root = TestFolder::new();
        let canonical_root = root.canonicalize().expect("canonical temp root");
        let missing = root.join("Library/LaunchAgents");
        assert_eq!(
            canonical_path(&missing),
            Some(canonical_root.join("Library/LaunchAgents"))
        );
    }

    #[test]
    fn parses_launchctl_services_output() {
        let output = "\
gui/501 = {
\tservices = {
\t\t     897      - \tio.github.juanjsebgarcia.loudstation
\t\t       0      0 \tcom.microsoft.update.agent
\t\t   13451   (pe) \tcom.apple.syncdefaultsd
\t\t       0      - \tcom.apple.DataDetectorsLocalSources
\t}
\tdisabled services = {
\t\t\"com.fortinet.fssoagent_launchagent\" => disabled
\t\t\"com.microsoft.update.agent\" => enabled
\t}
}
";
        let services = parse_services(output);
        assert_eq!(
            services.get("io.github.juanjsebgarcia.loudstation"),
            Some(&Some(897))
        );
        assert_eq!(services.get("com.microsoft.update.agent"), Some(&None));
        assert_eq!(services.get("com.apple.syncdefaultsd"), Some(&Some(13451)));
        assert_eq!(
            services.get("com.apple.DataDetectorsLocalSources"),
            Some(&None)
        );
        assert!(!services.contains_key("com.fortinet.fssoagent_launchagent"));
        let disabled = parse_disabled(output);
        assert_eq!(
            disabled.get("com.fortinet.fssoagent_launchagent"),
            Some(&true)
        );
        assert_eq!(disabled.get("com.microsoft.update.agent"), Some(&false));
        assert!(parse_services("no services here").is_empty());
    }

    #[test]
    fn parses_launchctl_item_paths() {
        assert_eq!(
            parse_item_path(
                "gui/501/x = {\n\tpath = /Users/alice/Library/LaunchAgents/x.plist\n\ttype = LaunchAgent\n}"
            ),
            Some("/Users/alice/Library/LaunchAgents/x.plist".to_owned())
        );
        assert_eq!(
            parse_item_path("gui/501/x = {\n\tpath = (submitted by smd.408)\n}"),
            None
        );
        assert_eq!(
            parse_item_path("path = /some/file\n"),
            Some("/some/file".to_owned())
        );
    }

    #[test]
    fn cryptex_paths_are_apple() {
        assert!(is_apple_cryptex(
            "/System/Volumes/Preboot/Cryptexes/App/System/Library/LaunchAgents/com.apple.webinspectord.plist"
        ));
        assert!(is_apple_cryptex("/System/Cryptexes/App/x.plist"));
        assert!(!is_apple_cryptex("/System/Library/LaunchAgents/x.plist"));
        assert!(!is_apple_cryptex("/Users/alice/System/Cryptexes/x.plist"));
    }

    #[test]
    fn protected_folders_follow_symlinks_and_the_user_folder_does_not() {
        use std::os::unix::fs::symlink;
        let root = TestFolder::new();
        let target = root.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let plist = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>com.example.linked</string>
<key>Program</key><string>/usr/bin/true</string></dict></plist>"#;
        std::fs::write(target.join("linked.plist"), plist).unwrap();
        let user = root.join("home/Library/LaunchAgents");
        std::fs::create_dir_all(&user).unwrap();
        symlink(target.join("linked.plist"), user.join("linked.plist")).unwrap();
        let home = root.join("home");
        let found = discover_in(home.to_str().unwrap(), &[Scope::UserAgent]);
        assert!(found.is_empty(), "a symlink in the user folder is skipped");
    }

    #[test]
    fn a_label_that_launchctl_could_misread_is_refused() {
        for label in [
            "a/b", "/a", "a/", "a b", "a\tb", "a\nb", "a\u{0}b", "-k", "",
        ] {
            let items = [item(label, Scope::UserAgent)];
            assert!(
                matches!(
                    resolve(&items, label),
                    Resolution::Refused(Refusal::UnsafeLabel, _)
                ),
                "{label:?}"
            );
            assert_eq!(
                locked(&items, &items[0]),
                Some(Locked::Refused(Refusal::UnsafeLabel)),
                "{label:?}"
            );
        }
        let items = [item("com.example.tool-2_x", Scope::UserAgent)];
        assert_eq!(locked(&items, &items[0]), None);
    }

    #[test]
    fn a_label_that_something_else_uses_is_locked() {
        let mut twin = item("shared", Scope::UserAgent);
        twin.plist = "/elsewhere/second.plist".to_owned();
        let mine = item("shared", Scope::UserAgent);
        let items = [mine.clone(), twin.clone()];
        assert_eq!(locked(&items, &mine), None);
        assert_eq!(locked(&items, &twin), Some(Locked::SharedLabel));
        let items = [mine.clone(), item("shared", Scope::LocalDaemon)];
        assert_eq!(locked(&items, &mine), Some(Locked::SharedLabel));
    }
}
