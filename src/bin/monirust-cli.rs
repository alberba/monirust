//! Command-line view: prints one row per application and exits.

use std::time::Duration;

use monirust::format::{self, MISSING};
use monirust::group::Kind;
use monirust::monitor::{Column, Filter, GroupFigures, Hidden, Monitor, Sort, TrackedGroup};

const USAGE: &str = "\
Usage: monirust-cli [--cpu] [--expand] [--top N] [--filter TEXT] [--hide-macos] [--hide-apple]

  --cpu          sort by CPU instead of memory
  --expand       list the processes inside each group
  --top N        show only the first N groups
  --filter TEXT  show only groups and processes whose name contains TEXT
  --hide-macos   hide the macOS group
  --hide-apple   hide apps signed by Apple";

fn main() {
    let mut sort = Sort::default();
    let mut expand = false;
    let mut top = usize::MAX;
    let mut filter = Filter::default();
    let mut hidden = Hidden::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cpu" => sort.column = Column::Cpu,
            "--expand" => expand = true,
            "--hide-macos" => hidden.macos = true,
            "--hide-apple" => hidden.apple = true,
            "--top" => match args.next().and_then(|value| value.parse().ok()) {
                Some(count) => top = count,
                None => exit_with_usage(),
            },
            "--filter" => match args.next() {
                Some(text) => filter = Filter::new(&text),
                None => exit_with_usage(),
            },
            _ => exit_with_usage(),
        }
    }

    // CPU usage is a rate, so it needs two samples.
    let mut monitor = Monitor::new();
    monitor.refresh();
    std::thread::sleep(Duration::from_secs(1));
    monitor.refresh();

    let mut groups = Vec::new();
    monitor.visible_groups(sort, &filter, hidden, &mut groups);
    let mut members = Vec::new();

    println!(
        "{:<34} {:>5} {:>7} {:>10}",
        "NAME", "PROCS", "CPU %", "MEMORY"
    );
    for &id in groups.iter().take(top) {
        let Some(group) = monitor.group(id) else {
            continue;
        };
        let Some(figures) = monitor.visible_group_figures(id, &filter, hidden) else {
            continue;
        };
        print_group(group, &figures);
        if expand {
            monitor.visible_members_with_hidden(id, sort, &filter, hidden, &mut members);
            for process in members.iter().filter_map(|&pid| monitor.process(pid)) {
                let label = format!("{:>6} {}", process.pid, process.name);
                println!(
                    "  {:<32} {:>5} {:>7} {:>10}",
                    truncate(&label, 32),
                    "",
                    process.cpu.map_or(MISSING.to_owned(), format::cpu),
                    process.memory.map_or(MISSING.to_owned(), format::memory),
                );
            }
        }
    }
    println!(
        "\n{} processes in {} groups",
        monitor.process_count(),
        monitor.group_count()
    );
}

fn print_group(group: &TrackedGroup, figures: &GroupFigures) {
    let note = match (figures.unreadable, group.kind()) {
        (0, Kind::App | Kind::Other) => String::new(),
        (0, Kind::System) => "  (system)".to_owned(),
        (hidden, _) => format!("  ({hidden} not readable without root)"),
    };
    println!(
        "{:<34} {:>5} {:>7} {:>10}{note}",
        truncate(&group.name, 34),
        figures.members,
        figures
            .readable_cpu()
            .map_or(MISSING.to_owned(), format::cpu),
        figures
            .readable_memory()
            .map_or(MISSING.to_owned(), format::memory),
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

fn exit_with_usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}
