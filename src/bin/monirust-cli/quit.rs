//! `quit`: politely quit or force quit processes and groups, safely.

use std::collections::HashSet;

use libc::pid_t;
use monirust::group::Kind;
use monirust::monitor::{GroupId, Monitor, Needs};
use monirust::sys::{self, SignalError};
use monirust::terminate;

use crate::json::Json;
use crate::{ProcessRef, SCHEMA_VERSION, token};

pub const HELP: &str = "\
Usage: monirust-cli quit [--force] [--dry-run] [--json] <process>...
       monirust-cli quit [--force] [--dry-run] [--json] --group <name|bundle>

Without --force, a regular app is asked to quit the way its Quit menu item
does (an app request through AppKit, so it can save documents and its helpers
follow), reported as asked_to_quit; other processes receive SIGTERM. With
--force every target receives SIGKILL. With --group, if the group contains a
regular app the app is asked first and its other members are left to follow
it, reported as follows_app (they get no signal and may outlive the app);
otherwise every member is signalled.

A <process> must be the token printed by --json (PID:START_NS), so a reused
PID is never hit. A bare PID is accepted only with --dry-run.
--group <name|bundle> targets the one group with that name or, when app
groups share a name, the group with that bundle path (monirust-cli list --json
shows group names and bundles). If more than one group matches, the command
exits 2 with error ambiguous_group listing the matches. The macOS group is
always refused as a whole, and a group containing monirust-cli or one of its
ancestors (the shell, terminal or agent that launched it) is refused whole.

Safety:
  - refuses processes of another user;
  - refuses any process in the macOS group;
  - refuses monirust-cli itself;
  - refuses its ancestors (the shell, terminal and agent that launched it).
--dry-run checks every rule and prints what would happen without sending any
signal or asking any app to quit. Every result is reported per process:
quit, would_quit (only with --dry-run), asked_to_quit, follows_app,
already_gone (including zombies and stale tokens) or refused.

JSON (--json), schema_version 1:
  dry_run, force, exit_code
  results[]  token, pid, name, status (quit|would_quit|asked_to_quit|
             follows_app|already_gone|refused), reason, message, exit_code
  reason     null, bare_pid_requires_dry_run, other_user, macos_group,
             self_process, ancestor, zombie, token_mismatch, exited,
             changed, denied, signal_failed.
  On error: schema_version, error (usage|unknown_group|ambiguous_group),
             message.

Exit codes:
  0  every target quit, was asked to quit, or was already gone
  1  unexpected failure (technical error while signalling, or the system
     denied permission to signal an own process: reason denied / signal_failed)
  2  usage error (bad flags, missing target, unknown or ambiguous group)
  3  refused: bare PID without --dry-run
  4  refused: another user's process
  5  refused: process in the macOS group
  6  refused: monirust-cli itself, or a group containing monirust-cli
  7  refused: ancestor of monirust-cli, or a group containing an ancestor
When several processes are refused, the exit code is that of the first
refusal in the result order (processes in command-line order, then groups).

Recommended order for agents:
  unknown --json | candidates --json -> inspect <process> --json ->
  quit --dry-run <process> --json -> quit <token> --json.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    OtherUser,
    Denied,
    MacOsGroup,
    SelfProcess,
    Ancestor,
    BarePidWithoutDryRun,
}

