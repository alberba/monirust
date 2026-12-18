//! `summary`: whole-machine CPU, memory and swap.

use std::time::Duration;

use monirust::format;
use monirust::monitor::{Monitor, Needs};

use crate::SCHEMA_VERSION;
use crate::json::Json;

pub const HELP: &str = "\
Usage: monirust-cli summary [--json]

Samples the whole machine for one second and prints CPU shares, memory and
swap, computed the way monirust does.

JSON (--json), schema_version 1:
  cpu     user_percent, system_percent, idle_percent (two decimals)
  memory  physical_bytes, used_bytes, cached_bytes
  swap    used_bytes

  On error: schema_version, error (usage), message.

Exit codes:
  0  success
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
            return crate::usage_error("summary", json, &format!("unknown option '{arg}'"), HELP);
        }
    }

    let mut monitor = Monitor::new();
    let needs = Needs {
        system_cpu: true,
        system_memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh(needs);
    let summary = *monitor.summary();
    let memory = summary.memory;

    if json {
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            (
                "cpu",
                Json::object([
                    ("user_percent", Json::Float(crate::round2(summary.cpu_user))),
                    (
                        "system_percent",
                        Json::Float(crate::round2(summary.cpu_system)),
                    ),
                    ("idle_percent", Json::Float(crate::round2(summary.cpu_idle))),
                ]),
            ),
            (
                "memory",
                Json::object([
                    ("physical_bytes", Json::UInt(memory.physical)),
                    ("used_bytes", Json::UInt(memory.used)),
                    ("cached_bytes", Json::UInt(memory.cached)),
                ]),
            ),
            (
                "swap",
                Json::object([("used_bytes", Json::UInt(memory.swap_used))]),
            ),
        ]);
        crate::print_json(&output);
        return 0;
    }

    println!(
        "CPU:    {:.2} % user, {:.2} % system, {:.2} % idle",
        summary.cpu_user, summary.cpu_system, summary.cpu_idle
    );
    println!(
        "Memory: {} physical, {} used, {} cached",
        format::memory(memory.physical),
        format::memory(memory.used),
        format::memory(memory.cached),
    );
    println!("Swap:   {} used", format::memory(memory.swap_used));
    0
}
