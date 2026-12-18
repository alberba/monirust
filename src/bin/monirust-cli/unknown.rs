//! `unknown`: processes outside apps and macOS, and suspicious apps.

use monirust::group::Kind;
use monirust::monitor::{Monitor, Needs};
use monirust::signature::{Signature, SignatureCache};
use monirust::sys;
use monirust::unknown as rules;

use crate::json::Json;
use crate::{SCHEMA_VERSION, signature_json, signature_text, utc_time};

pub const HELP: &str = "\
Usage: monirust-cli unknown [--json]

Finds:
  - processes that belong neither to an app nor to macOS (standalone groups);
  - apps that are unsigned or signed ad hoc;
  - apps running from a temporary directory, a Downloads directory or a hidden
    directory.

Each finding lists every reason it was flagged:
  not_in_app_or_macos  process belongs neither to an app nor to macOS
  unsigned             app is not code signed
  ad_hoc               app is signed ad hoc
  temporary_directory  app runs from /tmp, /var/folders or similar
  downloads_directory  app runs from a Downloads directory
  hidden_directory     app runs from a hidden directory (a dotfile directory)

JSON (--json), schema_version 1:
  unknown[]  kind \"process\": token, pid, name, path, group, start_time,
                              memory_bytes, reasons[]
             kind \"app\":     name, bundle, signature{kind,name,team},
                              memory_bytes, reasons[], processes[]
             signature.kind is apple|developer_id|app_store|ad_hoc|unsigned.

Use `inspect <process> --json` for details and `quit --dry-run <token> --json`
before quitting anything.
On error: schema_version, error (usage), message.

Exit codes:
  0  success (including when nothing was found)
  2  usage error

Recommended order for agents:
  unknown | candidates -> inspect <process> -> quit --dry-run <process> -> quit <process>.
";

struct MemberFinding {
    pid: i32,
    name: String,
    token: Option<String>,
    start_time: Option<String>,
    memory: Option<u64>,
}

struct ProcessFinding {
    pid: i32,
    name: String,
    path: Option<String>,
    group: String,
    token: Option<String>,
    start_time: Option<String>,
    memory: Option<u64>,
    reasons: Vec<rules::Reason>,
}

struct AppFinding {
    name: String,
    bundle: String,
    signature: Signature,
    memory: Option<u64>,
    reasons: Vec<rules::Reason>,
    members: Vec<MemberFinding>,
}