impl Refusal {
    fn id(self) -> &'static str {
        match self {
            Refusal::OtherUser => "other_user",
            Refusal::Denied => "denied",
            Refusal::MacOsGroup => "macos_group",
            Refusal::SelfProcess => "self_process",
            Refusal::Ancestor => "ancestor",
            Refusal::BarePidWithoutDryRun => "bare_pid_requires_dry_run",
        }
    }

    fn exit_code(self) -> i32 {
        match self {
            Refusal::OtherUser => 4,
            Refusal::Denied => 1,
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
            Refusal::Denied => {
                format!("the system denied permission to signal PID {pid}")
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
    WouldQuit,
    AskedToQuit,
    /// A group member left alone because the group's app was asked to quit.
    FollowsApp,
    AlreadyGone,
    Refused,
}

impl Status {
    fn id(self) -> &'static str {
        match self {
            Status::Quit => "quit",
            Status::WouldQuit => "would_quit",
            Status::AskedToQuit => "asked_to_quit",
            Status::FollowsApp => "follows_app",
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
    name: String,
    kind: Kind,
    members: Vec<pid_t>,
}

/// Plain facts about a group for matching and testing without a live monitor.
#[derive(Debug, Clone)]
struct GroupInfo {
    id: GroupId,
    name: String,
    kind: Kind,
    bundle: Option<String>,
    members: Vec<pid_t>,
}

#[derive(Debug, Clone)]
struct Ready {
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    identity: sys::Identity,
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let json = args.iter().any(|arg| arg == "--json");
    let mut force = false;
    let mut dry_run = false;
    let mut group_names = Vec::new();
    let mut targets = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--dry-run" => dry_run = true,
            "--json" => {}
            "--group" => match args.next() {
                Some(name) if !name.is_empty() => group_names.push(name.clone()),
                _ => return crate::usage_error("quit", json, "--group needs a name", HELP),
            },
            other if other.starts_with("--group=") => {
                let name = &other["--group=".len()..];
                if name.is_empty() {
                    return crate::usage_error("quit", json, "--group needs a name", HELP);
                }
                group_names.push(name.to_owned());
            }
            other if other.starts_with('-') => {
                return crate::usage_error(
                    "quit",
                    json,
                    &format!("unknown option '{other}'"),
                    HELP,
                );
            }
            other => match ProcessRef::parse(other) {
                Ok(target) => targets.push(target),
                Err(message) => return crate::usage_error("quit", json, &message, HELP),
            },
        }
    }
    if targets.is_empty() && group_names.is_empty() {
        return crate::usage_error(
            "quit",
            json,
            "expected at least one <process> or --group <name>",
            HELP,
        );
    }

    let mut monitor = Monitor::new();
    let needs = Needs::NONE;
    monitor.refresh(needs);
    let groups = collect_groups(&monitor);
    let group_targets = match resolve_groups(&groups, &group_names) {
        Ok(groups) => groups,
        Err((code, message)) => return error(json, code, &message),
    };
    let safety = Safety::current();
    let mut results = Vec::new();

    for target in &targets {
        resolve_process(*target, dry_run, force, &safety, &monitor, &mut results);
    }
    for group in &group_targets {
        if let Some(refusal) = group_refusal(group, &safety) {
            results.push(refused_group(group, refusal));
            continue;
        }
        process_group(group, dry_run, force, &safety, &monitor, &mut results);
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
                .unwrap_or_else(|| "group".to_owned());
            let name = result.name.as_deref().unwrap_or("");
            println!("{label} {name}: {}", result.message);
        }
    }
    exit_code
}

fn collect_groups(monitor: &Monitor) -> Vec<GroupInfo> {
    let mut groups: Vec<GroupInfo> = monitor
        .groups()
        .map(|group| GroupInfo {
            id: group.id,
            name: group.name.clone(),
            kind: group.kind(),
            bundle: group.key.bundle().map(str::to_owned),
            members: group.members.clone(),
        })
        .collect();
    groups.sort_by_key(|group| group.id);
    groups
}

