//! `launch-items`: list launch agents and daemons, and disable or enable the
//! current user's launch agents without touching any file.

use std::collections::HashMap;

use libc::pid_t;
use monirust::format::MISSING;
use monirust::launch_control::{self, Action, HomeError, current_home, launchctl_output};
use monirust::launch_items::{self as rules, Scope};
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
    signature_not_checked  the signature of the program could not be read
    temporary_directory  program path is under /tmp, /var/folders or similar
    downloads_directory  program path has a Downloads directory
    hidden_directory     program path has a hidden (dot) directory

disable <label> stops a user agent now and keeps it from starting again:
  launchctl disable gui/<uid>/<label>
  launchctl bootout gui/<uid>/<label>          (when currently loaded)
enable <label> undoes it:
  launchctl enable gui/<uid>/<label>
  launchctl bootstrap gui/<uid> <plist>          (when currently not loaded)
An item that is still stopping is waited for, up to 8 seconds; if it has not
stopped by then nothing is changed (reason still_stopping, exit 1). Success
means that launchd has it loaded afterwards.

Both accept --dry-run, which prints the exact launchctl commands and runs
none of them. Nothing on disk is edited or deleted. Only the current user's
agents in ~/Library/LaunchAgents can be changed; machine-wide items in
/Library and Apple's items in /System/Library are refused with distinct exit
codes, and so is a label that also exists in either protected scope even when
a user plist uses it. A label that is not a plain name (empty, with a slash, a
space or a control character, or starting with a dash) is refused with reason
unsafe_label, exit 5: launchctl would read X/anything as X. The home directory comes from the user database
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
                  reason: null | machine_wide | apple | unsafe_label | plist_mismatch |
                          not_found | launchctl_failed | still_stopping |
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
  1  label not found, launchctl failed, loaded plist mismatch, or item still
     stopping
  2  usage error
  3  refused: machine-wide item (in /Library), or home inside /Library
  4  refused: Apple's item (in /System/Library), or home inside
     /System/Library
  5  refused: label that is not a plain name
When several labels are given, the exit code is that of the first failure in
command-line order.

Recommended order for agents:
  inspect <process> --json -> launch-items --json ->
  launch-items disable --dry-run <label> --json ->
  launch-items disable <label> --json.
";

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

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let wants_json = args.iter().any(|arg| arg == "--json");
    let mut json = false;
    let mut dry_run = false;
    let mut all = false;
    let mut action = None;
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
            other if action.is_none() => match other {
                "disable" => action = Some(Action::Disable),
                "enable" => action = Some(Action::Enable),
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
        None => {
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
        Some(action) => {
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
    let scopes: &[Scope] = if all {
        &Scope::ALL
    } else {
        &[Scope::UserAgent, Scope::LocalAgent, Scope::LocalDaemon]
    };
    let listed = launch_control::list(&home, uid, scopes, |_| true);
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

fn mutate(action: Action, labels: &[String], dry_run: bool, json: bool) -> i32 {
    let results = match launch_control::change(action, labels, dry_run) {
        Ok(results) => results,
        Err(error) => return home_refusal(json, &error),
    };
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
