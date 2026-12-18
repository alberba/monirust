//! `launch-items`: list launch agents and daemons, and disable or enable the
//! current user's launch agents without touching any file.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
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
codes, and so is a label that also exists in either protected scope even when
a user plist uses it. The home directory comes from the user database
(getpwuid(getuid())), not $HOME; if the user's LaunchAgents folder resolves
inside /System/Library or /Library, the command refuses (reason
untrusted_home, exit 3 or 4); if the home folder cannot be determined or
resolved it stops with reason home_unavailable, exit 1. Symlinks in
~/Library/LaunchAgents are ignored; in the root-owned folders they are followed
(macOS ships some Apple agents as links into its cryptexes), and a job loaded
from a cryptex counts as Apple's. Before changing a loaded job, `launchctl print
gui/<uid>/<label>` must report the user's plist as its path (canonicalised);
otherwise the change is refused with reason plist_mismatch. Disabling uses
launchd's override database, so `enable` restores the item.

JSON (--json), schema_version 1:
  launch-items: uid, items[] (fields above)
  disable|enable: dry_run, action, exit_code,
                  results[] label, plist, scope, status, reason, message,
                            commands[], applied_commands[], exit_code
                  status: disabled | enabled | refused | not_found | failed
                  reason: null | machine_wide | apple | plist_mismatch |
                          not_found | launchctl_failed |
                          disable_override_set | enable_override_set
                  commands[] are the planned commands; applied_commands[]
                  lists those that actually succeeded (empty with --dry-run).
                  If `disable` succeeds and `bootout` fails, status is failed,
                  reason is disable_override_set, the message says the disable
                  override is already in place and how to roll it back, and
                  applied_commands lists the commands that took effect.
  On a usage error: schema_version, error \"usage\", message.
  On an unsafe or unavailable home directory: schema_version,
  error \"refused\", reason (untrusted_home | home_unavailable), message.

Exit codes:
  0  list succeeded, or every change was done (or previewed with --dry-run)
  1  label not found, launchctl failed, or loaded plist mismatch
  2  usage error
  3  refused: machine-wide item (in /Library), or home inside /Library
  4  refused: Apple's item (in /System/Library), or home inside
     /System/Library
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct HomeError {
    exit_code: i32,
    /// `untrusted_home` when the folder resolves into a protected scope,
    /// `home_unavailable` when it cannot be determined or resolved.
    reason: &'static str,
    message: String,
}

fn verify_user_agents_dir(home: &str) -> Result<PathBuf, HomeError> {
    if home.is_empty() || !home.starts_with('/') {
        return Err(HomeError {
            exit_code: 1,
            reason: "home_unavailable",
            message: "cannot determine the current user's home directory".to_owned(),
        });
    }
    let trimmed = home.trim_end_matches('/');
    let dir = if trimmed.is_empty() {
        "/Library/LaunchAgents".to_owned()
    } else {
        format!("{trimmed}/Library/LaunchAgents")
    };
    let canonical = rules::canonical_path(Path::new(&dir)).ok_or_else(|| HomeError {
        exit_code: 1,
        reason: "home_unavailable",
        message: format!("cannot resolve user LaunchAgents directory {dir}"),
    })?;
    if let Some(root) = rules::protected_root_containing(&canonical) {
        let exit_code = if root.starts_with("/System/Library") {
            4
        } else {
            3
        };
        return Err(HomeError {
            exit_code,
            reason: "untrusted_home",
            message: format!(
                "refused: user LaunchAgents directory {} resolves inside protected scope {root}",
                canonical.display()
            ),
        });
    }
    Ok(canonical)
}

fn current_home() -> Result<String, HomeError> {
    let home = sys::home_dir(sys::current_uid()).ok_or_else(|| HomeError {
        exit_code: 1,
        reason: "home_unavailable",
        message: "cannot determine the current user's home directory from the user database"
            .to_owned(),
    })?;
    verify_user_agents_dir(&home)?;
    Ok(home)
}

fn home_refusal(json: bool, error: &HomeError) -> i32 {
    if json {
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("error", Json::string("refused")),
            ("reason", Json::string(error.reason)),
            ("message", Json::string(&error.message)),
        ]);
        crate::print_json(&output);
    } else {
        eprintln!("monirust-cli launch-items: {}", error.message);
    }
    error.exit_code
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
    let home = match current_home() {
        Ok(home) => home,
        Err(error) => return home_refusal(json, &error),
    };
    let uid = sys::current_uid();
    let listed = collect_items(&home, uid, all);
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
    applied_commands: Vec<String>,
    exit_code: i32,
}

fn mutate(action: Action, labels: &[String], dry_run: bool, json: bool) -> i32 {
    let home = match current_home() {
        Ok(home) => home,
        Err(error) => return home_refusal(json, &error),
    };
    let uid = sys::current_uid();
    let items = rules::discover(&home);
    let mut state = load_state(uid);
    let results = evaluate_mutations(action, labels, dry_run, &items, uid, &mut state, &home);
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
                    (
                        "applied_commands",
                        Json::array(result.applied_commands.iter().map(Json::string)),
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

fn evaluate_mutations(
    action: Action,
    labels: &[String],
    dry_run: bool,
    items: &[LaunchItem],
    uid: u32,
    state: &mut LaunchctlState,
    home: &str,
) -> Vec<ActionResult> {
    let mut results = Vec::new();
    for label in labels {
        let result = match rules::resolve(items, label) {
            Resolution::Allowed(item) => change_item(action, item, uid, state, dry_run, home),
            Resolution::Refused(refusal, item) => refused_result(item, refusal),
            Resolution::NotFound => not_found_result(label),
        };
        results.push(result);
    }
    results
}

fn change_item(
    action: Action,
    item: &LaunchItem,
    uid: u32,
    state: &mut LaunchctlState,
    dry_run: bool,
    home: &str,
) -> ActionResult {
    let target = format!("gui/{uid}/{}", item.label);
    let print_output = launchctl_output(&["print", &target]);
    let reported = print_output.as_deref().and_then(rules::parse_item_path);
    let loaded = state.gui_services.contains_key(&item.label) || print_output.is_some();
    if loaded
        && !reported
            .as_deref()
            .is_some_and(|path| rules::same_plist_path(path, &item.plist))
    {
        return loaded_mismatch_result(item, reported.as_deref(), home);
    }
    let domain = format!("gui/{uid}");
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
        applied_commands: Vec::new(),
        exit_code: 0,
    };
    if dry_run {
        return result;
    }
    let applied = match run_specs(&specs, run_command) {
        Ok(applied) => applied,
        Err(failure) => {
            let (reason, message) = failure_outcome(action, &item.label, &failure);
            result.status = "failed";
            result.reason = reason;
            result.message = message;
            result.applied_commands = failure.applied;
            result.exit_code = 1;
            return result;
        }
    };
    match action {
        Action::Disable => {
            state.gui_services.remove(&item.label);
        }
        Action::Enable => {
            state.gui_services.entry(item.label.clone()).or_insert(None);
        }
        Action::List => {}
    }
    result.applied_commands = applied;
    result
}

#[derive(Debug)]
struct SpecFailure {
    error: String,
    applied: Vec<String>,
}

fn run_specs(
    specs: &[CommandSpec],
    mut run: impl FnMut(&CommandSpec) -> Result<(), String>,
) -> Result<Vec<String>, SpecFailure> {
    let mut applied = Vec::new();
    for spec in specs {
        match run(spec) {
            Ok(()) => applied.push(spec.display.clone()),
            Err(error) => {
                return Err(SpecFailure { error, applied });
            }
        }
    }
    Ok(applied)
}

fn failure_outcome(
    action: Action,
    label: &str,
    failure: &SpecFailure,
) -> (Option<&'static str>, String) {
    if failure.applied.is_empty() {
        return (Some("launchctl_failed"), failure.error.clone());
    }
    let (reason, override_name, rollback) = match action {
        Action::Disable => (
            "disable_override_set",
            "disable override",
            format!("run `monirust-cli launch-items enable {label}` to roll it back"),
        ),
        Action::Enable => (
            "enable_override_set",
            "enable override",
            format!("run `monirust-cli launch-items disable {label}` to undo it"),
        ),
        Action::List => return (Some("launchctl_failed"), failure.error.clone()),
    };
    (
        Some(reason),
        format!(
            "{}; the {override_name} for '{label}' is already in place ({} succeeded), so {rollback}",
            failure.error,
            failure.applied.join("; ")
        ),
    )
}

fn loaded_mismatch_result(item: &LaunchItem, reported: Option<&str>, home: &str) -> ActionResult {
    let mut reason = "plist_mismatch";
    let mut exit_code = 1;
    if let Some(path) = reported {
        let protected = rules::scope_for_plist(path, home)
            .and_then(rules::refusal)
            .or_else(|| rules::is_apple_cryptex(path).then_some(Refusal::Apple))
            .or_else(|| {
                rules::canonical_path(Path::new(path)).and_then(|canonical| {
                    match rules::protected_root_containing(&canonical) {
                        Some(root) if root.starts_with("/System/Library") => Some(Refusal::Apple),
                        Some(_) => Some(Refusal::MachineWide),
                        None => None,
                    }
                })
            });
        if let Some(refusal) = protected {
            reason = refusal.id();
            exit_code = refusal.exit_code();
        }
    }
    let reported_text = reported.unwrap_or("an unknown source");
    ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: "refused",
        reason: Some(reason),
        message: format!(
            "refused: launchctl reports '{}' loaded from {reported_text}, not from {}; nothing was changed",
            item.label, item.plist
        ),
        commands: Vec::new(),
        applied_commands: Vec::new(),
        exit_code,
    }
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
        applied_commands: Vec::new(),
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
        applied_commands: Vec::new(),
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
    let Ok(home) = current_home() else {
        return None;
    };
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
        let scope = match rules::scope_for_plist(&plist, &home) {
            Some(scope) => scope,
            // Apple agents shipped in a cryptex report the cryptex path.
            None if rules::is_apple_cryptex(&plist) => {
                if domain.starts_with("system") {
                    Scope::SystemDaemon
                } else {
                    Scope::SystemAgent
                }
            }
            None => continue,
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
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempHome {
        root: PathBuf,
    }

    impl TempHome {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "monirust-cli-launch-items-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("Library/LaunchAgents")).expect("create fake home");
            TempHome { root }
        }

        fn agents(&self) -> PathBuf {
            self.root.join("Library/LaunchAgents")
        }

        fn text(&self) -> &str {
            self.root.to_str().expect("utf-8 temp home")
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn write_agent(home: &TempHome, filename: &str, label: &str) -> PathBuf {
        let path = home.agents().join(filename);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>Label</key><string>{label}</string>
    <key>Program</key><string>/bin/sleep</string>
    <key>ProgramArguments</key><array><string>/bin/sleep</string><string>300</string></array>
    <key>RunAtLoad</key><true/>
</dict></plist>
"#
        );
        fs::write(&path, xml).expect("write fake launch agent");
        path
    }

    fn empty_state() -> LaunchctlState {
        LaunchctlState {
            gui_services: BTreeMap::new(),
            gui_disabled: BTreeMap::new(),
            system_services: BTreeMap::new(),
            system_disabled: BTreeMap::new(),
        }
    }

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

    #[test]
    fn home_validation_rejects_protected_scopes_and_symlinks() {
        use std::os::unix::fs::symlink;

        assert_eq!(verify_user_agents_dir("/System").unwrap_err().exit_code, 4);
        assert_eq!(verify_user_agents_dir("/.").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("/Library").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("/").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("").unwrap_err().exit_code, 1);
        assert_eq!(
            verify_user_agents_dir("relative/home")
                .unwrap_err()
                .exit_code,
            1
        );
        let temp = TempHome::new();
        let canonical = verify_user_agents_dir(temp.text()).expect("temp home is valid");
        assert_eq!(canonical, temp.agents().canonicalize().expect("canonical"));

        let linked_library = TempHome::new();
        fs::remove_dir(linked_library.agents()).expect("remove empty agents dir");
        symlink("/Library/LaunchAgents", linked_library.agents()).expect("link to /Library");
        let error = verify_user_agents_dir(linked_library.text()).unwrap_err();
        assert_eq!(error.exit_code, 3);
        assert!(error.message.contains("/Library"), "{}", error.message);

        let linked_system = TempHome::new();
        fs::remove_dir(linked_system.agents()).expect("remove empty agents dir");
        symlink("/System/Library/LaunchAgents", linked_system.agents())
            .expect("link to /System/Library");
        let error = verify_user_agents_dir(linked_system.text()).unwrap_err();
        assert_eq!(error.exit_code, 4);
        assert!(
            error.message.contains("/System/Library"),
            "{}",
            error.message
        );
    }

    #[test]
    fn lists_and_previews_a_user_agent_from_a_home() {
        let home = TempHome::new();
        let label = format!("com.monirust.test.{}", std::process::id());
        write_agent(&home, "test.plist", &label);
        let uid = sys::current_uid();
        let listed = collect_items(home.text(), uid, false);
        let item = listed
            .iter()
            .find(|listed| listed.item.label == label)
            .expect("fake user agent is listed");
        assert_eq!(item.item.scope, Scope::UserAgent);
        assert_eq!(item.item.program.as_deref(), Some("/bin/sleep"));
        assert!(item.can_disable);
        let mut state = empty_state();
        let result = change_item(
            Action::Disable,
            &item.item,
            uid,
            &mut state,
            true,
            home.text(),
        );
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.status, "disabled");
        assert_eq!(
            result.commands,
            [format!("launchctl disable gui/{uid}/{label}")]
        );
        assert!(result.applied_commands.is_empty());
    }

    #[test]
    fn shadowed_labels_are_refused_without_commands() {
        let home = TempHome::new();
        let system_items = rules::discover_in("", &[Scope::SystemAgent, Scope::SystemDaemon]);
        if let Some(apple) = system_items.first() {
            write_agent(&home, "shadow-apple.plist", &apple.label);
            let items = rules::discover(home.text());
            let mut state = empty_state();
            let results = evaluate_mutations(
                Action::Disable,
                std::slice::from_ref(&apple.label),
                true,
                &items,
                sys::current_uid(),
                &mut state,
                home.text(),
            );
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].status, "refused");
            assert_eq!(results[0].reason, Some("apple"));
            assert_eq!(results[0].exit_code, 4);
            assert!(results[0].commands.is_empty());
            assert!(results[0].applied_commands.is_empty());
        }

        let local_items = rules::discover_in("", &[Scope::LocalAgent, Scope::LocalDaemon]);
        if let Some(local) = local_items
            .iter()
            .find(|item| !system_items.iter().any(|other| other.label == item.label))
        {
            let local_home = TempHome::new();
            write_agent(&local_home, "shadow-local.plist", &local.label);
            let items = rules::discover(local_home.text());
            let mut state = empty_state();
            let results = evaluate_mutations(
                Action::Disable,
                std::slice::from_ref(&local.label),
                true,
                &items,
                sys::current_uid(),
                &mut state,
                local_home.text(),
            );
            assert_eq!(results[0].status, "refused");
            assert_eq!(results[0].reason, Some("machine_wide"));
            assert_eq!(results[0].exit_code, 3);
            assert!(results[0].commands.is_empty());
        }
    }

    #[test]
    fn partial_failure_reports_the_disable_override_is_in_place() {
        let label = "com.monirust.test.partial";
        let specs = vec![
            CommandSpec::new(vec!["disable".to_owned(), format!("gui/501/{label}")]),
            CommandSpec::new(vec!["bootout".to_owned(), format!("gui/501/{label}")]),
        ];
        let mut calls = 0;
        let failure = run_specs(&specs, |spec| {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err(format!("`{}` failed: boom", spec.display))
            }
        })
        .expect_err("second command fails");
        assert_eq!(
            failure.applied,
            [format!("launchctl disable gui/501/{label}")]
        );
        let (reason, message) = failure_outcome(Action::Disable, label, &failure);
        assert_eq!(reason, Some("disable_override_set"));
        assert!(message.contains("disable override"), "{message}");
        assert!(message.contains("already in place"), "{message}");
        assert!(message.contains("launch-items enable"), "{message}");
        assert!(message.contains("bootout"), "{message}");

        let first_failure = run_specs(&specs, |spec| Err(format!("`{}` failed: no", spec.display)))
            .expect_err("first command fails");
        assert!(first_failure.applied.is_empty());
        let (reason, message) = failure_outcome(Action::Disable, label, &first_failure);
        assert_eq!(reason, Some("launchctl_failed"));
        assert!(!message.contains("already in place"), "{message}");

        let ok = run_specs(&specs, |_| Ok(())).expect("all commands succeed");
        assert_eq!(ok.len(), 2);

        let enable_specs = vec![
            CommandSpec::new(vec!["enable".to_owned(), format!("gui/501/{label}")]),
            CommandSpec::new(vec![
                "bootstrap".to_owned(),
                "gui/501".to_owned(),
                "/tmp/x".to_owned(),
            ]),
        ];
        let mut calls = 0;
        let failure = run_specs(&enable_specs, |_| {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err("boom".to_owned())
            }
        })
        .expect_err("bootstrap fails");
        let (reason, message) = failure_outcome(Action::Enable, label, &failure);
        assert_eq!(reason, Some("enable_override_set"));
        assert!(message.contains("enable override"), "{message}");
        assert!(message.contains("already in place"), "{message}");
    }

    #[test]
    fn loaded_plist_mismatch_is_refused_without_changes() {
        let home = TempHome::new();
        let label = "com.monirust.test.mismatch";
        write_agent(&home, "mismatch.plist", label);
        let items = rules::discover(home.text());
        let item = items.iter().find(|item| item.label == label).expect("item");
        let result =
            loaded_mismatch_result(item, Some("/Library/LaunchAgents/other.plist"), home.text());
        assert_eq!(result.status, "refused");
        assert_eq!(result.reason, Some("machine_wide"));
        assert_eq!(result.exit_code, 3);
        assert!(result.commands.is_empty());
        let result = loaded_mismatch_result(item, Some("/tmp/other.plist"), home.text());
        assert_eq!(result.status, "refused");
        assert_eq!(result.reason, Some("plist_mismatch"));
        assert_eq!(result.exit_code, 1);
        assert!(
            result.message.contains("nothing was changed"),
            "{}",
            result.message
        );
    }
}
