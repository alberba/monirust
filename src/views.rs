//! The views the window can show: each view's table columns, bottom panels
//! and the figures it needs sampled.
//!
//! A view is data, not code of its own: the toolbar, the View menu, the
//! outline and the summary bar all read [`VIEWS`]. Adding a view means adding
//! its [`Column`]s, any new [`Panel`]s and one entry here; the existing views
//! stay as they are.

use crate::format::{MISSING, Memory};
use crate::monitor::{Column, HiddenCounts, Needs, Sort, Summary};

/// One panel of the bottom summary bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    /// System, User and Idle, as percentages of the whole machine.
    Cpu,
    /// Physical Memory, Memory Used, Cached Files and Swap Used.
    Memory,
    /// Processes and Apps.
    Counts,
    /// Threads running on the whole machine.
    Threads,
    /// Number of processes.
    Processes,
}

impl Panel {
    /// Labels shown in secondary text, one per line.
    pub fn labels(self) -> &'static str {
        match self {
            Panel::Cpu => "System:\nUser:\nIdle:",
            Panel::Memory => "Physical Memory:\nMemory Used:\nCached Files:\nSwap Used:",
            Panel::Counts => "Processes:\nApps:",
            Panel::Threads => "Threads:",
            Panel::Processes => "Processes:",
        }
    }

    /// Width reserved for the figures next to the labels, in points.
    pub fn value_width(self) -> f64 {
        match self {
            Panel::Cpu => 64.0,
            Panel::Memory => 76.0,
            Panel::Counts => 48.0,
            Panel::Threads => 48.0,
            Panel::Processes => 48.0,
        }
    }

    /// Whole-machine figures this panel shows.
    pub fn needs(self) -> Needs {
        match self {
            Panel::Cpu => Needs {
                system_cpu: true,
                ..Needs::NONE
            },
            Panel::Memory => Needs {
                system_memory: true,
                ..Needs::NONE
            },
            Panel::Threads => Needs {
                system_threads: true,
                ..Needs::NONE
            },
            Panel::Counts | Panel::Processes => Needs::NONE,
        }
    }

    /// The figures of this panel, one per line, with `decimal` as the decimal
    /// separator. Figures macOS does not disclose show [`MISSING`].
    pub fn value(self, summary: &Summary, counts: Counts, decimal: char) -> String {
        let mut out = String::new();
        match self {
            Panel::Cpu => {
                for (index, value) in [summary.cpu_system, summary.cpu_user, summary.cpu_idle]
                    .into_iter()
                    .enumerate()
                {
                    if index > 0 {
                        out.push('\n');
                    }
                    let _ = write_percent(&mut out, value, decimal);
                }
            }
            Panel::Memory => {
                let memory = summary.memory;
                for (index, bytes) in [
                    memory.physical,
                    memory.used,
                    memory.cached,
                    memory.swap_used,
                ]
                .into_iter()
                .enumerate()
                {
                    if index > 0 {
                        out.push('\n');
                    }
                    Memory::new(bytes).write(&mut out, decimal);
                }
            }
            Panel::Counts => {
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!("{}\n{}", counts.processes, counts.apps),
                );
            }
            Panel::Threads => match summary.threads {
                Some(threads) => {
                    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{threads}"));
                }
                None => out.push_str(MISSING),
            },
            Panel::Processes => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{}", counts.processes));
            }
        }
        out
    }

    /// Labels and figures of this panel, one line each, with an indented
    /// `Hidden:` line under a count when the visibility options hide rows
    /// from it.
    pub fn lines(
        self,
        summary: &Summary,
        counts: Counts,
        hidden: HiddenCounts,
        decimal: char,
    ) -> (String, String) {
        match self {
            Panel::Counts => {
                let mut labels = String::from("Processes:");
                let mut values = counts.processes.to_string();
                if hidden.processes > 0 {
                    labels.push_str("\n  Hidden:");
                    values.push_str(&format!("\n{}", hidden.processes));
                }
                labels.push_str("\nApps:");
                values.push_str(&format!("\n{}", counts.apps));
                if hidden.apps > 0 {
                    labels.push_str("\n  Hidden:");
                    values.push_str(&format!("\n{}", hidden.apps));
                }
                (labels, values)
            }
            Panel::Processes => {
                let mut labels = String::from("Processes:");
                let mut values = counts.processes.to_string();
                if hidden.processes > 0 {
                    labels.push_str("\n  Hidden:");
                    values.push_str(&format!("\n{}", hidden.processes));
                }
                (labels, values)
            }
            _ => (
                self.labels().to_owned(),
                self.value(summary, counts, decimal),
            ),
        }
    }
}

