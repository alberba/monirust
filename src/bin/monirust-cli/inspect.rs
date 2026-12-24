//! `inspect`: everything known about one process.

use std::collections::HashSet;
use std::time::Duration;

use libc::pid_t;
use monirust::format::{self, MISSING};
use monirust::group::{self, Kind};
use monirust::known;
use monirust::manual;
use monirust::monitor::{Monitor, Needs, TrackedProcess};
use monirust::signature::{self, Signature};
use monirust::sys;
use monirust::texts;

use crate::json::Json;
use crate::{
    ProcessRef, SCHEMA_VERSION, kind_id, percent_json, signature_json, signature_text,
    token_and_time, utc_time,
};

pub const HELP: &str = "\
Usage: monirust-cli inspect <process> [--json]

Samples the process for one second and prints everything monirust knows:
identity, ancestors up to launchd, responsible process/app, owning group,
user, path, arguments, start time, code signature, usage, the launch item
that started it and, for a macOS process, what it does. <process> may be a token from --json (PID:START_NS) or a bare
PID; a token fails if the PID was reused.

JSON (--json), schema_version 1:
  process
    token, pid, ppid, name, path, uid, user, start_time, zombie
    identity    unique_id, version
    group       name, kind (app|system|other), bundle
    responsible {pid, token, name, path, group} or null
    arguments   [string] or null when the kernel refuses them
    signature   {kind, name, team} or null (kind as in `unknown --help`)
    usage       cpu_percent, memory_bytes (null when macOS does not disclose)
    ancestors[] token, pid, ppid, name, path, uid, user, start_time, zombie
                (parent first, up to and including launchd)
    launch_item {label, plist, scope} or null (scope as in launch-items --help)
    area        what a macOS process works on, as in `list`; null for others
    explanation {text, source, reference} or null when not known or not
                Apple's; source is monirust (our words) or manual (quoted from
                the system manual, only for the macOS group), reference is
                where it was read
  On a missing or stale process: error \"not_found\", pid, message.
  On a usage error: schema_version, error \"usage\", message.

Exit codes:
  0  found
  1  process not found, or its PID now belongs to another process
  2  usage error

Recommended order for agents:
  unknown | candidates -> inspect <process> -> quit --dry-run <process> -> quit <process>.
";

