//! `candidates`: processes that could be cleaned up.

use std::time::Duration;

use monirust::candidates as rules;
use monirust::format;
use monirust::group::Kind;
use monirust::monitor::{Monitor, Needs};
use monirust::sys;

use crate::json::Json;
use crate::{SCHEMA_VERSION, token};

pub const HELP: &str = "\
Usage: monirust-cli candidates [--json]

Samples the machine for one second and finds:
  zombie            exited process still waiting to be reaped
  parent_exited     standalone process whose parent app or terminal exited
                    (now adopted by launchd) and whose responsible process is
                    no longer alive; launchd jobs and services, which are
                    responsible for themselves, are not included
  identical_group   two or more standalone processes of this user with the
                    same executable path and arguments that also meet another
                    reason (for example parent_exited)
  high_memory_idle  standalone process (not part of an app or macOS) holding
                    at least 512 MB with at most 0.1 % CPU over the sample

Only this user's processes outside the macOS group are considered. App
processes are never high_memory_idle candidates.

Memory: each process candidate has memory_bytes, null when macOS does not
disclose it. A group candidate repeats the same processes as process
candidates (its members must meet another reason), so its memory_bytes is
their sum and summing every entry would double count; to total memory freed,
sum only kind \"process\" entries (group entries are for grouping members).

JSON (--json), schema_version 1:
  thresholds   heavy_memory_bytes, idle_cpu_percent
  candidates[] kind \"process\": token, pid, name, group, reasons[],
                              memory_bytes (null when unreadable)
               kind \"group\":   name, members[{token,pid,name}], reasons[],
                              memory_bytes (sum of readable members, null when
                              none is readable)
  reasons      IDs listed above.
  On error: schema_version, error (usage), message.

Use `inspect <process> --json`, then `quit --dry-run <token> --json`, then
`quit <token> --json`. For a group candidate, act on each member token this
way; `quit --group <name>` targets the whole monirust group of that name, not
just the candidate's members.

Exit codes:
  0  success (including when nothing was found)
  2  usage error

Recommended order for agents:
  unknown | candidates -> inspect <process> -> quit --dry-run <process> -> quit <process>.
";

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            other => {
                return crate::usage_error(
                    "candidates",
                    json,
                    &format!("unknown option '{other}'"),
                    HELP,
                );
            }
        }
    }

    let mut monitor = Monitor::new();
    let needs = Needs {
        cpu: true,
        memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh(needs);

    let uid = sys::current_uid();
    let mut facts = Vec::new();
    for process in monitor.processes() {
        let Some(group) = monitor.group(process.group) else {
            continue;
        };
        let Some(info) = sys::short_info(process.pid) else {
            continue;
        };
        let Some(start_ns) = info.start_ns else {
            continue;
        };
        let standalone = process.uid == uid && group.kind() == Kind::Other && process.pid > 1;
        let (path, arguments) = if standalone && !info.zombie {
            (process.path.clone(), sys::arguments(process.pid))
        } else {
            (None, None)
        };
        let responsible_alive = if standalone && info.ppid == 1 {
            sys::responsible_alive(process.pid)
        } else {
            true
        };
        facts.push(rules::ProcessFacts {
            pid: process.pid,
            start_ns,
            ppid: info.ppid,
            name: process.name.clone(),
            path,
            arguments,
            group_name: group.name.clone(),
            group_kind: group.kind(),
            uid: process.uid,
            zombie: info.zombie,
            responsible_alive,
            cpu_percent: process.cpu,
            memory_bytes: process.memory,
        });
    }

    let thresholds = rules::Thresholds::default();
    let candidates = rules::detect(&facts, uid, thresholds);

    if json {
        let items = candidates
            .iter()
            .map(|candidate| match &candidate.target {
                rules::Target::Process {
                    pid,
                    start_ns,
                    name,
                    group_name,
                } => Json::object([
                    ("kind", Json::string("process")),
                    ("token", Json::string(token(*pid, *start_ns))),
                    ("pid", Json::Int(i64::from(*pid))),
                    ("name", Json::string(name)),
                    ("group", Json::string(group_name)),
                    (
                        "reasons",
                        Json::array(
                            candidate
                                .reasons
                                .iter()
                                .map(|reason| Json::string(reason.id())),
                        ),
                    ),
                    ("memory_bytes", Json::opt_u64(candidate.memory_bytes)),
                ]),
                rules::Target::Group { name, members } => Json::object([
                    ("kind", Json::string("group")),
                    ("name", Json::string(name)),
                    (
                        "members",
                        Json::array(members.iter().map(|(pid, start_ns, name)| {
                            Json::object([
                                ("token", Json::string(token(*pid, *start_ns))),
                                ("pid", Json::Int(i64::from(*pid))),
                                ("name", Json::string(name)),
                            ])
                        })),
                    ),
                    (
                        "reasons",
                        Json::array(
                            candidate
                                .reasons
                                .iter()
                                .map(|reason| Json::string(reason.id())),
                        ),
                    ),
                    ("memory_bytes", Json::opt_u64(candidate.memory_bytes)),
                ]),
            })
            .collect::<Vec<_>>();
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            (
                "thresholds",
                Json::object([
                    (
                        "heavy_memory_bytes",
                        Json::UInt(thresholds.heavy_memory_bytes),
                    ),
                    (
                        "idle_cpu_percent",
                        Json::Float(crate::round2(thresholds.idle_cpu_percent)),
                    ),
                ]),
            ),
            ("candidates", Json::Array(items)),
        ]);
        crate::print_json(&output);
        return 0;
    }

    if candidates.is_empty() {
        println!("No cleanup candidates.");
        return 0;
    }
    for candidate in &candidates {
        let reasons = candidate
            .reasons
            .iter()
            .map(|reason| reason.description())
            .collect::<Vec<_>>()
            .join(", ");
        match &candidate.target {
            rules::Target::Process {
                pid,
                start_ns,
                name,
                group_name,
            } => println!(
                "process  {}  {}  (group {})",
                token(*pid, *start_ns),
                name,
                group_name
            ),
            rules::Target::Group { name, members } => {
                let pids = members
                    .iter()
                    .map(|(pid, _, _)| pid.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                println!("group    {name}  ({pids})");
            }
        }
        let memory = candidate.memory_bytes.map_or_else(
            || "memory unknown".to_owned(),
            |bytes| format!("frees {}", format::memory(bytes)),
        );
        println!("         reasons: {reasons}; {memory}");
    }
    0
}