/// Counts shown by panels that just repeat what [`Monitor`] already tracks.
///
/// [`Monitor`]: crate::monitor::Monitor
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub processes: usize,
    pub apps: usize,
}

/// A selectable view of the same processes, with its own columns, sort and
/// bottom panels.
#[derive(Debug, Clone, Copy)]
pub struct View {
    /// Stable key used to remember the view, its sort and its columns.
    pub key: &'static str,
    /// Toolbar segment and View menu item title.
    pub title: &'static str,
    /// [] key equivalent without the Command modifier.
    pub shortcut: &'static str,
    /// Columns in their default order.
    pub columns: &'static [Column],
    /// Sort when the view is first shown.
    pub default_sort: Sort,
    /// Panels of the bottom summary bar, left to right.
    pub panels: &'static [Panel],
}

impl View {
    /// Figures this view shows; nothing else is read for it.
    pub fn needs(&self) -> Needs {
        let columns = self
            .columns
            .iter()
            .fold(Needs::NONE, |needs, &column| needs.union(column.needs()));
        self.panels
            .iter()
            .fold(columns, |needs, &panel| needs.union(panel.needs()))
    }
}

impl Column {
    /// Per-process figures this column shows.
    pub fn needs(self) -> Needs {
        match self {
            Column::Name | Column::Processes | Column::Pid => Needs::NONE,
            Column::Cpu => Needs {
                cpu: true,
                ..Needs::NONE
            },
            Column::CpuTime => Needs {
                cpu_time: true,
                ..Needs::NONE
            },
            Column::Threads => Needs {
                threads: true,
                ..Needs::NONE
            },
            Column::Memory => Needs {
                memory: true,
                ..Needs::NONE
            },
            Column::CompressedMemory => Needs {
                compressed: true,
                ..Needs::NONE
            },
        }
    }
}

/// Today's window: all processes, sorted by memory.
pub const ALL: View = View {
    key: "all",
    title: "All",
    shortcut: "1",
    columns: &[
        Column::Name,
        Column::Cpu,
        Column::Memory,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::Memory,
        ascending: false,
    },
    panels: &[Panel::Cpu, Panel::Memory, Panel::Counts],
};

/// Processor-focused view with CPU time, threads and machine thread count.
pub const CPU: View = View {
    key: "cpu",
    title: "CPU",
    shortcut: "2",
    columns: &[
        Column::Name,
        Column::Cpu,
        Column::CpuTime,
        Column::Threads,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::Cpu,
        ascending: false,
    },
    panels: &[Panel::Cpu, Panel::Threads, Panel::Processes],
};

/// Memory-focused view with compressed memory and machine memory figures.
pub const MEMORY: View = View {
    key: "memory",
    title: "Memory",
    shortcut: "3",
    columns: &[
        Column::Name,
        Column::Memory,
        Column::CompressedMemory,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::Memory,
        ascending: false,
    },
    panels: &[Panel::Memory],
};

/// Every view, in toolbar and View menu order.
pub const VIEWS: &[View] = &[ALL, CPU, MEMORY];

/// Index of the view with `key`, if it is one this build knows about.
pub fn find(key: &str) -> Option<usize> {
    VIEWS.iter().position(|view| view.key == key)
}

