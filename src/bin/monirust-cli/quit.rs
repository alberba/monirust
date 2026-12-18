//! `quit`: politely quit or force quit processes and groups, safely.

use std::collections::HashSet;

use libc::pid_t;
use monirust::group::Kind;
use monirust::monitor::{Monitor, TrackedGroup};
use monirust::sys::{self, SignalError};

use crate::json::Json;
use crate::{ProcessRef, SCHEMA_VERSION, token};

pub const HELP: &str = "\
Usage: monirust-cli quit [--force] [--dry-run] [--json] <process>... 
       monirust-cli quit [--force] [--dry-run] [--json] --group <name>

Quits processes politely (SIGTERM) or, with --force, immediately (SIGKILL).
A <process> must be the token printed by --json (PID:START_NS), so a reused
PID is never hit. A bare PID is accepted only with --dry-run.
--group <name> targets every current process in the named group
(monirust-cli list --json shows group names); the macOS group is always
refused as a whole.

Safety:
  - refuses processes of another user;
  - refuses any process in the macOS group;
  - refuses monirust-cli itself;
  - refuses its ancestors (the shell, terminal and agent that launched it).
--dry-run checks every rule and prints what would happen without sending any
signal. Every result is reported per process: quit, already_gone (including
zombies and stale tokens) or refused.

JSON (--json), schema_version 1:
  dry_run, force, exit_code
  results[]  token, pid, name, status (quit|already_gone|refused), reason,
             message, exit_code
  reason     null, bare_pid_requires_dry_run, other_user, macos_group,
             self_process, ancestor, zombie, token_mismatch, exited,
             changed, signal_failed.

Exit codes:
  0  every target quit or was already gone
  1  unexpected failure (technical error while signalling)
  2  usage error (bad flags, missing target, unknown group)
  3  refused: bare PID without --dry-run
  4  refused: another user's process
  5  refused: process in the macOS group
  6  refused: monirust-cli itself
  7  refused: ancestor of monirust-cli
When several processes are refused, the exit code is that of the first
refusal in the result order (processes in command-line order, then groups).

Recommended order for agents:
  unknown --json | candidates --json -> inspect <process> --json ->
  quit --dry-run <process> --json -> quit <token> --json.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    OtherUser,
    MacOsGroup,
    SelfProcess,
    Ancestor,
    BarePidWithoutDryRun,
}

impl Refusal {
    fn id(self) -> &'static str {
        match self {
            Refusal::OtherUser => "other_user",
            Refusal::MacOsGroup => "macos_group",
            Refusal::SelfProcess => "self_process",
            Refusal::Ancestor => "ancestor",
            Refusal::BarePidWithoutDryRun => "bare_pid_requires_dry_run",
        }
    }

    fn exit_code(self) -> i32 {
        match self {
            Refusal::OtherUser => 4,
            Refusal::MacOsGroup => 5,
            Refusal::SelfProcess => 6,
            Refusal::Ancestor => 7,
            Refusal::BarePidWithoutDryRun => 3,
        }
    }

    fn message(self, pid: pid_t) -> String {
        match self {
            Refusal::OtherUser => {
                format!("PID {pid} belongs to another user")
            }
            Refusal::MacOsGroup => {
                format!("PID {pid} belongs to the macOS group")
            }
            Refusal::SelfProcess => {
                format!("PID {pid} is monirust-cli itself")
            }
            Refusal::Ancestor => {
                format!("PID {pid} is an ancestor of monirust-cli")
            }
            Refusal::BarePidWithoutDryRun => format!(
                "bare PID {pid} is accepted only with --dry-run; use the token from --json output"
            ),
        }
    }
}

/// The facts about a process that the refusal rules need.
struct Subject {
    pid: pid_t,
    uid: u32,
    group_kind: Kind,
}

/// Who is asking: monirust-cli itself, its user and its ancestors.
struct Safety {
    uid: u32,
    pid: pid_t,
    ancestors: HashSet<pid_t>,
}

