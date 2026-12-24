//! Command-line view of monirust: inspect processes, find leftovers and quit
//! them, with human tables and a versioned JSON schema for agents.

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests touch their own folders; tests/processes.rs checks the rest"
    )
)]

mod candidates;
mod inspect;
mod json;
mod launch_items;
mod list;
mod quit;
mod summary;
mod unknown;

use libc::pid_t;
use monirust::group::Kind;
use monirust::signature::Signature;
use monirust::sys;

use json::Json;

/// Version of every `--json` schema this binary emits.
pub const SCHEMA_VERSION: u64 = 1;

const HELP: &str = "\
monirust-cli — inspect and clean up macOS processes, for people and agents.

Usage:
  monirust-cli [list] [flags] [--json]
  monirust-cli summary [--json]
  monirust-cli inspect <process> [--json]
  monirust-cli unknown [--json]
  monirust-cli candidates [--json]
  monirust-cli launch-items [--all] [--json]
  monirust-cli launch-items disable [--dry-run] [--json] <label>...
  monirust-cli launch-items enable [--dry-run] [--json] <label>...
  monirust-cli quit [--force] [--dry-run] [--json] <process>... | --group <name|bundle>

Commands:
  list          Same table as monirust, printed once (the default command).
  summary       Whole-machine CPU, memory and swap.
  inspect       Everything known about one process.
  unknown       Processes outside apps and macOS, and suspicious apps.
  candidates    Processes that could be cleaned up, with reasons and memory.
  launch-items  List launch agents and daemons; disable/enable your agents.
  quit          Ask processes to quit politely, or force quit them.

A <process> is either the token printed by --json (\"PID:START_NS\") or, for
inspect and for quit --dry-run, a bare PID.

Recommended order for agents:
  1. monirust-cli unknown --json   (or monirust-cli candidates --json)
  2. monirust-cli inspect <process> --json
  3. monirust-cli quit --dry-run <process> --json
  4. monirust-cli quit <token> --json
  If inspect names a launch_item that restarts it, check
  `monirust-cli launch-items --json` and preview its
  `launch-items disable --dry-run <label> --json` first.

Every --json object carries \"schema_version\": 1. Run
`monirust-cli <command> --help` for the fields and exit codes of a command.
The CLI never needs root and never deletes files.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

fn run(args: &[String]) -> i32 {
    let (command, rest): (&str, &[String]) = match args.first().map(String::as_str) {
        None => ("list", args),
        Some("list") => ("list", &args[1..]),
        Some("summary") => ("summary", &args[1..]),
        Some("inspect") => ("inspect", &args[1..]),
        Some("unknown") => ("unknown", &args[1..]),
        Some("candidates") => ("candidates", &args[1..]),
        Some("launch-items") => ("launch-items", &args[1..]),
        Some("quit") => ("quit", &args[1..]),
        Some("help") => return help_for(&args[1..]),
        Some("-h" | "--help") => {
            print!("{HELP}");
            return 0;
        }
        Some(arg) if arg.starts_with('-') => ("list", args),
        Some(other) => {
            let json = args.iter().any(|arg| arg == "--json");
            let message = format!("unknown command '{other}'");
            if json {
                error_json("usage", &message);
            } else {
                eprintln!("monirust-cli: {message}\n");
                eprint!("{HELP}");
            }
            return 2;
        }
    };
    match command {
        "list" => list::run(rest),
        "summary" => summary::run(rest),
        "inspect" => inspect::run(rest),
        "unknown" => unknown::run(rest),
        "candidates" => candidates::run(rest),
        "launch-items" => launch_items::run(rest),
        "quit" => quit::run(rest),
        _ => unreachable!("every command is dispatched above"),
    }
}

fn help_for(args: &[String]) -> i32 {
    let help = match args.first().map(String::as_str) {
        None => HELP,
        Some("list") => list::HELP,
        Some("summary") => summary::HELP,
        Some("inspect") => inspect::HELP,
        Some("unknown") => unknown::HELP,
        Some("candidates") => candidates::HELP,
        Some("launch-items") => launch_items::HELP,
        Some("quit") => quit::HELP,
        Some(other) => {
            eprintln!("monirust-cli: unknown command '{other}'");
            return 2;
        }
    };
    print!("{help}");
    0
}

/// A process named by a bare PID or by the JSON token `PID:START_NS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRef {
    pub pid: pid_t,
    /// Start time in Unix nanoseconds; `None` for a bare PID.
    pub start_ns: Option<u64>,
}

impl ProcessRef {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("empty process reference".to_owned());
        }
        let (pid_text, start_text) = match text.split_once(':') {
            Some((pid, start)) => (pid, Some(start)),
            None => (text, None),
        };
        let pid: pid_t = pid_text
            .parse()
            .ok()
            .filter(|&pid| pid > 0)
            .ok_or_else(|| {
                format!("invalid process reference '{text}': expected a PID or PID:START_NS")
            })?;
        let start_ns = match start_text {
            Some(start) => Some(
                start
                    .parse::<u64>()
                    .ok()
                    .filter(|_| !start.is_empty() && !start.contains(':'))
                    .ok_or_else(|| {
                        format!("invalid process token '{text}': expected PID:START_NS")
                    })?,
            ),
            None => None,
        };
        Ok(ProcessRef { pid, start_ns })
    }

    pub fn is_bare(&self) -> bool {
        self.start_ns.is_none()
    }

    pub fn matches(&self, info: &sys::ShortInfo) -> bool {
        match self.start_ns {
            Some(start) => info.start_ns == Some(start),
            None => true,
        }
    }
}

