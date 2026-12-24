//! `list` (the default command): today's table and flags, plus JSON.

use std::time::Duration;

use monirust::format::{self, MISSING};
use monirust::group::Kind;
use monirust::monitor::{
    Column, Filter, GroupFigures, Hidden, Member, Monitor, Needs, Sort, TrackedGroup,
    TrackedProcess,
};

use crate::json::Json;
use crate::{SCHEMA_VERSION, kind_id, percent_json, token_and_time};

pub const HELP: &str = "\
Usage: monirust-cli [list] [flags] [--json]

Prints one row per group (sorted by memory by default), the same table as
monirust.

Flags:
  --cpu          sort by CPU instead of memory
  --expand       list the projects and processes inside each group (human output);
                 in a project, under each process those it started, in its total;
                 the macOS group has areas (what its processes do), not projects
  --top N        show only the first N groups
  --filter TEXT  show only groups and processes whose name contains TEXT;
                 a process matches by the name shown, its executable, project,
                 branch or area of macOS
  --hide-macos   hide the macOS group
  --hide-apple   hide apps signed by Apple
  --json         print JSON instead of the table

JSON (--json), schema_version 1:
  groups[]        name, kind (app|system|other), bundle, process_count,
                  unreadable, cpu_percent (null when unreadable), memory_bytes
                  (null when unreadable), projects[], areas[],
                  processes[]
  projects[]      name, path (its repository; unique in the group),
                  process_count, unreadable, cpu_percent, memory_bytes
  areas[]         what the processes of the macOS group do; empty in others:
                  name, process_count, unreadable, cpu_percent, memory_bytes
  processes[]     token, pid, name (executable), display_name (the name shown:
                  its script, tool, app, role or kind, else the executable),
                  start_time, cpu_percent, memory_bytes (its own), project
                  (path of its project, or null), branch (checked out where it
                  works, or the short commit; null unless its project has
                  processes in several worktrees), held_by (pid of the process
                  of that project it comes from, or null), area (name of its
                  area in the macOS group, or null)
  totals          processes, groups (whole machine, matching the footer)
  token           \"PID:START_NS\"; pass it to inspect or quit.
  On error: schema_version, error (usage), message.

Exit codes:
  0  success
  2  usage error

Recommended order for agents:
  unknown | candidates -> inspect <process> -> quit --dry-run <process> -> quit <process>.
";