fn resolve_groups(
    groups: &[GroupInfo],
    names: &[String],
) -> Result<Vec<GroupTarget>, (&'static str, String)> {
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for name in names {
        let matched: Vec<&GroupInfo> = groups
            .iter()
            .filter(|group| &group.name == name || group.bundle.as_deref() == Some(name.as_str()))
            .collect();
        if matched.is_empty() {
            return Err(("unknown_group", format!("no group named \"{name}\"")));
        }
        if matched.len() > 1 {
            let list = matched
                .iter()
                .map(|group| match &group.bundle {
                    Some(bundle) => format!("{} {bundle}", crate::kind_id(group.kind)),
                    None => format!("{} (group \"{}\")", crate::kind_id(group.kind), group.name),
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Err((
                "ambiguous_group",
                format!(
                    "more than one group matches \"{name}\": {list}; pass a bundle path to choose one"
                ),
            ));
        }
        let group = matched[0];
        if !seen.insert(group.id) {
            continue;
        }
        let mut members = group.members.clone();
        members.sort_unstable();
        targets.push(GroupTarget {
            name: group.name.clone(),
            kind: group.kind,
            members,
        });
    }
    Ok(targets)
}

fn group_refusal(group: &GroupTarget, safety: &Safety) -> Option<Refusal> {
    if group.members.contains(&safety.pid) {
        Some(Refusal::SelfProcess)
    } else if group
        .members
        .iter()
        .any(|pid| safety.ancestors.contains(pid))
    {
        Some(Refusal::Ancestor)
    } else {
        None
    }
}

fn refused_group(group: &GroupTarget, refusal: Refusal) -> ResultEntry {
    let what = match refusal {
        Refusal::SelfProcess => "monirust-cli itself",
        Refusal::Ancestor => "an ancestor of monirust-cli",
        _ => "a protected process",
    };
    ResultEntry {
        token: None,
        pid: None,
        name: Some(group.name.clone()),
        status: Status::Refused,
        reason: Some(refusal.id().to_owned()),
        message: format!("refused: group \"{}\" contains {what}", group.name),
        exit_code: refusal.exit_code(),
    }
}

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
    let Some(ready) = check_ready(
        pid,
        token,
        name,
        tracked,
        &info,
        Kind::Other,
        safety,
        monitor,
        results,
    ) else {
        return;
    };
    act_ready(ready, dry_run, force, results);
}

#[allow(clippy::too_many_arguments)]
fn check_ready(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    tracked: &monirust::monitor::TrackedProcess,
    info: &sys::ShortInfo,
    fallback_kind: Kind,
    safety: &Safety,
    monitor: &Monitor,
    results: &mut Vec<ResultEntry>,
) -> Option<Ready> {
    if sys::identity(pid) != Some(tracked.identity) {
        results.push(already_gone(
            pid,
            token,
            name,
            "changed",
            "process changed state before it could be quit",
        ));
        return None;
    }
    let group_kind = monitor
        .group(tracked.group)
        .map_or(fallback_kind, |group| group.kind());
    let subject = Subject {
        pid,
        uid: info.uid,
        group_kind,
    };
    if let Some(refusal) = refusal(&subject, safety) {
        results.push(refused(pid, token, name, refusal));
        return None;
    }
    if info.zombie {
        results.push(already_gone(
            pid,
            token,
            name,
            "zombie",
            "zombie process already exited",
        ));
        return None;
    }
    Some(Ready {
        pid,
        token,
        name,
        identity: tracked.identity,
    })
}

fn act_ready(ready: Ready, dry_run: bool, force: bool, results: &mut Vec<ResultEntry>) {
    if dry_run {
        let message = if force {
            "would quit (SIGKILL)"
        } else if terminate::is_regular_app(ready.pid, ready.identity) {
            "would ask to quit (app)"
        } else {
            "would quit (SIGTERM)"
        };
        results.push(would_quit(ready.pid, ready.token, ready.name, message));
        return;
    }
    signal_or_ask(ready, force, results);
}

fn signal_or_ask(ready: Ready, force: bool, results: &mut Vec<ResultEntry>) {
    if !force && terminate::ask_app_to_quit(ready.pid, ready.identity) {
        results.push(asked_to_quit(
            ready.pid,
            ready.token,
            ready.name,
            "asked to quit (app)",
        ));
        return;
    }
    signal_process(
        ready.pid,
        ready.token,
        ready.name,
        ready.identity,
        force,
        results,
    );
}

fn process_group(
    group: &GroupTarget,
    dry_run: bool,
    force: bool,
    safety: &Safety,
    monitor: &Monitor,
    results: &mut Vec<ResultEntry>,
) {
    enum Member {
        Done(ResultEntry),
        Ready(Ready),
    }

    let mut outcomes = Vec::new();
    for &pid in &group.members {
        let Some(info) = sys::short_info(pid) else {
            outcomes.push(Member::Done(already_gone(
                pid,
                None,
                None,
                "exited",
                "process exited",
            )));
            continue;
        };
        let Some(tracked) = monitor.process(pid) else {
            outcomes.push(Member::Done(already_gone(
                pid,
                None,
                None,
                "exited",
                "process exited",
            )));
            continue;
        };
        let token = info.start_ns.map(|start| token(pid, start));
        let name = Some(tracked.name.clone());
        if sys::identity(pid) != Some(tracked.identity) {
            outcomes.push(Member::Done(already_gone(
                pid,
                token,
                name,
                "changed",
                "process changed state before it could be quit",
            )));
            continue;
        }
        let group_kind = monitor
            .group(tracked.group)
            .map_or(group.kind, |tracked_group| tracked_group.kind());
        let subject = Subject {
            pid,
            uid: info.uid,
            group_kind,
        };
        if let Some(refusal) = refusal(&subject, safety) {
            outcomes.push(Member::Done(refused(pid, token, name, refusal)));
            continue;
        }
        if info.zombie {
            outcomes.push(Member::Done(already_gone(
                pid,
                token,
                name,
                "zombie",
                "zombie process already exited",
            )));
            continue;
        }
        outcomes.push(Member::Ready(Ready {
            pid,
            token,
            name,
            identity: tracked.identity,
        }));
    }

    if dry_run {
        let any_app_to_ask = !force
            && outcomes.iter().any(|outcome| {
                matches!(
                    outcome,
                    Member::Ready(ready) if terminate::is_regular_app(ready.pid, ready.identity)
                )
            });
        for outcome in outcomes {
            match outcome {
                Member::Done(entry) => results.push(entry),
                Member::Ready(ready) => {
                    let message = if force {
                        "would quit (SIGKILL)"
                    } else if terminate::is_regular_app(ready.pid, ready.identity) {
                        "would ask to quit (app)"
                    } else if any_app_to_ask {
                        "would leave to follow the app"
                    } else {
                        "would quit (SIGTERM)"
                    };
                    results.push(would_quit(ready.pid, ready.token, ready.name, message));
                }
            }
        }
        return;
    }

    let mut asked = vec![false; outcomes.len()];
    let mut any_asked = false;
    if !force {
        // Ask regular apps first; if one is asked, helpers follow it and no
        // member gets a raw signal.
        for (index, outcome) in outcomes.iter().enumerate() {
            if let Member::Ready(ready) = outcome
                && terminate::ask_app_to_quit(ready.pid, ready.identity)
            {
                asked[index] = true;
                any_asked = true;
            }
        }
    }
    for (index, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Member::Done(entry) => results.push(entry),
            Member::Ready(ready) => {
                if any_asked {
                    let mut entry =
                        asked_to_quit(ready.pid, ready.token, ready.name, "asked to quit (app)");
                    if !asked[index] {
                        entry.status = Status::FollowsApp;
                        entry.message = "left to follow the app; it may outlive it".to_owned();
                    }
                    results.push(entry);
                } else {
                    signal_process(
                        ready.pid,
                        ready.token,
                        ready.name,
                        ready.identity,
                        force,
                        results,
                    );
                }
            }
        }
    }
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
            results.push(refused(pid, token, name, Refusal::Denied));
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

fn would_quit(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    message: &str,
) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::WouldQuit,
        reason: None,
        message: message.to_owned(),
        exit_code: 0,
    }
}

