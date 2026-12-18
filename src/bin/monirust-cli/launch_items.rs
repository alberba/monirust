//! `launch-items`: list launch agents and daemons, and disable or enable the
//! current user's launch agents without touching any file.

use std::collections::{BTreeMap, HashMap};
use std::process::Command;

use libc::pid_t;
use monirust::format::MISSING;
use monirust::launch_items::{self as rules, LaunchItem, Reason, Refusal, Resolution, Scope};
use monirust::signature::{Signature, SignatureCache};
use monirust::sys;

use crate::json::Json;
use crate::{SCHEMA_VERSION, signature_json, signature_text};

pub const HELP: &str = "\
Usage: monirust-cli launch-items [--all] [--json]
       monirust-cli launch-items disable [--dry-run] [--json] <label>...
       monirust-cli launch-items enable [--dry-run] [--json] <label>...

Lists launch agents and daemons defined by property lists in
~/Library/LaunchAgents, /Library/LaunchAgents and /Library/LaunchDaemons, with
their loaded/running state and PID. --all also lists Apple's launch items in
/System/Library/LaunchAgents and /System/Library/LaunchDaemons.

Each item reports:
  label, plist (the file that defines it), scope, program, arguments,
  signature {kind, name, team} or null (kind as in `unknown --help`),
  loaded, running, pid, disabled, can_disable, reasons[].
  scope is user_agent | local_agent | local_daemon | system_agent |
  system_daemon.
  reasons mark a missing program or one flagged by the rules shared with
  `unknown`:
    missing_program      no Program/ProgramArguments, or the path is gone
    unsigned             program is not code signed
    ad_hoc               program is signed ad hoc
    temporary_directory  program path is under /tmp, /var/folders or similar
    downloads_directory  program path has a Downloads directory
    hidden_directory     program path has a hidden (dot) directory

disable <label> stops a user agent now and keeps it from starting again:
  launchctl disable gui/<uid>/<label>
  launchctl bootout gui/<uid>/<label>          (when currently loaded)
enable <label> undoes it:
  launchctl enable gui/<uid>/<label>
  launchctl bootstrap gui/<uid> <plist>          (when currently not loaded)

Both accept --dry-run, which prints the exact launchctl commands and runs
none of them. Nothing on disk is edited or deleted. Only the current user's
agents in ~/Library/LaunchAgents can be changed; machine-wide items in
/Library and Apple's items in /System/Library are refused with distinct exit
codes. Disabling uses launchd's override database, so `enable` restores the
item.

JSON (--json), schema_version 1:
  launch-items: uid, items[] (fields above)
  disable|enable: dry_run, action, exit_code,
                  results[] label, plist, scope, status, reason, message,
                            commands[], exit_code
                  status: disabled | enabled | refused | not_found | failed
                  reason: null | machine_wide | apple | not_found |
                          launchctl_failed
  On a usage error: schema_version, error \"usage\", message.

Exit codes:
  0  list succeeded, or every change was done (or previewed with --dry-run)
  1  label not found, or launchctl failed
  2  usage error
  3  refused: machine-wide item (in /Library)
  4  refused: Apple's item (in /System/Library)
When several labels are given, the exit code is that of the first failure in
command-line order.

Recommended order for agents:
  inspect <process> --json -> launch-items --json ->
  launch-items disable --dry-run <label> --json ->
  launch-items disable <label> --json.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    List,
    Disable,
    Enable,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::List => "list",
            Action::Disable => "disable",
            Action::Enable => "enable",
        }
    }

    fn status(self) -> &'static str {
        match self {
            Action::List => "list",
            Action::Disable => "disabled",
            Action::Enable => "enabled",
        }
    }
}

struct LaunchctlState {
    gui_services: BTreeMap<String, Option<i32>>,
    gui_disabled: BTreeMap<String, bool>,
    system_services: BTreeMap<String, Option<i32>>,
    system_disabled: BTreeMap<String, bool>,
}

fn load_state(uid: u32) -> LaunchctlState {
    let gui = launchctl_output(&["print", &format!("gui/{uid}")]).unwrap_or_default();
    let system = launchctl_output(&["print", "system"]).unwrap_or_default();
    LaunchctlState {
        gui_services: rules::parse_services(&gui),
        gui_disabled: rules::parse_disabled(&gui),
        system_services: rules::parse_services(&system),
        system_disabled: rules::parse_disabled(&system),
    }
}

