//! Launch agents and daemons defined by property lists, plus the rules for
//! flagging their programs and deciding which ones may be changed.

use std::collections::BTreeMap;
use std::path::Path;

use crate::signature::Signature;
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
    })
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
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|extension| extension == "plist")
            })
            .collect();
        paths.sort();
        for path in paths {
            let Some(path_text) = path.to_str() else {
                continue;
            };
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

/// Reads every launch item in all known directories.
pub fn discover(home: &str) -> Vec<LaunchItem> {
    discover_in(home, &Scope::ALL)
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

    pub fn description(self) -> &'static str {
        match self {
            Reason::MissingProgram => "program is missing",
            Reason::Unknown(UnknownReason::Unsigned) => "program is not code signed",
            Reason::Unknown(UnknownReason::AdHoc) => "program is signed ad hoc",
            Reason::Unknown(UnknownReason::TemporaryDirectory) => {
                "program runs from a temporary directory"
            }
            Reason::Unknown(UnknownReason::DownloadsDirectory) => {
                "program runs from a Downloads directory"
            }
            Reason::Unknown(UnknownReason::HiddenDirectory) => {
                "program runs from a hidden directory"
            }
            Reason::Unknown(UnknownReason::OutsideAppOrSystem) => {
                "program belongs neither to an app nor to macOS"
            }
        }
    }
}

/// Reasons a launch item is marked, in a stable order. `program_exists` and
/// `signature` are ignored when there is no program path.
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
    let Some(signature) = signature else {
        return Vec::new();
    };
    unknown::app_reasons(program, signature)
        .into_iter()
        .map(Reason::Unknown)
        .collect()
}

/// Whether a launch item path exists on disk.
pub fn program_exists(program: &str) -> bool {
    !program.is_empty() && Path::new(program).exists()
}

/// Why a launch item may not be disabled or enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `/Library/LaunchAgents` or `/Library/LaunchDaemons`: shared by every
    /// user on the machine.
    MachineWide,
    /// `/System/Library/...`: Apple's own launch items.
    Apple,
}

impl Refusal {
    pub fn id(self) -> &'static str {
        match self {
            Refusal::MachineWide => "machine_wide",
            Refusal::Apple => "apple",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Refusal::MachineWide => 3,
            Refusal::Apple => 4,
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

/// What `disable` or `enable` may do with a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution<'a> {
    Allowed(&'a LaunchItem),
    Refused(Refusal, &'a LaunchItem),
    NotFound,
}

/// Finds the item a label refers to. If the same label exists in several
/// places, a user agent wins; otherwise Apple's item is refused before a
/// machine-wide one.
pub fn resolve<'a>(items: &'a [LaunchItem], label: &str) -> Resolution<'a> {
    let mut apple = None;
    let mut machine_wide = None;
    for item in items {
        if item.label != label {
            continue;
        }
        if item.scope.is_user_agent() {
            return Resolution::Allowed(item);
        }
        if apple.is_none() && item.scope.is_apple() {
            apple = Some(item);
        }
        if machine_wide.is_none() && item.scope.is_machine_wide() {
            machine_wide = Some(item);
        }
    }
    if let Some(item) = apple {
        return Resolution::Refused(Refusal::Apple, item);
    }
    if let Some(item) = machine_wide {
        return Resolution::Refused(Refusal::MachineWide, item);
    }
    Resolution::NotFound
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

#[cfg(test)]
mod tests {
    use super::*;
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
        let root = std::env::temp_dir().join(format!(
            "monirust-launch-items-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let agents = root.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).expect("create fake home");
        std::fs::write(agents.join("test.plist"), XML).expect("write plist");
        std::fs::write(agents.join("notes.txt"), b"not a plist").expect("write notes");
        let items = discover_in(root.to_str().expect("utf-8 path"), &[Scope::UserAgent]);
        let _ = std::fs::remove_dir_all(&root);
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
            item("machine", Scope::LocalDaemon),
            item("apple", Scope::SystemDaemon),
            item("mixed", Scope::LocalAgent),
            item("mixed", Scope::SystemAgent),
        ];
        assert!(matches!(
            resolve(&items, "same"),
            Resolution::Allowed(item) if item.scope == Scope::UserAgent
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
}