impl Safety {
    fn current() -> Self {
        let pid = std::process::id() as pid_t;
        let mut ancestors = HashSet::new();
        let mut next = sys::short_info(pid).map_or(0, |info| info.ppid);
        while next > 1 && ancestors.insert(next) {
            next = sys::short_info(next).map_or(0, |info| info.ppid);
        }
        Safety {
            uid: sys::current_uid(),
            pid,
            ancestors,
        }
    }
}

/// Returns why `subject` may not be signalled, in precedence order.
fn refusal(subject: &Subject, safety: &Safety) -> Option<Refusal> {
    if subject.pid == safety.pid {
        Some(Refusal::SelfProcess)
    } else if safety.ancestors.contains(&subject.pid) {
        Some(Refusal::Ancestor)
    } else if subject.pid <= 1 || subject.group_kind == Kind::System {
        Some(Refusal::MacOsGroup)
    } else if subject.uid != safety.uid {
        Some(Refusal::OtherUser)
    } else {
        None
    }
}

fn bare_pid_refusal(target: &ProcessRef, dry_run: bool) -> Option<Refusal> {
    (target.is_bare() && !dry_run).then_some(Refusal::BarePidWithoutDryRun)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Quit,
    AlreadyGone,
    Refused,
}

impl Status {
    fn id(self) -> &'static str {
        match self {
            Status::Quit => "quit",
            Status::AlreadyGone => "already_gone",
            Status::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone)]
struct ResultEntry {
    token: Option<String>,
    pid: Option<pid_t>,
    name: Option<String>,
    status: Status,
    reason: Option<String>,
    message: String,
    exit_code: i32,
}

#[derive(Debug, Clone)]
struct GroupTarget {
    kind: Kind,
    members: Vec<pid_t>,
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let mut force = false;
    let mut dry_run = false;
    let mut json = false;
    let mut group_names = Vec::new();
    let mut targets = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "--group" => match args.next() {
                Some(name) if !name.is_empty() => group_names.push(name.clone()),
                _ => return usage(json, "--group needs a name"),
            },
            other if other.starts_with("--group=") => {
                let name = &other["--group=".len()..];
                if name.is_empty() {
                    return usage(json, "--group needs a name");
                }
                group_names.push(name.to_owned());
            }
            other if other.starts_with('-') => {
                return usage(json, &format!("unknown option '{other}'"));
            }
            other => match ProcessRef::parse(other) {
                Ok(target) => targets.push(target),
                Err(message) => return usage(json, &message),
            },
        }
    }
    if targets.is_empty() && group_names.is_empty() {
        return usage(json, "expected at least one <process> or --group <name>");
    }

    let mut monitor = Monitor::new();
    monitor.refresh();
    let group_targets = match resolve_groups(&monitor, &group_names) {
        Ok(groups) => groups,
        Err(message) => return error(json, "unknown_group", &message),
    };
    let safety = Safety::current();
    let mut results = Vec::new();

    for target in &targets {
        resolve_process(*target, dry_run, force, &safety, &monitor, &mut results);
    }
    for group in &group_targets {
        for &pid in &group.members {
            resolve_group_member(
                pid,
                group.kind,
                dry_run,
                force,
                &safety,
                &monitor,
                &mut results,
            );
        }
    }

    let exit_code = results
        .iter()
        .find(|result| result.exit_code != 0)
        .map_or(0, |result| result.exit_code);

    if json {
        let items = results
            .iter()
            .map(|result| {
                Json::object([
                    ("token", Json::opt_string(result.token.clone())),
                    (
                        "pid",
                        result
                            .pid
                            .map_or(Json::Null, |pid| Json::Int(i64::from(pid))),
                    ),
                    ("name", Json::opt_string(result.name.clone())),
                    ("status", Json::string(result.status.id())),
                    ("reason", Json::opt_string(result.reason.clone())),
                    ("message", Json::string(&result.message)),
                    ("exit_code", Json::Int(i64::from(result.exit_code))),
                ])
            })
            .collect::<Vec<_>>();
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("dry_run", Json::Bool(dry_run)),
            ("force", Json::Bool(force)),
            ("exit_code", Json::Int(i64::from(exit_code))),
            ("results", Json::Array(items)),
        ]);
        crate::print_json(&output);
    } else {
        for result in &results {
            let label = result
                .token
                .clone()
                .or_else(|| result.pid.map(|pid| pid.to_string()))
                .unwrap_or_else(|| "?".to_owned());
            let name = result.name.as_deref().unwrap_or("");
            println!("{label} {name}: {}", result.message);
        }
    }
    exit_code
}