fn launchctl_output(args: &[&str]) -> Option<String> {
    let output = Command::new("/bin/launchctl").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn home_dir() -> String {
    std::env::var_os("HOME")
        .map(|home| home.to_string_lossy().into_owned())
        .filter(|home| !home.is_empty())
        .unwrap_or_else(|| {
            let name = sys::user_name(sys::current_uid()).unwrap_or_default();
            if name.is_empty() {
                String::new()
            } else {
                format!("/Users/{name}")
            }
        })
}

struct ListedItem {
    item: LaunchItem,
    signature: Option<Signature>,
    reasons: Vec<Reason>,
    loaded: bool,
    running: bool,
    pid: Option<i32>,
    disabled: bool,
    can_disable: bool,
}

fn collect_items(home: &str, uid: u32, all: bool) -> Vec<ListedItem> {
    let state = load_state(uid);
    let scopes: &[Scope] = if all {
        &Scope::ALL
    } else {
        &[Scope::UserAgent, Scope::LocalAgent, Scope::LocalDaemon]
    };
    let items = rules::discover_in(home, scopes);
    let mut cache = SignatureCache::default();
    items
        .into_iter()
        .map(|item| {
            let exists = item.program.as_deref().is_some_and(rules::program_exists);
            let signature = item
                .program
                .as_deref()
                .and_then(|program| exists.then(|| cache.get(program).clone()));
            let reasons =
                rules::classify_program(item.program.as_deref(), exists, signature.as_ref());
            let (services, disabled_map) = if item.scope.is_gui() {
                (&state.gui_services, &state.gui_disabled)
            } else {
                (&state.system_services, &state.system_disabled)
            };
            let loaded = services.contains_key(&item.label);
            let pid = services.get(&item.label).copied().flatten();
            let disabled = disabled_map
                .get(&item.label)
                .copied()
                .unwrap_or(item.disabled_in_plist);
            let can_disable = rules::refusal(item.scope).is_none();
            ListedItem {
                item,
                signature,
                reasons,
                loaded,
                running: pid.is_some(),
                pid,
                disabled,
                can_disable,
            }
        })
        .collect()
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let wants_json = args.iter().any(|arg| arg == "--json");
    let mut json = false;
    let mut dry_run = false;
    let mut all = false;
    let mut action = Action::List;
    let mut action_seen = false;
    let mut labels = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--dry-run" => dry_run = true,
            "--all" => all = true,
            other if other.starts_with('-') => {
                return crate::usage_error(
                    "launch-items",
                    wants_json,
                    &format!("unknown option '{other}'"),
                    HELP,
                );
            }
            other if !action_seen => match other {
                "disable" => {
                    action = Action::Disable;
                    action_seen = true;
                }
                "enable" => {
                    action = Action::Enable;
                    action_seen = true;
                }
                _ => {
                    return crate::usage_error(
                        "launch-items",
                        wants_json,
                        &format!("unknown subcommand '{other}'"),
                        HELP,
                    );
                }
            },
            other => labels.push(other.to_owned()),
        }
    }
    match action {
        Action::List => {
            if dry_run {
                return crate::usage_error(
                    "launch-items",
                    wants_json,
                    "--dry-run requires disable or enable",
                    HELP,
                );
            }
            list(json, all)
        }
        Action::Disable | Action::Enable => {
            if all {
                return crate::usage_error(
                    "launch-items",
                    wants_json,
                    "--all only applies to listing",
                    HELP,
                );
            }
            if labels.is_empty() {
                return crate::usage_error(
                    "launch-items",
                    wants_json,
                    &format!("{} needs at least one <label>", action.name()),
                    HELP,
                );
            }
            mutate(action, &labels, dry_run, json)
        }
    }
}

fn list(json: bool, all: bool) -> i32 {
    let uid = sys::current_uid();
    let listed = collect_items(&home_dir(), uid, all);
    if json {
        let items = listed
            .iter()
            .map(|listed| {
                let item = &listed.item;
                Json::object([
                    ("label", Json::string(&item.label)),
                    ("plist", Json::string(&item.plist)),
                    ("scope", Json::string(item.scope.id())),
                    ("program", Json::opt_string(item.program.clone())),
                    (
                        "arguments",
                        Json::array(item.arguments.iter().map(Json::string)),
                    ),
                    (
                        "signature",
                        listed.signature.as_ref().map_or(Json::Null, signature_json),
                    ),
                    ("loaded", Json::Bool(listed.loaded)),
                    ("running", Json::Bool(listed.running)),
                    (
                        "pid",
                        listed
                            .pid
                            .map_or(Json::Null, |pid| Json::Int(i64::from(pid))),
                    ),
                    ("disabled", Json::Bool(listed.disabled)),
                    ("can_disable", Json::Bool(listed.can_disable)),
                    (
                        "reasons",
                        Json::array(
                            listed
                                .reasons
                                .iter()
                                .map(|reason| Json::string(reason.id())),
                        ),
                    ),
                ])
            })
            .collect::<Vec<_>>();
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("uid", Json::UInt(u64::from(uid))),
            ("items", Json::Array(items)),
        ]);
        crate::print_json(&output);
        return 0;
    }

    for listed in &listed {
        let item = &listed.item;
        println!("{}  {}", item.scope.id(), item.label);
        println!("  plist:     {}", item.plist);
        println!(
            "  program:   {}  signature: {}",
            item.program.as_deref().unwrap_or(MISSING),
            listed
                .signature
                .as_ref()
                .map_or_else(|| MISSING.to_owned(), signature_text),
        );
        let state = match (listed.loaded, listed.running, listed.pid) {
            (true, true, Some(pid)) => format!("loaded, running (pid {pid})"),
            (true, true, None) => "loaded, running".to_owned(),
            (true, false, _) => "loaded, not running".to_owned(),
            (false, _, _) => "not loaded".to_owned(),
        };
        println!(
            "  state:     {state}, {}",
            if listed.disabled {
                "disabled"
            } else {
                "enabled"
            }
        );
        if !listed.reasons.is_empty() {
            let flags = listed
                .reasons
                .iter()
                .map(|reason| reason.id())
                .collect::<Vec<_>>()
                .join(", ");
            println!("  flags:     {flags}");
        }
    }
    0
}

