//! `unknown`: processes outside apps and macOS, and suspicious apps.

use monirust::monitor::Monitor;
use monirust::signature::SignatureCache;
use monirust::unknown::{self as rules, Finding};

use crate::json::Json;
use crate::{SCHEMA_VERSION, signature_json, signature_text, utc_time};

fn token(process: &rules::Member) -> Option<String> {
    process
        .start_ns
        .map(|start| crate::token(process.pid, start))
}

pub const HELP: &str = "\
Usage: monirust-cli unknown [--json]

Finds:
  - processes that belong neither to an app nor to macOS (standalone groups);
  - apps that are unsigned or signed ad hoc, or whose signature could not be
    read, as macOS could ask for access or it is on another volume;
  - apps running from a temporary directory, a Downloads directory or a hidden
    directory.

Each finding lists every reason it was flagged:
  not_in_app_or_macos  process belongs neither to an app nor to macOS
  unsigned             app is not code signed
  ad_hoc               app is signed ad hoc
  signature_not_checked  signature could not be read: nothing is known of it
  temporary_directory  app runs from /tmp, /var/folders or similar
  downloads_directory  app runs from a Downloads directory
  hidden_directory     app runs from a hidden directory (a dotfile directory)

JSON (--json), schema_version 1:
  unknown[]  kind \"process\": token, pid, name, path, group, start_time,
                              memory_bytes, reasons[]
             kind \"app\":     name, bundle, signature{kind,name,team} or null when
                              it was not read,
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
    monitor.refresh(rules::NEEDS);
    let mut cache = SignatureCache::default();
    let findings = rules::find(&monitor, |bundle, _| cache.get(bundle).cloned());

    if json {
        let unknown = findings
            .iter()
            .map(|finding| match finding {
                Finding::Process(process) => Json::object([
                    ("kind", Json::string("process")),
                    ("token", Json::opt_string(token(&process.process))),
                    ("pid", Json::Int(i64::from(process.process.pid))),
                    ("name", Json::string(&process.process.name)),
                    ("path", Json::opt_string(process.path.clone())),
                    ("group", Json::string(&process.group)),
                    (
                        "start_time",
                        Json::opt_string(process.process.start_ns.map(utc_time)),
                    ),
                    ("memory_bytes", Json::opt_u64(process.process.memory)),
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
                    (
                        "signature",
                        app.signature.as_ref().map_or(Json::Null, signature_json),
                    ),
                    ("memory_bytes", Json::opt_u64(app.memory)),
                    (
                        "reasons",
                        Json::array(app.reasons.iter().map(|reason| Json::string(reason.id()))),
                    ),
                    (
                        "processes",
                        Json::array(app.members.iter().map(|member| {
                            Json::object([
                                ("token", Json::opt_string(token(member))),
                                ("pid", Json::Int(i64::from(member.pid))),
                                ("name", Json::string(&member.name)),
                                (
                                    "start_time",
                                    Json::opt_string(member.start_ns.map(utc_time)),
                                ),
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
                let label =
                    token(&process.process).unwrap_or_else(|| process.process.pid.to_string());
                println!(
                    "process  {label}  {}  {}",
                    process.process.name,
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
                println!(
                    "         signature: {}",
                    app.signature
                        .as_ref()
                        .map_or_else(|| "—".to_owned(), signature_text)
                );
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