fn resolve_groups(monitor: &Monitor, names: &[String]) -> Result<Vec<GroupTarget>, String> {
    let mut groups = Vec::new();
    let mut seen = HashSet::new();
    for name in names {
        let mut matched: Vec<&TrackedGroup> = monitor
            .groups()
            .filter(|group| &group.name == name)
            .collect();
        if matched.is_empty() {
            return Err(format!("no group named \"{name}\""));
        }
        matched.sort_by_key(|group| group.id);
        for group in matched {
            if !seen.insert(group.id) {
                continue;
            }
            let mut members = group.members.clone();
            members.sort_unstable();
            groups.push(GroupTarget {
                kind: group.kind(),
                members,
            });
        }
    }
    Ok(groups)
}

#[allow(clippy::too_many_arguments)]
fn resolve_process(
    target: ProcessRef,
    dry_run: bool,
    force: bool,
    safety: &Safety,
    monitor: &Monitor,
    results: &mut Vec<ResultEntry>,
) {
    let pid = target.pid;
    let info = sys::short_info(pid);
    let tracked = monitor.process(pid);
    let name = tracked
        .map(|process| process.name.clone())
        .or_else(|| info.as_ref().map(|info| info.name.clone()));

    if let Some(refusal) = bare_pid_refusal(&target, dry_run) {
        results.push(refused(pid, token_from(pid, info.as_ref()), name, refusal));
        return;
    }
    let Some(info) = info else {
        results.push(already_gone(pid, None, name, "exited", "process exited"));
        return;
    };
    let token = info.start_ns.map(|start| token(pid, start));
    if let Some(expected) = target.start_ns
        && info.start_ns != Some(expected)
    {
        results.push(already_gone(
            pid,
            token,
            name,
            "token_mismatch",
            "process exited or PID was reused",
        ));
        return;
    }
    let Some(tracked) = tracked else {
        results.push(already_gone(
            pid,
            token,
            name,
            "exited",
            "process was not present in the snapshot",
        ));
        return;
    };
    if sys::identity(pid) != Some(tracked.identity) {
        results.push(already_gone(
            pid,
            token,
            name,
            "changed",
            "process changed state before it could be quit",
        ));
        return;
    }
    let group_kind = monitor
        .group(tracked.group)
        .map_or(Kind::Other, |group| group.kind());
    let subject = Subject {
        pid,
        uid: info.uid,
        group_kind,
    };
    if let Some(refusal) = refusal(&subject, safety) {
        results.push(refused(pid, token, name, refusal));
        return;
    }
    if info.zombie {
        results.push(already_gone(
            pid,
            token,
            name,
            "zombie",
            "zombie process already exited",
        ));
        return;
    }
    if dry_run {
        results.push(would_quit(pid, token, name, force));
        return;
    }
    signal_process(pid, token, name, tracked.identity, force, results);
}