struct Ancestor {
    pid: pid_t,
    ppid: pid_t,
    name: String,
    path: Option<String>,
    uid: u32,
    user: Option<String>,
    start_ns: Option<u64>,
    zombie: bool,
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let json = args.iter().any(|arg| arg == "--json");
    let mut target_text: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            other if other.starts_with('-') => {
                return crate::usage_error(
                    "inspect",
                    json,
                    &format!("unknown option '{other}'"),
                    HELP,
                );
            }
            other => {
                if target_text.is_some() {
                    return crate::usage_error(
                        "inspect",
                        json,
                        "exactly one <process> is expected",
                        HELP,
                    );
                }
                target_text = Some(other);
            }
        }
    }
    let Some(target_text) = target_text else {
        return crate::usage_error("inspect", json, "missing <process>", HELP);
    };
    let target = match ProcessRef::parse(target_text) {
        Ok(target) => target,
        Err(message) => return crate::usage_error("inspect", json, &message, HELP),
    };
    let pid = target.pid;

    let initial = match sys::short_info(pid) {
        Some(info) if target.matches(&info) => info,
        Some(_) => {
            return not_found(
                json,
                pid,
                &format!(
                    "PID {pid} is no longer the process that token names (PID reused or process exited)"
                ),
            );
        }
        None => {
            return not_found(json, pid, &format!("process {pid} not found"));
        }
    };

    let mut monitor = Monitor::new();
    let needs = Needs {
        cpu: true,
        memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh(needs);

    let info = match sys::short_info(pid) {
        Some(info) if info.start_ns == initial.start_ns && target.matches(&info) => info,
        _ => {
            return not_found(
                json,
                pid,
                &format!("process {pid} exited while it was being inspected"),
            );
        }
    };
    let Some(tracked) = monitor.process(pid) else {
        return not_found(
            json,
            pid,
            &format!("process {pid} exited while it was being inspected"),
        );
    };
    let Some(group) = monitor.group(tracked.group) else {
        return not_found(json, pid, &format!("process {pid} is no longer tracked"));
    };

    let path = tracked.path.clone();
    let area = tracked
        .project
        .and_then(|id| monitor.project(id))
        .and_then(|project| project.area())
        .map(|area| area.name().to_string());
    let explanation = explanation(tracked, group.kind());
    let signature: Option<Signature> = path.as_deref().and_then(|path| {
        let code = group::bundle_path(path).unwrap_or(path);
        signature::classify(code)
    });
    let arguments = sys::arguments(pid);
    let identity = sys::identity(pid);
    let user = sys::user_name(info.uid);
    let responsible = sys::responsible_pid(pid).and_then(|responsible_pid| {
        let responsible_info = sys::short_info(responsible_pid)?;
        let responsible_path = sys::path(responsible_pid);
        let name = responsible_path
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .filter(|name| !name.is_empty())
            .map_or_else(|| responsible_info.name.clone(), str::to_owned);
        let group_name = monitor
            .process(responsible_pid)
            .and_then(|process| monitor.group(process.group))
            .map(|group| group.name.to_string());
        Some((
            responsible_pid,
            responsible_info.start_ns,
            name,
            responsible_path,
            group_name,
        ))
    });
    let ancestors = collect_ancestors(info.ppid);
    let ancestor_pids: Vec<pid_t> = ancestors.iter().map(|ancestor| ancestor.pid).collect();
    let launch_item = crate::launch_items::find_for_process(pid, &ancestor_pids);
    let token_json = info
        .start_ns
        .map_or(Json::Null, |start| Json::string(crate::token(pid, start)));
    let start_json = info
        .start_ns
        .map_or(Json::Null, |start| Json::string(utc_time(start)));
    let token_text = info.start_ns.map(|start| crate::token(pid, start));
    let start_text = info.start_ns.map(utc_time);

    if json {
        let process = Json::object([
            ("token", token_json),
            ("pid", Json::Int(i64::from(pid))),
            ("ppid", Json::Int(i64::from(info.ppid))),
            ("name", Json::string(&tracked.name)),
            ("path", Json::opt_string(path.clone())),
            ("uid", Json::UInt(u64::from(info.uid))),
            ("user", Json::opt_string(user.clone())),
            ("start_time", start_json),
            ("zombie", Json::Bool(info.zombie)),
            (
                "identity",
                identity.map_or(Json::Null, |identity| {
                    Json::object([
                        ("unique_id", Json::UInt(identity.unique_id)),
                        ("version", Json::Int(i64::from(identity.version))),
                    ])
                }),
            ),
            (
                "group",
                Json::object([
                    ("name", Json::string(&*group.name)),
                    ("kind", Json::string(kind_id(group.kind()))),
                    (
                        "bundle",
                        Json::opt_string(group.key.bundle().map(str::to_owned)),
                    ),
                ]),
            ),
            (
                "responsible",
                responsible.map_or(Json::Null, |(rpid, rstart, name, rpath, rgroup)| {
                    let (rtoken, _) = token_and_time(rpid, rstart);
                    Json::object([
                        ("pid", Json::Int(i64::from(rpid))),
                        ("token", rtoken),
                        ("name", Json::string(name)),
                        ("path", Json::opt_string(rpath)),
                        ("group", Json::opt_string(rgroup)),
                    ])
                }),
            ),
            (
                "arguments",
                arguments.clone().map_or(Json::Null, |args| {
                    Json::array(args.into_iter().map(Json::Str))
                }),
            ),
            (
                "signature",
                signature.as_ref().map_or(Json::Null, signature_json),
            ),
            (
                "usage",
                Json::object([
                    ("cpu_percent", percent_json(tracked.cpu)),
                    ("memory_bytes", Json::opt_u64(tracked.memory)),
                ]),
            ),
            (
                "ancestors",
                Json::array(ancestors.iter().map(|ancestor| {
                    let (atoken, atime) = token_and_time(ancestor.pid, ancestor.start_ns);
                    Json::object([
                        ("token", atoken),
                        ("pid", Json::Int(i64::from(ancestor.pid))),
                        ("ppid", Json::Int(i64::from(ancestor.ppid))),
                        ("name", Json::string(&ancestor.name)),
                        ("path", Json::opt_string(ancestor.path.clone())),
                        ("uid", Json::UInt(u64::from(ancestor.uid))),
                        ("user", Json::opt_string(ancestor.user.clone())),
                        ("start_time", atime),
                        ("zombie", Json::Bool(ancestor.zombie)),
                    ])
                })),
            ),
            (
                "launch_item",
                launch_item.as_ref().map_or(Json::Null, |item| {
                    Json::object([
                        ("label", Json::string(&item.label)),
                        ("plist", Json::string(&item.plist)),
                        ("scope", Json::string(item.scope.id())),
                    ])
                }),
            ),
            ("area", Json::opt_string(area)),
            (
                "explanation",
                explanation.map_or(Json::Null, |explanation| {
                    Json::object([
                        ("text", Json::string(explanation.text)),
                        ("source", Json::string(explanation.source)),
                        ("reference", Json::string(explanation.reference)),
                    ])
                }),
            ),
        ]);
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("process", process),
        ]);
        crate::print_json(&output);
        return 0;
    }

    println!(
        "PID:         {pid}\nToken:       {}\nName:        {}\nPath:        {}\nUser:        {}\nParent:      {}\nStarted:     {}\nZombie:      {}\nIdentity:    {}\nGroup:       {} [{}]{}",
        token_text.as_deref().unwrap_or(MISSING),
        tracked.name,
        path.as_deref().unwrap_or(MISSING),
        user.as_deref().unwrap_or(MISSING),
        info.ppid,
        start_text.as_deref().unwrap_or(MISSING),
        if info.zombie { "yes" } else { "no" },
        identity.map_or_else(
            || MISSING.to_owned(),
            |identity| format!("{} version {}", identity.unique_id, identity.version)
        ),
        group.name,
        kind_id(group.kind()),
        group
            .key
            .bundle()
            .map_or_else(String::new, |bundle| format!(" {bundle}")),
    );
    let of_macos = area.is_some();
    if let Some(area) = area {
        println!("Area:        {area}");
    }
    if of_macos || explanation.is_some() {
        println!(
            "Does:        {}",
            explanation.map_or_else(
                || "not known".to_owned(),
                |explanation| match explanation.source {
                    MANUAL => texts::manual_says(explanation.text, explanation.reference),
                    _ => explanation.text,
                }
            )
        );
    }
    println!(
        "Responsible: {}",
        responsible.as_ref().map_or_else(
            || MISSING.to_owned(),
            |(rpid, _, name, path, rgroup)| {
                let mut text = format!("{rpid} ({name})");
                if let Some(path) = path {
                    text.push_str(&format!(" {path}"));
                }
                if let Some(rgroup) = rgroup {
                    text.push_str(&format!(" [group {rgroup}]"));
                }
                text
            }
        )
    );
    println!(
        "Launch item: {}",
        launch_item.as_ref().map_or_else(
            || MISSING.to_owned(),
            |item| format!("{} [{}] ({})", item.label, item.scope.id(), item.plist)
        )
    );
    println!(
        "CPU:         {}\nMemory:      {}",
        tracked.cpu.map_or_else(|| MISSING.to_owned(), format::cpu),
        tracked
            .memory
            .map_or_else(|| MISSING.to_owned(), format::memory),
    );
    println!(
        "Signature:   {}",
        signature
            .as_ref()
            .map_or_else(|| MISSING.to_owned(), signature_text)
    );
    println!(
        "Arguments:   {}",
        arguments
            .as_ref()
            .map_or_else(|| MISSING.to_owned(), |args| args.join(" "))
    );
    if ancestors.is_empty() {
        println!("Ancestors:   {MISSING}");
    } else {
        println!("Ancestors:");
        for ancestor in &ancestors {
            let label = ancestor.start_ns.map_or_else(
                || ancestor.pid.to_string(),
                |start| crate::token(ancestor.pid, start),
            );
            println!(
                "  {label}  {}  {}",
                ancestor.name,
                ancestor.path.as_deref().unwrap_or(MISSING)
            );
        }
    }
    0
}