fn write_percent(out: &mut String, value: f32, decimal: char) -> std::fmt::Result {
    use std::fmt::Write;
    let start = out.len();
    write!(out, "{value:.2}")?;
    if decimal != '.' {
        // Only the figure just written can contain a dot here.
        let figure = out[start..].replace('.', &decimal.to_string());
        out.truncate(start);
        out.push_str(&figure);
    }
    out.push_str(" %");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::MemoryStats;

    #[test]
    fn views_match_the_three_tables() {
        assert_eq!(VIEWS.len(), 3);
        assert_eq!(ALL.title, "All");
        assert_eq!(CPU.title, "CPU");
        assert_eq!(MEMORY.title, "Memory");
        assert_eq!(
            ALL.columns,
            &[
                Column::Name,
                Column::Cpu,
                Column::Memory,
                Column::Processes,
                Column::Pid,
            ]
        );
        assert_eq!(
            CPU.columns,
            &[
                Column::Name,
                Column::Cpu,
                Column::CpuTime,
                Column::Threads,
                Column::Processes,
                Column::Pid,
            ]
        );
        assert_eq!(
            MEMORY.columns,
            &[
                Column::Name,
                Column::Memory,
                Column::CompressedMemory,
                Column::Processes,
                Column::Pid,
            ]
        );
        assert_eq!(ALL.panels, &[Panel::Cpu, Panel::Memory, Panel::Counts]);
        assert_eq!(CPU.panels, &[Panel::Cpu, Panel::Threads, Panel::Processes]);
        assert_eq!(MEMORY.panels, &[Panel::Memory]);
    }

    #[test]
    fn keys_shortcuts_titles_and_names_are_unique() {
        let mut keys: Vec<_> = VIEWS.iter().map(|view| view.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), VIEWS.len());

        let mut shortcuts: Vec<_> = VIEWS.iter().map(|view| view.shortcut).collect();
        shortcuts.sort_unstable();
        shortcuts.dedup();
        assert_eq!(shortcuts.len(), VIEWS.len());

        for view in VIEWS {
            assert!(view.columns.first() == Some(&Column::Name));
            assert!(view.columns.contains(&view.default_sort.column));
            assert!(view.default_sort.column != Column::Name);
            assert!(!view.default_sort.ascending);
        }
        assert_eq!(find("cpu"), Some(1));
        assert_eq!(find("missing"), None);
    }

    #[test]
    fn needs_only_reads_what_the_view_shows() {
        let all = ALL.needs();
        // Exactly today's sampling: per-process CPU and memory, machine CPU
        // and memory, and nothing that needs an extra call.
        assert!(all.cpu && all.memory && all.system_cpu && all.system_memory);
        assert!(!all.cpu_time && !all.threads && !all.compressed && !all.system_threads);

        let cpu = CPU.needs();
        assert!(cpu.cpu && cpu.cpu_time && cpu.threads && cpu.system_cpu && cpu.system_threads);
        assert!(!cpu.memory && !cpu.compressed && !cpu.system_memory);

        let memory = MEMORY.needs();
        assert!(memory.memory && memory.compressed && memory.system_memory);
        assert!(
            !memory.cpu
                && !memory.cpu_time
                && !memory.threads
                && !memory.system_cpu
                && !memory.system_threads
        );
    }

    #[test]
    fn panels_format_their_figures() {
        let summary = Summary {
            cpu_user: 28.62,
            cpu_system: 12.44,
            cpu_idle: 58.94,
            memory: MemoryStats {
                physical: 16 * 1024 * 1024 * 1024,
                used: 12 * 1024 * 1024 * 1024,
                cached: 2_983_294 * 1024,
                swap_used: 2 * 1024 * 1024 * 1024 + 512 * 1024 * 1024,
            },
            threads: Some(4110),
        };
        let counts = Counts {
            processes: 661,
            apps: 24,
        };
        assert_eq!(
            Panel::Cpu.value(&summary, counts, ','),
            "12,44 %\n28,62 %\n58,94 %"
        );
        assert_eq!(
            Panel::Memory
                .value(&summary, counts, ',')
                .lines()
                .collect::<Vec<_>>(),
            ["16,00 GB", "12,00 GB", "2,85 GB", "2,50 GB"]
        );
        assert_eq!(Panel::Counts.value(&summary, counts, '.'), "661\n24");
        assert_eq!(Panel::Threads.value(&summary, counts, '.'), "4110");
        assert_eq!(Panel::Processes.value(&summary, counts, '.'), "661");
        let mut missing = summary;
        missing.threads = None;
        assert_eq!(Panel::Threads.value(&missing, counts, '.'), MISSING);
    }

    #[test]
    fn counts_lines_add_hidden_rows() {
        let summary = Summary::default();
        let counts = Counts {
            processes: 10,
            apps: 3,
        };
        let hidden = HiddenCounts {
            processes: 2,
            apps: 1,
        };
        let (labels, values) = Panel::Counts.lines(&summary, counts, hidden, '.');
        assert_eq!(labels, "Processes:\n  Hidden:\nApps:\n  Hidden:");
        assert_eq!(values, "10\n2\n3\n1");
        let (labels, values) = Panel::Processes.lines(&summary, counts, hidden, '.');
        assert_eq!(labels, "Processes:\n  Hidden:");
        assert_eq!(values, "10\n2");
        let (labels, values) = Panel::Counts.lines(&summary, counts, HiddenCounts::default(), '.');
        assert_eq!(labels, Panel::Counts.labels());
        assert_eq!(values, Panel::Counts.value(&summary, counts, '.'));
        let (labels, _) = Panel::Memory.lines(&summary, counts, hidden, '.');
        assert_eq!(labels, Panel::Memory.labels());
    }
}
