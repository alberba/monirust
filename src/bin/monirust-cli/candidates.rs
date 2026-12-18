//! `candidates`: processes that could be cleaned up.

use std::time::Duration;

use monirust::candidates as rules;
use monirust::format;
use monirust::monitor::Monitor;
use monirust::sys;

use crate::json::Json;
use crate::{SCHEMA_VERSION, token};

pub const HELP: &str = "\
Usage: monirust-cli candidates [--json]

Samples the machine for one second and finds:
  zombie            exited process still waiting to be reaped
  parent_exited     standalone process whose parent app or terminal exited
                    (now adopted by launchd)
  identical_group   group of two or more identical standalone processes
  high_memory_idle  process holding at least 512 MB with at most 0.1 % CPU
                    over the sample

Only this user's processes outside the macOS group are considered. Each
candidate says how many bytes quitting it would release.

JSON (--json), schema_version 1:
  thresholds   heavy_memory_bytes, idle_cpu_percent
  candidates[] kind \"process\": token, pid, name, group, reasons[],
                              memory_bytes
               kind \"group\":   name, members[{token,pid,name}], reasons[],
                              memory_bytes
  reasons      IDs listed above.

Use `inspect <process> --json`, then `quit --dry-run <token> --json`, then
`quit <token> --json`. A group candidate can be quit with
`quit --group <name> --dry-run --json` first.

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
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other => {
                eprintln!("monirust-cli candidates: unknown option '{other}'\n\n{HELP}");
                return 2;
            }
        }
    }

    let mut monitor = Monitor::new();
    monitor.refresh();
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh();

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
        facts.push(rules::ProcessFacts {
            pid: process.pid,
            start_ns,
            ppid: info.ppid,
            name: process.name.clone(),
            group_name: group.name.clone(),
            group_kind: group.kind(),
            uid: process.uid,
            zombie: info.zombie,
            cpu_percent: process.cpu,
            memory_bytes: process.memory,
        });
    }

    let thresholds = rules::Thresholds::default();
    let candidates = rules::detect(&facts, sys::current_uid(), thresholds);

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
                    ("memory_bytes", Json::UInt(candidate.memory_bytes)),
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
                    ("memory_bytes", Json::UInt(candidate.memory_bytes)),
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
        println!(
            "         reasons: {reasons}; frees {}",
            format::memory(candidate.memory_bytes)
        );
    }
    0
}