struct CommandSpec {
    argv: Vec<String>,
    display: String,
}

impl CommandSpec {
    fn new(argv: Vec<String>) -> Self {
        let display = format!(
            "launchctl {}",
            argv.iter()
                .map(|arg| shell_quote(arg))
                .collect::<Vec<_>>()
                .join(" ")
        );
        CommandSpec { argv, display }
    }
}

fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '.' | '_' | '/' | ':' | '+' | '-' | '=' | '@' | ',')
        });
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

fn run_command(spec: &CommandSpec) -> Result<(), String> {
    let output = Command::new("/bin/launchctl")
        .args(&spec.argv)
        .output()
        .map_err(|error| format!("could not run `{}`: {error}", spec.display))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    };
    Err(format!("`{}` failed: {detail}", spec.display))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionResult {
    label: String,
    plist: Option<String>,
    scope: Option<Scope>,
    status: &'static str,
    reason: Option<&'static str>,
    message: String,
    commands: Vec<String>,
    exit_code: i32,
}

fn mutate(action: Action, labels: &[String], dry_run: bool, json: bool) -> i32 {
    let uid = sys::current_uid();
    let items = rules::discover(&home_dir());
    let mut state = load_state(uid);
    let mut results = Vec::new();
    for label in labels {
        let result = match rules::resolve(&items, label) {
            Resolution::Allowed(item) => change_item(action, item, uid, &mut state, dry_run),
            Resolution::Refused(refusal, item) => refused_result(item, refusal),
            Resolution::NotFound => not_found_result(label),
        };
        results.push(result);
    }
    let exit_code = results
        .iter()
        .find(|result| result.exit_code != 0)
        .map_or(0, |result| result.exit_code);

    if json {
        let results_json = results
            .iter()
            .map(|result| {
                Json::object([
                    ("label", Json::string(&result.label)),
                    ("plist", Json::opt_string(result.plist.clone())),
                    (
                        "scope",
                        result
                            .scope
                            .map_or(Json::Null, |scope| Json::string(scope.id())),
                    ),
                    ("status", Json::string(result.status)),
                    ("reason", Json::opt_string(result.reason.map(str::to_owned))),
                    ("message", Json::string(&result.message)),
                    (
                        "commands",
                        Json::array(result.commands.iter().map(Json::string)),
                    ),
                    ("exit_code", Json::Int(i64::from(result.exit_code))),
                ])
            })
            .collect::<Vec<_>>();
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("dry_run", Json::Bool(dry_run)),
            ("action", Json::string(action.name())),
            ("exit_code", Json::Int(i64::from(exit_code))),
            ("results", Json::Array(results_json)),
        ]);
        crate::print_json(&output);
    } else {
        for result in &results {
            if dry_run && result.exit_code == 0 {
                println!("{}:", result.message);
                for command in &result.commands {
                    println!("{command}");
                }
            } else {
                println!("{}", result.message);
            }
        }
    }
    exit_code
}