fn asked_to_quit(
    pid: pid_t,
    token: Option<String>,
    name: Option<String>,
    message: &str,
) -> ResultEntry {
    ResultEntry {
        token,
        pid: Some(pid),
        name,
        status: Status::AskedToQuit,
        reason: None,
        message: message.to_owned(),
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

fn error(json: bool, code: &'static str, message: &str) -> i32 {
    if json {
        crate::error_json(code, message);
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
            Refusal::Denied.exit_code(),
        ];
        assert_eq!(codes, [3, 4, 5, 6, 7, 1]);
        let unique: HashSet<_> = codes.into_iter().collect();
        assert_eq!(unique.len(), codes.len());
        for refusal in [
            Refusal::BarePidWithoutDryRun,
            Refusal::OtherUser,
            Refusal::MacOsGroup,
            Refusal::SelfProcess,
            Refusal::Ancestor,
            Refusal::Denied,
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

        let dry = would_quit(42, None, None, "would quit (SIGTERM)");
        assert_eq!(dry.status.id(), "would_quit");
        assert!(dry.message.starts_with("would quit"));

        let asked = asked_to_quit(42, None, None, "asked to quit (app)");
        assert_eq!(asked.status.id(), "asked_to_quit");
        assert_eq!(Status::FollowsApp.id(), "follows_app");
        assert_eq!(asked.exit_code, 0);

        let gone = already_gone(42, None, None, "zombie", "zombie process already exited");
        assert_eq!(gone.status.id(), "already_gone");
        assert_eq!(gone.reason.as_deref(), Some("zombie"));
        assert_eq!(gone.exit_code, 0);

        let refused_entry = refused(42, None, None, Refusal::OtherUser);
        assert_eq!(refused_entry.status.id(), "refused");
        assert_eq!(refused_entry.reason.as_deref(), Some("other_user"));
        assert_eq!(refused_entry.exit_code, 4);
        assert!(refused_entry.message.starts_with("refused:"));

        let denied = refused(42, None, None, Refusal::Denied);
        assert_eq!(denied.reason.as_deref(), Some("denied"));
        assert_eq!(denied.exit_code, 1);
    }

    #[test]
    fn groups_resolve_by_name_or_bundle_and_refuse_ambiguity() {
        let groups = vec![
            GroupInfo {
                id: 1,
                name: "X".to_owned(),
                kind: Kind::App,
                bundle: Some("/Applications/X.app".to_owned()),
                members: vec![10],
            },
            GroupInfo {
                id: 2,
                name: "X".to_owned(),
                kind: Kind::App,
                bundle: Some("/Users/me/Downloads/X.app".to_owned()),
                members: vec![11],
            },
            GroupInfo {
                id: 3,
                name: "node".to_owned(),
                kind: Kind::Other,
                bundle: None,
                members: vec![12, 13],
            },
        ];

        let (code, message) = resolve_groups(&groups, &["X".to_owned()]).unwrap_err();
        assert_eq!(code, "ambiguous_group");
        assert!(message.contains("/Applications/X.app"), "{message}");
        assert!(message.contains("/Users/me/Downloads/X.app"), "{message}");
        assert!(message.contains("bundle path"), "{message}");

        let selected = resolve_groups(&groups, &["/Users/me/Downloads/X.app".to_owned()]).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].name, "X");
        assert_eq!(selected[0].members, [11]);

        let standalone = resolve_groups(&groups, &["node".to_owned()]).unwrap();
        assert_eq!(standalone.len(), 1);
        assert_eq!(standalone[0].members, [12, 13]);

        let deduped = resolve_groups(&groups, &["node".to_owned(), "node".to_owned()]).unwrap();
        assert_eq!(deduped.len(), 1);

        let (code, _) = resolve_groups(&groups, &["missing".to_owned()]).unwrap_err();
        assert_eq!(code, "unknown_group");
    }

    #[test]
    fn groups_containing_self_or_ancestors_are_refused() {
        let safety = safety();
        let group = |members: &[pid_t]| GroupTarget {
            name: "Terminal".to_owned(),
            kind: Kind::App,
            members: members.to_vec(),
        };
        assert_eq!(
            group_refusal(&group(&[10, 100]), &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(
            group_refusal(&group(&[10, 200]), &safety),
            Some(Refusal::Ancestor)
        );
        assert_eq!(
            group_refusal(&group(&[200, 100]), &safety),
            Some(Refusal::SelfProcess)
        );
        assert_eq!(group_refusal(&group(&[10, 11]), &safety), None);

        let refused = refused_group(&group(&[10, 200]), Refusal::Ancestor);
        assert_eq!(refused.status.id(), "refused");
        assert_eq!(refused.reason.as_deref(), Some("ancestor"));
        assert_eq!(refused.exit_code, 7);
        assert!(refused.message.contains("Terminal"));
    }
}