enum Finding {
    Process(ProcessFinding),
    App(AppFinding),
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return crate::usage_error("unknown", json, &format!("unknown option '{arg}'"), HELP);
        }
    }

    let mut monitor = Monitor::new();
    let needs = Needs {
        memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    let mut cache = SignatureCache::default();
    let mut processes = Vec::new();
    let mut apps = Vec::new();

    for group in monitor.groups() {
        match group.kind() {
            Kind::System => {}
            Kind::Other => {
                let reasons = rules::process_reasons(group.kind());
                if reasons.is_empty() {
                    continue;
                }
                for &pid in &group.members {
                    let Some(process) = monitor.process(pid) else {
                        continue;
                    };
                    let start_ns = sys::short_info(pid).and_then(|info| info.start_ns);
                    let token = start_ns.map(|start| crate::token(pid, start));
                    let start_time = start_ns.map(utc_time);
                    processes.push(ProcessFinding {
                        pid,
                        name: process.name.clone(),
                        path: process.path.clone(),
                        group: group.name.clone(),
                        token,
                        start_time,
                        memory: process.memory,
                        reasons: reasons.clone(),
                    });
                }
            }
            Kind::App => {
                let Some(bundle) = group.key.bundle() else {
                    continue;
                };
                let signature = cache.get(bundle).clone();
                let reasons = rules::app_reasons(bundle, &signature);
                if reasons.is_empty() {
                    continue;
                }
                let mut members = Vec::new();
                let mut pids = group.members.clone();
                pids.sort_unstable();
                for pid in pids {
                    let Some(process) = monitor.process(pid) else {
                        continue;
                    };
                    let start_ns = sys::short_info(pid).and_then(|info| info.start_ns);
                    let token = start_ns.map(|start| crate::token(pid, start));
                    let start_time = start_ns.map(utc_time);
                    members.push(MemberFinding {
                        pid,
                        name: process.name.clone(),
                        token,
                        start_time,
                        memory: process.memory,
                    });
                }
                apps.push(AppFinding {
                    name: group.name.clone(),
                    bundle: bundle.to_owned(),
                    signature,
                    memory: group.readable_memory(),
                    reasons,
                    members,
                });
            }
        }
    }

    processes.sort_by_key(|finding| finding.pid);
    apps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.bundle.cmp(&b.bundle)));

    let mut findings = Vec::new();
    findings.extend(processes.into_iter().map(Finding::Process));
    findings.extend(apps.into_iter().map(Finding::App));

    if json {
        let unknown = findings
            .iter()
            .map(|finding| match finding {
                Finding::Process(process) => Json::object([
                    ("kind", Json::string("process")),
                    ("token", Json::opt_string(process.token.clone())),
                    ("pid", Json::Int(i64::from(process.pid))),
                    ("name", Json::string(&process.name)),
                    ("path", Json::opt_string(process.path.clone())),
                    ("group", Json::string(&process.group)),
                    ("start_time", Json::opt_string(process.start_time.clone())),
                    ("memory_bytes", Json::opt_u64(process.memory)),
                    (
                        "reasons",
                        Json::array(
                            process
                                .reasons
                                .iter()
                                .map(|reason| Json::string(reason.id())),
                        ),
                    ),
                ]),
                Finding::App(app) => Json::object([
                    ("kind", Json::string("app")),
                    ("name", Json::string(&app.name)),
                    ("bundle", Json::string(&app.bundle)),
                    ("signature", signature_json(&app.signature)),
                    ("memory_bytes", Json::opt_u64(app.memory)),
                    (
                        "reasons",
                        Json::array(app.reasons.iter().map(|reason| Json::string(reason.id()))),
                    ),
                    (
                        "processes",
                        Json::array(app.members.iter().map(|member| {
                            Json::object([
                                ("token", Json::opt_string(member.token.clone())),
                                ("pid", Json::Int(i64::from(member.pid))),
                                ("name", Json::string(&member.name)),
                                ("start_time", Json::opt_string(member.start_time.clone())),
                                ("memory_bytes", Json::opt_u64(member.memory)),
                            ])
                        })),
                    ),
                ]),
            })
            .collect::<Vec<_>>();
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("unknown", Json::Array(unknown)),
        ]);
        crate::print_json(&output);
        return 0;
    }

    if findings.is_empty() {
        println!("No unknown processes or apps.");
        return 0;
    }
    for finding in &findings {
        match finding {
            Finding::Process(process) => {
                let label = process
                    .token
                    .as_deref()
                    .map_or_else(|| process.pid.to_string(), str::to_owned);
                println!(
                    "process  {label}  {}  {}",
                    process.name,
                    process.path.as_deref().unwrap_or("—")
                );
                println!("         reasons: {}", describe_reasons(&process.reasons));
            }
            Finding::App(app) => {
                println!(
                    "app      {}  {}  ({} {}, {})",
                    app.name,
                    app.bundle,
                    app.members.len(),
                    if app.members.len() == 1 {
                        "process"
                    } else {
                        "processes"
                    },
                    app.memory
                        .map_or_else(|| "—".to_owned(), monirust::format::memory)
                );
                println!("         signature: {}", signature_text(&app.signature));
                println!("         reasons: {}", describe_reasons(&app.reasons));
            }
        }
    }
    0
}

fn describe_reasons(reasons: &[rules::Reason]) -> String {
    reasons
        .iter()
        .map(|reason| reason.description())
        .collect::<Vec<_>>()
        .join(", ")
}