/// The stable token of a process: its PID plus its start time.
pub fn token(pid: pid_t, start_ns: u64) -> String {
    format!("{pid}:{start_ns}")
}

/// JSON token and ISO start-time fields; both null when the process or its
/// start time can no longer be read.
pub fn token_and_time(pid: pid_t, start_ns: Option<u64>) -> (Json, Json) {
    match start_ns {
        Some(start) => (Json::Str(token(pid, start)), Json::Str(utc_time(start))),
        None => (Json::Null, Json::Null),
    }
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC for Unix nanoseconds.
pub fn utc_time(unix_ns: u64) -> String {
    let seconds = unix_ns / 1_000_000_000;
    let millis = (unix_ns % 1_000_000_000) / 1_000_000;
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn kind_id(kind: Kind) -> &'static str {
    match kind {
        Kind::App => "app",
        Kind::System => "system",
        Kind::Other => "other",
    }
}

/// Rounded to two decimals for JSON.
pub fn round2(value: f32) -> f64 {
    (f64::from(value) * 100.0).round() / 100.0
}

pub fn percent_json(value: Option<f32>) -> Json {
    value.map_or(Json::Null, |value| Json::Float(round2(value)))
}

pub fn signature_json(signature: &Signature) -> Json {
    let (kind, name, team) = match signature {
        Signature::Apple => ("apple", None, None),
        Signature::DeveloperId { name, team } => {
            ("developer_id", Some(name.clone()), Some(team.clone()))
        }
        Signature::AppStore { name, team } => ("app_store", name.clone(), Some(team.clone())),
        Signature::AdHoc => ("ad_hoc", None, None),
        Signature::Unsigned => ("unsigned", None, None),
    };
    Json::object([
        ("kind", Json::string(kind)),
        ("name", Json::opt_string(name)),
        ("team", Json::opt_string(team)),
    ])
}

pub fn signature_text(signature: &Signature) -> String {
    match signature {
        Signature::Apple => "Apple".to_owned(),
        Signature::DeveloperId { name, team } => {
            format!("Developer ID: {name} ({team})")
        }
        Signature::AppStore { name, team } => match name {
            Some(name) => format!("App Store: {name} ({team})"),
            None => format!("App Store ({team})"),
        },
        Signature::AdHoc => "ad hoc".to_owned(),
        Signature::Unsigned => "unsigned".to_owned(),
    }
}

pub fn print_json(value: &Json) {
    println!("{}", value.render());
}

/// Prints a usage error in the format chosen by `--json`, with exit code 2.
pub fn usage_error(command: &str, json: bool, message: &str, help: &str) -> i32 {
    if json {
        error_json("usage", message);
    } else {
        eprintln!("monirust-cli {command}: {message}\n\n{help}");
    }
    2
}

/// Prints the shared `--json` error object: schema_version, error, message.
pub fn error_json(code: &str, message: &str) {
    let output = Json::object([
        ("schema_version", Json::UInt(SCHEMA_VERSION)),
        ("error", Json::string(code)),
        ("message", Json::string(message)),
    ]);
    print_json(&output);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokens_and_bare_pids() {
        assert_eq!(
            ProcessRef::parse("123:1766000000000000000"),
            Ok(ProcessRef {
                pid: 123,
                start_ns: Some(1_766_000_000_000_000_000),
            })
        );
        assert_eq!(
            ProcessRef::parse("123"),
            Ok(ProcessRef {
                pid: 123,
                start_ns: None,
            })
        );
        assert!(ProcessRef::parse("0").is_err());
        assert!(ProcessRef::parse("-1").is_err());
        assert!(ProcessRef::parse("123:").is_err());
        assert!(ProcessRef::parse("123:abc").is_err());
        assert!(ProcessRef::parse("123:1:2").is_err());
        assert!(ProcessRef::parse("abc").is_err());
        assert!(ProcessRef::parse("").is_err());
    }

    #[test]
    fn token_round_trips() {
        let pid = 42;
        let start = 1_766_000_000_123_456_789;
        let text = token(pid, start);
        assert_eq!(
            ProcessRef::parse(&text),
            Ok(ProcessRef {
                pid,
                start_ns: Some(start),
            })
        );
    }

    #[test]
    fn formats_utc_times() {
        assert_eq!(utc_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            utc_time(946_684_800_123_000_000),
            "2000-01-01T00:00:00.123Z"
        );
        assert_eq!(
            utc_time(1_766_000_000_000_000_000),
            "2025-12-17T19:33:20.000Z"
        );
    }
}