struct Explanation {
    text: String,
    source: &'static str,
    reference: String,
}

const MANUAL: &str = "manual";

/// What a process of macOS does: our text or, failing that and only in the
/// macOS group, the system manual's.
fn explanation(process: &TrackedProcess, kind: Kind) -> Option<Explanation> {
    if let Some(known) = process.known {
        return Some(Explanation {
            text: known.text.to_string(),
            source: "monirust",
            reference: known.source.to_owned(),
        });
    }
    if kind != Kind::System
        || !known::is_apples(process.pid, &process.name, process.path.as_deref())
    {
        return None;
    }
    let found = manual::describe(&process.name)?;
    Some(Explanation {
        text: found.text,
        source: MANUAL,
        reference: found.page,
    })
}

fn collect_ancestors(parent: pid_t) -> Vec<Ancestor> {
    let mut ancestors = Vec::new();
    let mut visited = HashSet::new();
    let mut next = parent;
    while next > 0 && ancestors.len() < 256 && visited.insert(next) {
        let Some(info) = sys::short_info(next) else {
            break;
        };
        let path = sys::path(next);
        let name = path
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .filter(|name| !name.is_empty())
            .map_or_else(|| info.name.clone(), str::to_owned);
        ancestors.push(Ancestor {
            pid: next,
            ppid: info.ppid,
            name,
            path,
            uid: info.uid,
            user: sys::user_name(info.uid),
            start_ns: info.start_ns,
            zombie: info.zombie,
        });
        if next == 1 {
            break;
        }
        next = info.ppid;
    }
    ancestors
}

fn not_found(json: bool, pid: pid_t, message: &str) -> i32 {
    if json {
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("error", Json::string("not_found")),
            ("pid", Json::Int(i64::from(pid))),
            ("message", Json::string(message)),
        ]);
        crate::print_json(&output);
    } else {
        eprintln!("monirust-cli inspect: {message}");
    }
    1
}