#[allow(clippy::too_many_arguments)]
fn resolve_group_member(
    pid: pid_t,
    target_kind: Kind,
    dry_run: bool,
    force: bool,
    safety: &Safety,
    monitor: &Monitor,
    results: &mut Vec<ResultEntry>,
) {
    let Some(info) = sys::short_info(pid) else {
        results.push(already_gone(pid, None, None, "exited", "process exited"));
        return;
    };
    let Some(tracked) = monitor.process(pid) else {
        results.push(already_gone(pid, None, None, "exited", "process exited"));
        return;
    };
    let token = info.start_ns.map(|start| token(pid, start));
    let name = Some(tracked.name.clone());
    if sys::identity(pid) != Some(tracked.identity) {
        results.push(already_gone(
            pid,
            token,
            name,
            "changed",
            "process changed state before it could be quit",
        ));
        return;
    }
    let group_kind = monitor
        .group(tracked.group)
        .map_or(target_kind, |group| group.kind());
    let subject = Subject {
        pid,
        uid: info.uid,
        group_kind,
    };
    if let Some(refusal) = refusal(&subject, safety) {
        results.push(refused(pid, token, name, refusal));
        return;
    }
    if info.zombie {
        results.push(already_gone(
            pid,
            token,
            name,
            "zombie",
            "zombie process already exited",
        ));
        return;
    }
    if dry_run {
        results.push(would_quit(pid, token, name, force));
        return;
    }
    signal_process(pid, token, name, tracked.identity, force, results);
}

fn signal_process(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    identity: sys::Identity,
    force: bool,
    results: &mut Vec<ResultEntry>,
) {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    match sys::signal(pid, identity, signal) {
        Ok(()) => results.push(quit(pid, token, name, force)),
        Err(SignalError::Gone) => {
            results.push(already_gone(pid, token, name, "exited", "process exited"));
        }
        Err(SignalError::Denied) => {
            results.push(refused(pid, token, name, Refusal::OtherUser));
        }
        Err(SignalError::Other(code)) => results.push(ResultEntry {
            token,
            pid: Some(pid),
            name,
            status: Status::Refused,
            reason: Some("signal_failed".to_owned()),
            message: format!("refused: could not signal process (error {code})"),
            exit_code: 1,
        }),
    }
}

fn signal_name(force: bool) -> &'static str {
    if force { "SIGKILL" } else { "SIGTERM" }
}

fn token_from(pid: pid_t, info: Option<&sys::ShortInfo>) -> Option<String> {
    info.and_then(|info| info.start_ns)
        .map(|start| token(pid, start))
}

fn quit(pid: pid_t, token: Option<String>, name: Option<String>, force: bool) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::Quit,
        reason: None,
        message: format!("quit ({})", signal_name(force)),
        exit_code: 0,
    }
}

fn would_quit(pid: pid_t, token: Option<String>, name: Option<String>, force: bool) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::Quit,
        reason: None,
        message: format!("would quit ({})", signal_name(force)),
        exit_code: 0,
    }
}

fn already_gone(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    reason: &str,
    detail: &str,
) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::AlreadyGone,
        reason: Some(reason.to_owned()),
        message: format!("already gone ({detail})"),
        exit_code: 0,
    }
}

fn refused(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    refusal: Refusal,
) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::Refused,
        reason: Some(refusal.id().to_owned()),
        message: format!("refused: {}", refusal.message(pid)),
        exit_code: refusal.exit_code(),
    }
}

fn usage(json: bool, message: &str) -> i32 {
    if json {
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("error", Json::string("usage")),
            ("message", Json::string(message)),
        ]);
        crate::print_json(&output);
    } else {
        eprintln!("monirust-cli quit: {message}\n\n{HELP}");
    }
    2
}