#[derive(Default)]
struct Options {
    sort: Sort,
    expand: bool,
    top: usize,
    filter: Filter,
    hidden: Hidden,
    json: bool,
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return 0;
    }
    let mut options = Options {
        top: usize::MAX,
        ..Options::default()
    };
    let json = args.iter().any(|arg| arg == "--json");
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cpu" => options.sort.column = Column::Cpu,
            "--expand" => options.expand = true,
            "--hide-macos" => options.hidden.macos = true,
            "--hide-apple" => options.hidden.apple = true,
            "--json" => options.json = true,
            "--top" => match args.next().and_then(|value| value.parse().ok()) {
                Some(count) => options.top = count,
                None => return crate::usage_error("list", json, "--top needs a number", HELP),
            },
            "--filter" => match args.next() {
                Some(text) => options.filter = Filter::new(text),
                None => return crate::usage_error("list", json, "--filter needs TEXT", HELP),
            },
            other => {
                return crate::usage_error(
                    "list",
                    json,
                    &format!("unknown option '{other}'"),
                    HELP,
                );
            }
        }
    }

    // CPU usage is a rate, so it needs two samples.
    let mut monitor = Monitor::new();
    let needs = Needs {
        cpu: true,
        memory: true,
        ..Needs::NONE
    };
    monitor.refresh(needs);
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh(needs);

    let mut groups = Vec::new();
    monitor.visible_groups(options.sort, &options.filter, options.hidden, &mut groups);
    if options.json {
        let mut objects = Vec::new();
        for id in groups.iter().take(options.top).copied() {
            let Some(group) = monitor.group(id) else {
                continue;
            };
            let Some(figures) = monitor.visible_group_figures(id, &options.filter, options.hidden)
            else {
                continue;
            };
            let mut members = Vec::new();
            monitor.visible_members_with_hidden(
                id,
                options.sort,
                &options.filter,
                options.hidden,
                &mut members,
            );
            let processes = members
                .iter()
                .filter_map(|&pid| monitor.process(pid))
                .map(|process| {
                    let start_ns =
                        monirust::sys::short_info(process.pid).and_then(|info| info.start_ns);
                    let (token, start_time) = token_and_time(process.pid, start_ns);
                    let project = process.project.and_then(|id| monitor.project(id));
                    Json::object([
                        ("token", token),
                        ("pid", Json::UInt(process.pid as u64)),
                        ("name", Json::string(&process.name)),
                        ("display_name", Json::string(process.display_name())),
                        ("start_time", start_time),
                        ("cpu_percent", percent_json(process.cpu)),
                        ("memory_bytes", Json::opt_u64(process.memory)),
                        (
                            "project",
                            Json::opt_string(
                                project
                                    .and_then(|project| project.repository())
                                    .map(|repository| repository.folder.clone()),
                            ),
                        ),
                        (
                            "branch",
                            Json::opt_string(process.branch().map(str::to_owned)),
                        ),
                        (
                            "held_by",
                            Json::opt_u64(process.holder.map(|pid| pid as u64)),
                        ),
                        (
                            "area",
                            Json::opt_string(
                                project
                                    .and_then(|project| project.area())
                                    .map(|area| area.name().to_string()),
                            ),
                        ),
                    ])
                })
                .collect::<Vec<_>>();
            let mut children = Vec::new();
            monitor.visible_children(
                id,
                options.sort,
                &options.filter,
                options.hidden,
                &mut children,
            );
            let mut projects = Vec::new();
            let mut areas = Vec::new();
            for &child in &children {
                let Member::Project(id) = child else {
                    continue;
                };
                let Some((project, figures)) = monitor
                    .project(id)
                    .zip(monitor.visible_project_figures(id, &options.filter, options.hidden))
                else {
                    continue;
                };
                let mut row = vec![("name", Json::string(&project.name))];
                if let Some(repository) = project.repository() {
                    row.push(("path", Json::string(&repository.folder)));
                }
                row.extend([
                    ("process_count", Json::UInt(figures.members as u64)),
                    ("unreadable", Json::UInt(figures.unreadable as u64)),
                    ("cpu_percent", percent_json(figures.readable_cpu())),
                    ("memory_bytes", Json::opt_u64(figures.readable_memory())),
                ]);
                if project.area().is_some() {
                    areas.push(Json::object(row));
                } else {
                    projects.push(Json::object(row));
                }
            }
            objects.push(Json::object([
                ("name", Json::string(&*group.name)),
                ("kind", Json::string(kind_id(group.kind()))),
                (
                    "bundle",
                    Json::opt_string(group.key.bundle().map(str::to_owned)),
                ),
                ("process_count", Json::UInt(figures.members as u64)),
                ("unreadable", Json::UInt(figures.unreadable as u64)),
                ("cpu_percent", percent_json(figures.readable_cpu())),
                ("memory_bytes", Json::opt_u64(figures.readable_memory())),
                ("projects", Json::Array(projects)),
                ("areas", Json::Array(areas)),
                ("processes", Json::Array(processes)),
            ]));
        }
        let output = Json::object([
            ("schema_version", Json::UInt(SCHEMA_VERSION)),
            ("groups", Json::Array(objects)),
            (
                "totals",
                Json::object([
                    ("processes", Json::UInt(monitor.process_count() as u64)),
                    ("groups", Json::UInt(monitor.group_count() as u64)),
                ]),
            ),
        ]);
        crate::print_json(&output);
        return 0;
    }

    let mut children = Vec::new();
    let mut members = Vec::new();
    let mut held = Vec::new();
    let label = |process: &TrackedProcess| {
        let name = format!("{:>6} {}", process.pid, process.display_name());
        match monitor.shown_branch(process.pid, options.hidden) {
            Some(branch) => format!("{name} — {branch}"),
            None => name,
        }
    };
    println!(
        "{:<42} {:>5} {:>7} {:>10}",
        "NAME", "PROCS", "CPU %", "MEMORY"
    );
    for &id in groups.iter().take(options.top) {
        let Some(group) = monitor.group(id) else {
            continue;
        };
        let Some(figures) = monitor.visible_group_figures(id, &options.filter, options.hidden)
        else {
            continue;
        };
        print_group(group, &figures);
        if options.expand {
            monitor.visible_children(
                id,
                options.sort,
                &options.filter,
                options.hidden,
                &mut children,
            );
            for &child in &children {
                match child {
                    Member::Process(pid) => {
                        if let Some(process) = monitor.process(pid) {
                            print_process(&label(process), process, 2);
                        }
                    }
                    Member::Project(id) => {
                        let Some((project, figures)) = monitor.project(id).zip(
                            monitor.visible_project_figures(id, &options.filter, options.hidden),
                        ) else {
                            continue;
                        };
                        print_row(&project.name, 2, &figures, "");
                        monitor.visible_project_members(
                            id,
                            options.sort,
                            &options.filter,
                            options.hidden,
                            &mut members,
                        );
                        for process in members.iter().filter_map(|&pid| monitor.process(pid)) {
                            if !monitor.holds_others(process.pid, options.hidden) {
                                print_process(&label(process), process, 4);
                                continue;
                            }
                            if let Some(figures) =
                                monitor.visible_held_figures(process.pid, options.hidden)
                            {
                                print_row(&label(process), 4, &figures, "");
                            }
                            monitor.visible_held(
                                process.pid,
                                options.sort,
                                &options.filter,
                                options.hidden,
                                &mut held,
                            );
                            for process in held.iter().filter_map(|&pid| monitor.process(pid)) {
                                print_process(&label(process), process, 6);
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "\n{} processes in {} groups",
        monitor.process_count(),
        monitor.group_count()
    );
    0
}

fn print_group(group: &TrackedGroup, figures: &GroupFigures) {
    let note = match (figures.unreadable, group.kind()) {
        (0, Kind::App | Kind::Other) => String::new(),
        (0, Kind::System) => "  (system)".to_owned(),
        (hidden, _) => format!("  ({hidden} not readable without root)"),
    };
    print_row(&group.name, 0, figures, &note);
}

/// Width of the name column.
const NAME_WIDTH: usize = 42;

fn print_row(name: &str, indent: usize, figures: &GroupFigures, note: &str) {
    let width = NAME_WIDTH - indent;
    println!(
        "{:indent$}{:<width$} {:>5} {:>7} {:>10}{note}",
        "",
        truncate(name, width),
        figures.members,
        figures
            .readable_cpu()
            .map_or(MISSING.to_owned(), format::cpu),
        figures
            .readable_memory()
            .map_or(MISSING.to_owned(), format::memory),
    );
}

fn print_process(label: &str, process: &TrackedProcess, indent: usize) {
    let width = NAME_WIDTH - indent;
    println!(
        "{:indent$}{:<width$} {:>5} {:>7} {:>10}",
        "",
        truncate(label, width),
        "",
        process.cpu.map_or(MISSING.to_owned(), format::cpu),
        process.memory.map_or(MISSING.to_owned(), format::memory),
    );
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else {
        let mut short: String = text.chars().take(width - 1).collect();
        short.push('…');
        short
    }
}