fn change_item(
    action: Action,
    item: &LaunchItem,
    uid: u32,
    state: &mut LaunchctlState,
    dry_run: bool,
) -> ActionResult {
    let loaded = state.gui_services.contains_key(&item.label);
    let domain = format!("gui/{uid}");
    let target = format!("gui/{uid}/{}", item.label);
    let mut specs = Vec::new();
    match action {
        Action::Disable => {
            specs.push(CommandSpec::new(vec!["disable".to_owned(), target.clone()]));
            if loaded {
                specs.push(CommandSpec::new(vec!["bootout".to_owned(), target]));
            }
        }
        Action::Enable => {
            specs.push(CommandSpec::new(vec!["enable".to_owned(), target]));
            if !loaded {
                specs.push(CommandSpec::new(vec![
                    "bootstrap".to_owned(),
                    domain,
                    item.plist.clone(),
                ]));
            }
        }
        Action::List => unreachable!("list has no change action"),
    }
    let commands = specs.iter().map(|spec| spec.display.clone()).collect();
    let message = if dry_run {
        format!("would {} {}", action.name(), item.label)
    } else {
        format!("{} {}", action.status(), item.label)
    };
    let mut result = ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: action.status(),
        reason: None,
        message,
        commands,
        exit_code: 0,
    };
    if dry_run {
        return result;
    }
    for spec in &specs {
        if let Err(error) = run_command(spec) {
            result.status = "failed";
            result.reason = Some("launchctl_failed");
            result.message = error;
            result.exit_code = 1;
            return result;
        }
    }
    match action {
        Action::Disable => {
            state.gui_services.remove(&item.label);
        }
        Action::Enable => {
            state.gui_services.entry(item.label.clone()).or_insert(None);
        }
        Action::List => {}
    }
    result
}

fn refused_result(item: &LaunchItem, refusal: Refusal) -> ActionResult {
    let reason = match refusal {
        Refusal::MachineWide => format!("'{}' is machine-wide ({})", item.label, item.plist),
        Refusal::Apple => format!("'{}' is Apple's launch item ({})", item.label, item.plist),
    };
    ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: "refused",
        reason: Some(refusal.id()),
        message: format!(
            "refused: {reason}; only the current user's agents in ~/Library/LaunchAgents can be changed"
        ),
        commands: Vec::new(),
        exit_code: refusal.exit_code(),
    }
}

fn not_found_result(label: &str) -> ActionResult {
    ActionResult {
        label: label.to_owned(),
        plist: None,
        scope: None,
        status: "not_found",
        reason: Some("not_found"),
        message: format!("no launch item with label '{label}'"),
        commands: Vec::new(),
        exit_code: 1,
    }
}

/// The launch item that started `pid` or one of its ancestors, when it is
/// defined by a property list in one of the launch item directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLaunchItem {
    pub label: String,
    pub plist: String,
    pub scope: Scope,
}

pub fn find_for_process(pid: pid_t, ancestors: &[pid_t]) -> Option<FoundLaunchItem> {
    let uid = sys::current_uid();
    let gui_domain = format!("gui/{uid}");
    let gui = launchctl_output(&["print", &gui_domain]).unwrap_or_default();
    let system = launchctl_output(&["print", "system"]).unwrap_or_default();
    let mut by_pid: HashMap<i32, (String, String)> = HashMap::new();
    for (label, maybe_pid) in rules::parse_services(&gui) {
        if let Some(service_pid) = maybe_pid {
            by_pid
                .entry(service_pid)
                .or_insert_with(|| (gui_domain.clone(), label));
        }
    }
    for (label, maybe_pid) in rules::parse_services(&system) {
        if let Some(service_pid) = maybe_pid {
            by_pid
                .entry(service_pid)
                .or_insert_with(|| ("system".to_owned(), label));
        }
    }
    let home = home_dir();
    for candidate in std::iter::once(pid).chain(ancestors.iter().copied()) {
        if candidate <= 1 {
            continue;
        }
        let Some((domain, label)) = by_pid.get(&candidate) else {
            continue;
        };
        let output = launchctl_output(&["print", &format!("{domain}/{label}")]).unwrap_or_default();
        let Some(plist) = rules::parse_item_path(&output) else {
            continue;
        };
        let Some(scope) = rules::scope_for_plist(&plist, &home) else {
            continue;
        };
        return Some(FoundLaunchItem {
            label: label.clone(),
            plist,
            scope,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_shell_arguments_only_when_needed() {
        assert_eq!(
            shell_quote("gui/501/io.github.alberba"),
            "gui/501/io.github.alberba"
        );
        assert_eq!(
            shell_quote("/Users/alice/Library/x.plist"),
            "/Users/alice/Library/x.plist"
        );
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn command_displays_are_exact_launchctl_invocations() {
        let spec = CommandSpec::new(vec![
            "bootstrap".to_owned(),
            "gui/501".to_owned(),
            "/Users/alice/Library/LaunchAgents/a.plist".to_owned(),
        ]);
        assert_eq!(
            spec.display,
            "launchctl bootstrap gui/501 /Users/alice/Library/LaunchAgents/a.plist"
        );
        assert_eq!(spec.argv.len(), 3);
    }
}