fn error(json: bool, code: &'static str, message: &str) -> i32 {
    if json {
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("error", Json::string(code)),
            ("message", Json::string(message)),
        ]);
        crate::print_json(&output);
    } else {
        eprintln!("monirust-cli quit: {message}");
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn safety() -> Safety {
        Safety {
            uid: 501,
            pid: 100,
            ancestors: HashSet::from([200, 300]),
        }
    }

    fn subject(pid: pid_t, uid: u32, group_kind: Kind) -> Subject {
        Subject {
            pid,
            uid,
            group_kind,
        }
    }

    #[test]
    fn refuses_every_forbidden_target() {
        let safety = safety();
        assert_eq!(
            refusal(&subject(100, 501, Kind::Other), &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(
            refusal(&subject(200, 501, Kind::Other), &safety),
            Some(Refusal::Ancestor)
        );
        assert_eq!(
            refusal(&subject(300, 501, Kind::App), &safety),
            Some(Refusal::Ancestor)
        );
        assert_eq!(
            refusal(&subject(400, 501, Kind::System), &safety),
            Some(Refusal::MacOsGroup)
        );
        assert_eq!(
            refusal(&subject(1, 0, Kind::Other), &safety),
            Some(Refusal::MacOsGroup)
        );
        assert_eq!(
            refusal(&subject(500, 0, Kind::Other), &safety),
            Some(Refusal::OtherUser)
        );
        // A root process in the macOS group is refused as the macOS group.
        assert_eq!(
            refusal(&subject(406, 0, Kind::System), &safety),
            Some(Refusal::MacOsGroup)
        );
        // This user's ordinary app and standalone processes are allowed.
        assert_eq!(refusal(&subject(600, 501, Kind::App), &safety), None);
        assert_eq!(refusal(&subject(601, 501, Kind::Other), &safety), None);
    }

    #[test]
    fn refusal_exit_codes_are_distinct() {
        let codes = [
            Refusal::BarePidWithoutDryRun.exit_code(),
            Refusal::OtherUser.exit_code(),
            Refusal::MacOsGroup.exit_code(),
            Refusal::SelfProcess.exit_code(),
            Refusal::Ancestor.exit_code(),
        ];
        assert_eq!(codes, [3, 4, 5, 6, 7]);
        let unique: HashSet<_> = codes.into_iter().collect();
        assert_eq!(unique.len(), codes.len());
        for refusal in [
            Refusal::BarePidWithoutDryRun,
            Refusal::OtherUser,
            Refusal::MacOsGroup,
            Refusal::SelfProcess,
            Refusal::Ancestor,
        ] {
            assert!(!refusal.id().is_empty());
            assert!(refusal.message(42).contains("42"));
        }
    }

    #[test]
    fn bare_pids_are_only_allowed_in_dry_run() {
        let bare = ProcessRef {
            pid: 42,
            start_ns: None,
        };
        let token = ProcessRef {
            pid: 42,
            start_ns: Some(123),
        };
        assert_eq!(
            bare_pid_refusal(&bare, false),
            Some(Refusal::BarePidWithoutDryRun)
        );
        assert_eq!(bare_pid_refusal(&bare, true), None);
        assert_eq!(bare_pid_refusal(&token, false), None);
        assert_eq!(bare_pid_refusal(&token, true), None);
    }

    #[test]
    fn result_shapes_have_stable_statuses_and_codes() {
        let quit_entry = quit(42, Some("42:1".to_owned()), Some("node".to_owned()), false);
        assert_eq!(quit_entry.status.id(), "quit");
        assert_eq!(quit_entry.exit_code, 0);
        assert!(quit_entry.message.contains("SIGTERM"));

        let forced = quit(42, None, None, true);
        assert!(forced.message.contains("SIGKILL"));

        let dry = would_quit(42, None, None, false);
        assert_eq!(dry.status.id(), "quit");
        assert!(dry.message.starts_with("would quit"));

        let gone = already_gone(42, None, None, "zombie", "zombie process already exited");
        assert_eq!(gone.status.id(), "already_gone");
        assert_eq!(gone.reason.as_deref(), Some("zombie"));
        assert_eq!(gone.exit_code, 0);

        let refused = refused(42, None, None, Refusal::OtherUser);
        assert_eq!(refused.status.id(), "refused");
        assert_eq!(refused.reason.as_deref(), Some("other_user"));
        assert_eq!(refused.exit_code, 4);
        assert!(refused.message.starts_with("refused:"));
    }
}
