//! The views the window can show: each view's table columns, bottom panels
//! and the figures it needs sampled.
//!
//! A view is data, not code of its own: the toolbar, the View menu, the
//! outline and the summary bar all read [`VIEWS`]. Adding a view means adding
//! its [`Column`]s, any new [`Panel`]s and one entry here; the existing views
//! stay as they are.

use crate::format::{MISSING, Memory, Power, Rate};
use crate::history::{Asleep, GraphSpec, Ink, Mode, Reading, Scale};
use crate::lang::{self, Lang, Text};
use crate::monitor::{Column, HiddenCounts, Needs, Sort, Summary};
use crate::sys::BatteryState;
use crate::texts;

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
    /// Whole-machine data read and written, per second and since boot.
    Disk,
    /// Machine-wide network rates and totals.
    Network,
    /// Summed power of the readable processes and, on a Mac with a battery,
    /// its charge and remaining time.
    Energy,
    /// Share of the GPU in use, and how many processes have it open.
    Gpu,
}

impl Panel {
    /// Labels shown in secondary text, one per line.
    pub fn labels(self) -> String {
        match self {
            Panel::Cpu => texts::CPU_LABELS.to_string(),
            Panel::Memory => texts::MEMORY_LABELS.to_string(),
            Panel::Counts => format!("{}\n{}", texts::PROCESSES_LABEL, texts::APPS_LABEL),
            Panel::Threads => texts::THREADS_LABEL.to_string(),
            Panel::Processes => texts::PROCESSES_LABEL.to_string(),
            Panel::Disk => texts::DISK_LABELS.to_string(),
            Panel::Network => texts::NETWORK_LABELS.to_string(),
            Panel::Gpu => texts::GPU_LABELS.to_string(),
            Panel::Energy => format!(
                "{}\n{}\n{}",
                texts::POWER_LABELS,
                texts::BATTERY_CHARGE_LABEL,
                texts::TIME_REMAINING_LABEL
            ),
        }
    }

    /// Labels that can take the place of one of [`Panel::labels`] later, so
    /// the panel is made wide enough for them from the start.
    pub fn other_labels(self) -> &'static [Text] {
        match self {
            Panel::Energy => &[texts::TIME_UNTIL_FULL_LABEL, texts::BATTERY_STATUS_LABEL],
            _ => &[],
        }
    }

    /// Width reserved for the figures next to the labels, in points.
    pub fn value_width(self) -> f64 {
        match self {
            // `100.00 %` and five digits, with little to spare: the CPU view
            // needs the rest for its graph at the minimum window width.
            Panel::Cpu => 56.0,
            // Its longer Spanish labels leave less room at the minimum window
            // width; `1536.00 GB` still fits.
            Panel::Memory if lang::current() == Lang::Es => 72.0,
            Panel::Memory => 76.0,
            Panel::Counts => 48.0,
            Panel::Threads => 42.0,
            Panel::Processes => 42.0,
            Panel::Disk => 76.0,
            Panel::Network => 88.0,
            Panel::Energy => 84.0,
            Panel::Gpu => 48.0,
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
            Panel::Disk => Needs {
                system_disk: true,
                ..Needs::NONE
            },
            Panel::Network => Needs {
                system_network: true,
                ..Needs::NONE
            },
            Panel::Energy => Needs {
                energy: true,
                system_power: true,
                battery: true,
                ..Needs::NONE
            },
            Panel::Gpu => Needs {
                gpu: true,
                system_gpu: true,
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
            Panel::Disk => {
                let disk = summary.disk;
                for (index, rate) in [disk.read_rate, disk.write_rate].into_iter().enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    match rate {
                        Some(rate) => Rate::new(rate).write(&mut out, decimal),
                        None => out.push_str(MISSING),
                    }
                }
                for bytes in [disk.bytes_read, disk.bytes_written] {
                    out.push('\n');
                    match bytes {
                        Some(bytes) => Memory::new(bytes).write(&mut out, decimal),
                        None => out.push_str(MISSING),
                    }
                }
            }
            Panel::Network => {
                let network = summary.network;
                for (index, rate) in [network.sent_rate, network.received_rate]
                    .into_iter()
                    .enumerate()
                {
                    if index > 0 {
                        out.push('\n');
                    }
                    match rate {
                        Some(rate) => Rate::new(rate).write(&mut out, decimal),
                        None => out.push_str(MISSING),
                    }
                }
                for bytes in [network.sent, network.received] {
                    out.push('\n');
                    Memory::new(bytes).write(&mut out, decimal);
                }
            }
            Panel::Gpu => {
                let gpu = summary.gpu;
                let whole = |figure: Option<String>| figure.unwrap_or_else(|| MISSING.to_owned());
                out.push_str(&whole(gpu.usage.map(|usage| format!("{usage:.0} %"))));
                out.push('\n');
                out.push_str(&whole(gpu.processes.map(|count| count.to_string())));
            }
            Panel::Energy => {
                let power = summary.power;
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!("{}\n", texts::readable_of(power.readable, counts.processes)),
                );
                match power.watts {
                    Some(watts) => Power::new(watts).write(&mut out, decimal),
                    None => out.push_str(MISSING),
                }
                if let Some(battery) = summary.battery {
                    let _ = std::fmt::Write::write_fmt(
                        &mut out,
                        format_args!(
                            "\n{} %\n{}",
                            battery.charge_percent,
                            battery_line(battery.state).1
                        ),
                    );
                }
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
                let mut labels = texts::PROCESSES_LABEL.to_string();
                let mut values = counts.processes.to_string();
                if hidden.processes > 0 {
                    labels.push_str(&format!("\n  {}", texts::HIDDEN_PROCESSES_LABEL));
                    values.push_str(&format!("\n{}", hidden.processes));
                }
                labels.push_str(&format!("\n{}", texts::APPS_LABEL));
                values.push_str(&format!("\n{}", counts.apps));
                if hidden.apps > 0 {
                    labels.push_str(&format!("\n  {}", texts::HIDDEN_APPS_LABEL));
                    values.push_str(&format!("\n{}", hidden.apps));
                }
                (labels, values)
            }
            Panel::Processes => {
                let mut labels = texts::PROCESSES_LABEL.to_string();
                let mut values = counts.processes.to_string();
                if hidden.processes > 0 {
                    labels.push_str(&format!("\n  {}", texts::HIDDEN_PROCESSES_LABEL));
                    values.push_str(&format!("\n{}", hidden.processes));
                }
                (labels, values)
            }
            Panel::Energy => {
                let mut labels = texts::POWER_LABELS.to_string();
                if let Some(battery) = summary.battery {
                    labels.push_str(&format!(
                        "\n{}\n{}",
                        texts::BATTERY_CHARGE_LABEL,
                        battery_line(battery.state).0
                    ));
                }
                (labels, self.value(summary, counts, decimal))
            }
            _ => (self.labels(), self.value(summary, counts, decimal)),
        }
    }
}

/// Label and text of the battery's last line. macOS gives a time only while
/// the battery is charging or running the Mac.
fn battery_line(state: BatteryState) -> (Text, String) {
    let time = |minutes: Option<u32>| {
        minutes.map_or_else(
            || texts::CALCULATING.to_string(),
            crate::format::hours_minutes,
        )
    };
    match state {
        BatteryState::Discharging { minutes_left } => {
            (texts::TIME_REMAINING_LABEL, time(minutes_left))
        }
        BatteryState::Charging { minutes_to_full } => {
            (texts::TIME_UNTIL_FULL_LABEL, time(minutes_to_full))
        }
        BatteryState::NotCharging => (texts::BATTERY_STATUS_LABEL, texts::NOT_CHARGING.to_string()),
        BatteryState::Charged => (
            texts::BATTERY_STATUS_LABEL,
            texts::FULLY_CHARGED.to_string(),
        ),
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

/// A history graph of the bottom panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphKind {
    /// CPU load over time: user and system stacked as percentages of the
    /// machine.
    Cpu,
    /// Memory pressure over time: the share of memory the system reports as
    /// under pressure (`100 - kern.memorystatus_level`), coloured by the
    /// system's pressure level.
    Memory,
    /// Machine block-storage throughput over time: bytes read and written
    /// per second, stacked.
    Disk,
    /// Network rates over time: bytes sent and received per second on the
    /// machine's non-loopback interfaces.
    Network,
    /// Summed power of the readable processes over time, in watts.
    Power,
    /// Share of the GPU used by all the processes over time.
    Gpu,
}

impl GraphKind {
    /// How this graph is drawn: series count, stacking, colours and scale.
    pub fn spec(self) -> GraphSpec {
        match self {
            GraphKind::Cpu => GraphSpec {
                asleep: Asleep::Zero,
                mode: Mode::Stacked,
                series: 2,
                inks: &[Ink::Blue, Ink::Red],
                per_sample_ink: false,
                scale: Scale::Fixed(100.0),
                unit: crate::format::percent,
            },
            GraphKind::Memory => GraphSpec {
                asleep: Asleep::Gap,
                mode: Mode::Overlaid,
                series: 1,
                inks: &[Ink::Green, Ink::Orange, Ink::Red],
                per_sample_ink: true,
                scale: Scale::Fixed(100.0),
                unit: crate::format::percent,
            },
            GraphKind::Disk => GraphSpec {
                asleep: Asleep::Zero,
                mode: Mode::Stacked,
                series: 2,
                inks: &[Ink::Blue, Ink::Orange],
                per_sample_ink: false,
                scale: Scale::PeakOfHistory {
                    floor: 1024.0 * 1024.0,
                },
                unit: crate::format::rate,
            },
            GraphKind::Network => GraphSpec {
                asleep: Asleep::Zero,
                mode: Mode::Overlaid,
                series: 2,
                inks: &[Ink::Orange, Ink::Blue],
                per_sample_ink: false,
                scale: Scale::PeakOfHistory { floor: 1024.0 },
                unit: crate::format::rate,
            },
            GraphKind::Power => GraphSpec {
                asleep: Asleep::Zero,
                mode: Mode::Stacked,
                series: 1,
                inks: &[Ink::Green],
                per_sample_ink: false,
                scale: Scale::PeakOfHistory { floor: 1.0 },
                unit: crate::format::readable_power,
            },
            GraphKind::Gpu => GraphSpec {
                asleep: Asleep::Zero,
                mode: Mode::Stacked,
                series: 1,
                inks: &[Ink::Blue],
                per_sample_ink: false,
                scale: Scale::Fixed(100.0),
                unit: crate::format::percent,
            },
        }
    }

    /// What it is called where it cannot be seen.
    pub fn title(self) -> Text {
        match self {
            GraphKind::Cpu => texts::CPU_GRAPH,
            GraphKind::Memory => texts::MEMORY_GRAPH,
            GraphKind::Disk => texts::DISK_GRAPH,
            GraphKind::Network => texts::NETWORK_GRAPH,
            GraphKind::Power => texts::POWER_GRAPH,
            GraphKind::Gpu => texts::GPU_GRAPH,
        }
    }

    /// What is written on it, when nothing beside it says what it plots.
    pub fn caption(self) -> Option<Text> {
        (self == GraphKind::Gpu).then_some(texts::GPU_CAPTION)
    }

    /// One sample of this graph from the current whole-machine summary, as
    /// raw values in the units of the graph's scale. A source without a
    /// fresh reading (for example the first CPU sample after a pause or
    /// view switch, or a missed tick) becomes [`Reading::no_value`], which
    /// keeps the graph's columns aligned with the other graphs.
    pub fn reading(self, summary: &Summary) -> Reading {
        let fresh = summary.fresh.includes(self.needs());
        match self {
            GraphKind::Cpu => {
                if fresh {
                    Reading::new(&[summary.cpu_user, summary.cpu_system], 0)
                } else {
                    Reading::no_value(0)
                }
            }
            GraphKind::Memory => {
                let ink = summary.pressure.index();
                if !fresh {
                    return Reading::no_value(ink);
                }
                match summary.pressure_free_percent {
                    // Pressure used: (100 - free percent), a share of 100 on
                    // the graph's Fixed(100) scale.
                    Some(free) => Reading::new(&[100.0 - free], ink),
                    None => Reading::no_value(ink),
                }
            }
            GraphKind::Disk => {
                if fresh
                    && let (Some(read), Some(write)) =
                        (summary.disk.read_rate, summary.disk.write_rate)
                {
                    Reading::new(&[read, write], 0)
                } else {
                    Reading::no_value(0)
                }
            }
            GraphKind::Network => {
                if !fresh {
                    return Reading::no_value(0);
                }
                match (summary.network.sent_rate, summary.network.received_rate) {
                    (Some(sent), Some(received)) => Reading::new(&[sent, received], 0),
                    _ => Reading::no_value(0),
                }
            }
            GraphKind::Power => match summary.power.watts {
                Some(watts) if fresh => Reading::new(&[watts], 0),
                _ => Reading::no_value(0),
            },
            GraphKind::Gpu => match summary.gpu.usage {
                Some(usage) if fresh => Reading::new(&[usage], 0),
                _ => Reading::no_value(0),
            },
        }
    }

    /// Whole-machine figures this graph shows.
    pub fn needs(self) -> Needs {
        match self {
            GraphKind::Cpu => Needs {
                system_cpu: true,
                ..Needs::NONE
            },
            GraphKind::Memory => Needs {
                system_memory: true,
                ..Needs::NONE
            },
            GraphKind::Disk => Needs {
                system_disk: true,
                ..Needs::NONE
            },
            GraphKind::Network => Needs {
                system_network: true,
                ..Needs::NONE
            },
            GraphKind::Power => Needs {
                energy: true,
                system_power: true,
                ..Needs::NONE
            },
            GraphKind::Gpu => Needs {
                system_gpu: true,
                ..Needs::NONE
            },
        }
    }
}

/// A selectable view of the same processes, with its own columns, sort and
/// bottom panels.
#[derive(Debug, Clone, Copy)]
pub struct View {
    /// Stable key used to remember the view, its sort and its columns.
    pub key: &'static str,
    /// Toolbar segment and View menu item title.
    pub title: Text,
    /// [] key equivalent without the Command modifier.
    pub shortcut: &'static str,
    /// Columns in their default order.
    pub columns: &'static [Column],
    /// Sort when the view is first shown.
    pub default_sort: Sort,
    /// Panels of the bottom summary bar, left to right.
    pub panels: &'static [Panel],
    /// History graphs of the bottom panel, in priority order: if the window
    /// is too narrow for all of them, the later ones are left out.
    pub graphs: &'static [GraphKind],
}

impl View {
    /// Figures this view shows; nothing else is read for it.
    pub fn needs(&self) -> Needs {
        let columns = self
            .columns
            .iter()
            .fold(Needs::NONE, |needs, &column| needs.union(column.needs()));
        let panels = self
            .panels
            .iter()
            .fold(columns, |needs, &panel| needs.union(panel.needs()));
        panels.union(self.graph_needs())
    }

    /// Figures the history graphs alone show: all that is read while the
    /// window cannot be seen.
    pub fn graph_needs(&self) -> Needs {
        self.graphs
            .iter()
            .fold(Needs::NONE, |needs, &graph| needs.union(graph.needs()))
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
            Column::BytesWritten | Column::BytesRead | Column::WriteRate | Column::ReadRate => {
                Needs {
                    disk: true,
                    ..Needs::NONE
                }
            }
            Column::SentBytes | Column::ReceivedBytes | Column::SentRate | Column::ReceivedRate => {
                Needs {
                    network: true,
                    ..Needs::NONE
                }
            }
            Column::Power => Needs {
                energy: true,
                ..Needs::NONE
            },
            Column::PreventingSleep => Needs {
                sleep: true,
                ..Needs::NONE
            },
            Column::Gpu | Column::GpuTime => Needs {
                gpu: true,
                ..Needs::NONE
            },
        }
    }
}

/// Today's window: all processes, sorted by memory.
pub const ALL: View = View {
    key: "all",
    title: texts::ALL,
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
    graphs: &[GraphKind::Cpu, GraphKind::Memory],
};

/// Processor-focused view with CPU time, threads and machine thread count.
pub const CPU: View = View {
    key: "cpu",
    title: texts::CPU,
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
    graphs: &[GraphKind::Cpu],
};

/// Memory-focused view with compressed memory and machine memory figures.
pub const MEMORY: View = View {
    key: "memory",
    title: texts::MEMORY,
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
    graphs: &[GraphKind::Memory],
};

/// Disk-focused view with bytes read and written since start, their rates,
/// and whole-machine block-storage figures.
pub const DISK: View = View {
    key: "disk",
    title: texts::DISK,
    shortcut: "4",
    columns: &[
        Column::Name,
        Column::BytesWritten,
        Column::BytesRead,
        Column::WriteRate,
        Column::ReadRate,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::WriteRate,
        ascending: false,
    },
    panels: &[Panel::Disk],
    graphs: &[GraphKind::Disk],
};

/// Network-focused view with per-process and machine network traffic.
pub const NETWORK: View = View {
    key: "network",
    title: texts::NETWORK,
    shortcut: "5",
    columns: &[
        Column::Name,
        Column::SentBytes,
        Column::ReceivedBytes,
        Column::SentRate,
        Column::ReceivedRate,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::ReceivedBytes,
        ascending: false,
    },
    panels: &[Panel::Network],
    graphs: &[GraphKind::Network],
};

/// Energy-focused view with each process's average power and whether it keeps
/// the Mac awake.
pub const ENERGY: View = View {
    key: "energy",
    title: texts::ENERGY,
    shortcut: "6",
    columns: &[
        Column::Name,
        Column::Power,
        Column::PreventingSleep,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::Power,
        ascending: false,
    },
    panels: &[Panel::Energy],
    graphs: &[GraphKind::Power],
};

/// GPU-focused view with each process's share of the GPU and its GPU time.
pub const GPU: View = View {
    key: "gpu",
    title: texts::GPU,
    shortcut: "7",
    columns: &[
        Column::Name,
        Column::Gpu,
        Column::GpuTime,
        Column::Processes,
        Column::Pid,
    ],
    default_sort: Sort {
        column: Column::Gpu,
        ascending: false,
    },
    panels: &[Panel::Gpu],
    graphs: &[GraphKind::Gpu],
};

/// Every view, in toolbar and View menu order.
pub const VIEWS: &[View] = &[ALL, CPU, MEMORY, DISK, NETWORK, ENERGY, GPU];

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
    use crate::monitor::{DiskSummary, GpuSummary, NetworkSummary, PowerSummary};
    use crate::sys::{Battery, MemoryStats};

    #[test]
    fn panels_speak_spanish() {
        lang::with(Lang::Es, || {
            let mut summary = Summary {
                battery: Some(Battery {
                    charge_percent: 80,
                    state: BatteryState::Charging {
                        minutes_to_full: Some(65),
                    },
                }),
                ..Summary::default()
            };
            summary.power = PowerSummary {
                watts: Some(5.214),
                readable: 415,
            };
            let counts = Counts {
                processes: 588,
                apps: 24,
            };
            let hidden = HiddenCounts {
                processes: 2,
                apps: 1,
            };
            let lines = |panel: Panel| panel.lines(&summary, counts, hidden, ',');
            assert_eq!(
                lines(Panel::Counts).0,
                "Procesos:\n  Ocultos:\nApps:\n  Ocultas:"
            );
            let (labels, values) = lines(Panel::Energy);
            assert_eq!(
                labels,
                "Procesos legibles:\nSu potencia:\nCarga restante:\nTiempo para la carga completa:"
            );
            assert_eq!(values, "415 de 588\n5,21 W\n80 %\n1:05");
        });
        // The keys the defaults store do not change with the language.
        let keys: Vec<_> = VIEWS.iter().map(|view| view.key).collect();
        assert_eq!(
            keys,
            ["all", "cpu", "memory", "disk", "network", "energy", "gpu"]
        );
    }

    #[test]
    fn views_match_the_seven_tables() {
        assert_eq!(VIEWS.len(), 7);
        assert_eq!(GPU.title.en, "GPU");
        assert_eq!(GPU.shortcut, "7");
        assert_eq!(VIEWS.last().unwrap().key, "gpu");
        assert_eq!(
            GPU.columns,
            &[
                Column::Name,
                Column::Gpu,
                Column::GpuTime,
                Column::Processes,
                Column::Pid
            ]
        );
        assert_eq!(GPU.default_sort.column, Column::Gpu);
        assert_eq!(GPU.panels, &[Panel::Gpu]);
        assert_eq!(GPU.graphs, &[GraphKind::Gpu]);
        assert_eq!(ALL.title.en, "All");
        assert_eq!(CPU.title.en, "CPU");
        assert_eq!(MEMORY.title.en, "Memory");
        assert_eq!(DISK.title.en, "Disk");
        assert_eq!(NETWORK.title.en, "Network");
        assert_eq!(NETWORK.shortcut, "5");
        assert_eq!(ENERGY.title.en, "Energy");
        assert_eq!(ENERGY.shortcut, "6");
        assert_eq!(
            ENERGY.columns,
            &[
                Column::Name,
                Column::Power,
                Column::PreventingSleep,
                Column::Processes,
                Column::Pid
            ]
        );
        assert_eq!(
            ENERGY.default_sort,
            Sort {
                column: Column::Power,
                ascending: false,
            }
        );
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
        assert_eq!(
            DISK.columns,
            &[
                Column::Name,
                Column::BytesWritten,
                Column::BytesRead,
                Column::WriteRate,
                Column::ReadRate,
                Column::Processes,
                Column::Pid,
            ]
        );
        assert_eq!(
            NETWORK.columns,
            &[
                Column::Name,
                Column::SentBytes,
                Column::ReceivedBytes,
                Column::SentRate,
                Column::ReceivedRate,
                Column::Processes,
                Column::Pid,
            ]
        );
        assert_eq!(
            NETWORK.default_sort,
            Sort {
                column: Column::ReceivedBytes,
                ascending: false,
            }
        );
        assert_eq!(ALL.panels, &[Panel::Cpu, Panel::Memory, Panel::Counts]);
        assert_eq!(CPU.panels, &[Panel::Cpu, Panel::Threads, Panel::Processes]);
        assert_eq!(MEMORY.panels, &[Panel::Memory]);
        assert_eq!(DISK.panels, &[Panel::Disk]);
        assert_eq!(NETWORK.panels, &[Panel::Network]);
        assert_eq!(ALL.graphs, &[GraphKind::Cpu, GraphKind::Memory]);
        assert_eq!(CPU.graphs, &[GraphKind::Cpu]);
        assert_eq!(MEMORY.graphs, &[GraphKind::Memory]);
        assert_eq!(DISK.graphs, &[GraphKind::Disk]);
        assert_eq!(NETWORK.graphs, &[GraphKind::Network]);
    }

    #[test]
    fn graphs_are_stacked_or_per_sample_and_use_semantic_inks() {
        let cpu = GraphKind::Cpu.spec();
        assert_eq!(cpu.mode, Mode::Stacked);
        assert_eq!(cpu.series, 2);
        assert_eq!(cpu.inks, &[Ink::Blue, Ink::Red]);
        assert!(!cpu.per_sample_ink);
        assert_eq!(cpu.scale, Scale::Fixed(100.0));

        let memory = GraphKind::Memory.spec();
        assert_eq!(memory.series, 1);
        assert_eq!(memory.inks, &[Ink::Green, Ink::Orange, Ink::Red]);
        assert!(memory.per_sample_ink);
        assert_eq!(memory.scale, Scale::Fixed(100.0));

        let disk = GraphKind::Disk.spec();
        assert_eq!(disk.mode, Mode::Stacked);
        assert_eq!(disk.series, 2);
        assert_eq!(disk.inks, &[Ink::Blue, Ink::Orange]);
        assert!(!disk.per_sample_ink);
        assert_eq!(
            disk.scale,
            Scale::PeakOfHistory {
                floor: 1024.0 * 1024.0
            }
        );
        assert_eq!((disk.unit)(1024.0, '.'), "1.0 KB/s");

        let network = GraphKind::Network.spec();
        assert_eq!(network.mode, Mode::Overlaid);
        assert_eq!(network.series, 2);
        assert_eq!(network.inks, &[Ink::Orange, Ink::Blue]);
        assert!(!network.per_sample_ink);
        assert_eq!(network.scale, Scale::PeakOfHistory { floor: 1024.0 });
        assert_eq!((network.unit)(1.2 * 1024.0 * 1024.0, '.'), "1.2 MB/s");
    }

    #[test]
    fn only_memory_pressure_leaves_a_gap_while_asleep() {
        assert_eq!(GraphKind::Memory.spec().asleep, Asleep::Gap);
        for kind in [
            GraphKind::Cpu,
            GraphKind::Disk,
            GraphKind::Network,
            GraphKind::Power,
            GraphKind::Gpu,
        ] {
            assert_eq!(kind.spec().asleep, Asleep::Zero);
        }
    }

    #[test]
    fn graph_readings_come_from_the_summary() {
        let fresh = Needs {
            system_cpu: true,
            system_memory: true,
            system_disk: true,
            system_network: true,
            ..Needs::NONE
        };
        let summary = Summary {
            cpu_user: 25.0,
            cpu_system: 10.0,
            cpu_idle: 65.0,
            memory: MemoryStats {
                physical: 1000,
                used: 400,
                cached: 100,
                swap_used: 50,
            },
            pressure: crate::sys::MemoryPressure::Warning,
            pressure_free_percent: Some(30.0),
            fresh,
            threads: None,
            disk: DiskSummary {
                bytes_read: Some(2_000),
                bytes_written: Some(4_000),
                read_rate: Some(100.0),
                write_rate: Some(200.0),
            },
            network: NetworkSummary {
                sent: 5_000,
                received: 7_000,
                sent_rate: Some(128_000.0),
                received_rate: None,
            },
            ..Summary::default()
        };
        let cpu = GraphKind::Cpu.reading(&summary);
        assert_eq!(&cpu.values[..2], &[25.0, 10.0]);
        assert!(!cpu.gap);
        let memory = GraphKind::Memory.reading(&summary);
        // 100 - 30 % free = 70 % pressure used, plotted as 0.7 of the height.
        assert_eq!(memory.values[0], 70.0);
        assert!(!memory.gap);
        assert_eq!(memory.ink, 1, "warning is the second palette colour");

        let mut critical = summary;
        critical.pressure = crate::sys::MemoryPressure::Critical;
        assert_eq!(GraphKind::Memory.reading(&critical).ink, 2);
        critical.pressure = crate::sys::MemoryPressure::Normal;
        assert_eq!(GraphKind::Memory.reading(&critical).ink, 0);
        critical.pressure_free_percent = None;
        let missing = GraphKind::Memory.reading(&critical);
        assert!(missing.gap, "an unavailable sysctl is a gap, not zero");
        assert_eq!(missing.ink, 0);

        let disk = GraphKind::Disk.reading(&summary);
        assert_eq!(&disk.values[..2], &[100.0, 200.0]);
        assert!(!disk.gap);
        assert_eq!(disk.ink, 0);
        let mut missing_disk = summary;
        missing_disk.disk.write_rate = None;
        assert!(GraphKind::Disk.reading(&missing_disk).gap);

        // A source without a fresh reading becomes a gap, never a stale or
        // zero point. The other graph in the same view still has its value.
        let stale_cpu = Summary {
            fresh: Needs {
                system_memory: true,
                system_disk: true,
                ..Needs::NONE
            },
            ..summary
        };
        assert!(GraphKind::Cpu.reading(&stale_cpu).gap);
        assert!(!GraphKind::Memory.reading(&stale_cpu).gap);
        assert!(!GraphKind::Disk.reading(&stale_cpu).gap);
        let stale_memory = Summary {
            fresh: Needs {
                system_cpu: true,
                system_disk: true,
                ..Needs::NONE
            },
            ..summary
        };
        assert!(!GraphKind::Cpu.reading(&stale_memory).gap);
        assert!(GraphKind::Memory.reading(&stale_memory).gap);
        let stale_disk = Summary {
            fresh: Needs {
                system_cpu: true,
                system_memory: true,
                ..Needs::NONE
            },
            ..summary
        };
        assert!(GraphKind::Disk.reading(&stale_disk).gap);
        assert!(!GraphKind::Cpu.reading(&stale_disk).gap);

        // Network: both rates must be present and fresh; otherwise a gap.
        let mut online = summary;
        online.network.received_rate = Some(64_000.0);
        let network = GraphKind::Network.reading(&online);
        assert_eq!(&network.values[..2], &[128_000.0, 64_000.0]);
        assert!(!network.gap);
        let mut stale_network = online;
        stale_network.fresh = Needs {
            system_network: false,
            ..Needs::NONE
        };
        assert!(GraphKind::Network.reading(&stale_network).gap);
        let mut missing_rate = online;
        missing_rate.network.received_rate = None;
        assert!(GraphKind::Network.reading(&missing_rate).gap);
    }

    #[test]
    fn a_missed_cpu_tick_appends_a_gap_and_keeps_all_graphs_aligned() {
        let mut histories: Vec<(GraphKind, crate::history::History)> = ALL
            .graphs
            .iter()
            .map(|&kind| (kind, crate::history::History::with_capacity(3)))
            .collect();
        let fresh_both = Needs {
            system_cpu: true,
            system_memory: true,
            ..Needs::NONE
        };
        let base = Summary {
            cpu_user: 20.0,
            cpu_system: 5.0,
            cpu_idle: 75.0,
            memory: MemoryStats::default(),
            pressure: crate::sys::MemoryPressure::Normal,
            pressure_free_percent: Some(60.0),
            fresh: fresh_both,
            threads: None,
            disk: DiskSummary::default(),
            ..Summary::default()
        };
        let missed_cpu = Summary {
            fresh: Needs {
                system_memory: true,
                ..Needs::NONE
            },
            ..base
        };
        for summary in [base, missed_cpu, base] {
            for (kind, history) in &mut histories {
                history.push(kind.reading(&summary));
            }
        }
        assert_eq!(histories.len(), 2);
        for (_, history) in &histories {
            assert_eq!(history.len(), 3, "every timer tick adds a slot");
        }
        let cpu: Vec<_> = histories[0].1.iter().collect();
        assert!(!cpu[0].gap);
        assert!(cpu[1].gap, "the missed CPU tick is a gap in place");
        assert!(!cpu[2].gap);
        let memory: Vec<_> = histories[1].1.iter().collect();
        assert!(memory.iter().all(|sample| !sample.gap));
        // Columns line up: sample index 1 is the gap for CPU and the value
        // for memory.
        assert_eq!(memory[1].values[0], 40.0);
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
        assert_eq!(find("disk"), Some(3));
        assert_eq!(find("network"), Some(4));
        assert_eq!(find("energy"), Some(5));
        assert_eq!(find("gpu"), Some(6));
        assert_eq!(find("missing"), None);
    }

    #[test]
    fn needs_only_reads_what_the_view_shows() {
        let all = ALL.needs();
        // Exactly today's sampling: per-process CPU and memory, machine CPU
        // and memory, and nothing that needs an extra call.
        assert!(all.cpu && all.memory && all.system_cpu && all.system_memory);
        assert!(
            !all.cpu_time
                && !all.threads
                && !all.compressed
                && !all.system_threads
                && !all.disk
                && !all.system_disk
                && !all.network
                && !all.system_network
        );

        let cpu = CPU.needs();
        assert!(cpu.cpu && cpu.cpu_time && cpu.threads && cpu.system_cpu && cpu.system_threads);
        assert!(
            !cpu.memory
                && !cpu.compressed
                && !cpu.system_memory
                && !cpu.disk
                && !cpu.system_disk
                && !cpu.network
                && !cpu.system_network
        );

        let memory = MEMORY.needs();
        assert!(memory.memory && memory.compressed && memory.system_memory);
        assert!(
            !memory.cpu
                && !memory.cpu_time
                && !memory.threads
                && !memory.system_cpu
                && !memory.system_threads
                && !memory.disk
                && !memory.system_disk
                && !memory.network
                && !memory.system_network
        );

        let disk = DISK.needs();
        assert!(disk.disk && disk.system_disk);
        assert!(
            !disk.cpu
                && !disk.cpu_time
                && !disk.threads
                && !disk.memory
                && !disk.compressed
                && !disk.system_cpu
                && !disk.system_memory
                && !disk.system_threads
                && !disk.network
                && !disk.system_network
        );

        let network = NETWORK.needs();
        assert!(network.network && network.system_network);
        assert!(
            !network.cpu
                && !network.cpu_time
                && !network.threads
                && !network.memory
                && !network.compressed
                && !network.system_cpu
                && !network.system_memory
                && !network.system_threads
                && !network.disk
                && !network.system_disk
        );

        let energy = Needs {
            energy: true,
            sleep: true,
            system_power: true,
            battery: true,
            ..Needs::NONE
        };
        assert_eq!(ENERGY.needs(), energy);
        for view in VIEWS.iter().filter(|view| view.key != ENERGY.key) {
            assert!(!view.needs().energy, "{} reads no energy", view.key);
            assert!(!view.needs().sleep, "{} reads no assertions", view.key);
            assert!(!view.needs().battery, "{} reads no battery", view.key);
            assert!(!view.needs().system_power);
        }

        let gpu = Needs {
            gpu: true,
            system_gpu: true,
            ..Needs::NONE
        };
        assert_eq!(GPU.needs(), gpu);
        // Out of sight, only the machine's figure: no client is listed.
        assert_eq!(
            GPU.graph_needs(),
            Needs {
                system_gpu: true,
                ..Needs::NONE
            }
        );
        for view in VIEWS.iter().filter(|view| view.key != GPU.key) {
            let needs = view.needs();
            assert!(!needs.gpu && !needs.system_gpu, "{} reads no GPU", view.key);
        }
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
            pressure: crate::sys::MemoryPressure::Normal,
            pressure_free_percent: Some(50.0),
            fresh: Needs::NONE,
            threads: Some(4110),
            disk: DiskSummary {
                bytes_read: Some(3 * 1024 * 1024 * 1024),
                bytes_written: Some(512 * 1024 * 1024),
                read_rate: Some(1.2 * 1024.0 * 1024.0),
                write_rate: Some(512.4),
            },
            network: NetworkSummary {
                sent: 1_500,
                received: 2_500,
                sent_rate: Some(1024.0),
                received_rate: Some(1.2 * 1024.0 * 1024.0),
            },
            ..Summary::default()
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
        assert_eq!(
            Panel::Disk
                .value(&summary, counts, ',')
                .lines()
                .collect::<Vec<_>>(),
            ["1,2 MB/s", "512 B/s", "3,00 GB", "512,0 MB"]
        );
        assert_eq!(
            Panel::Network.value(&summary, counts, ','),
            "1,0 KB/s\n1,2 MB/s\n1 KB\n2 KB"
        );
        let mut missing = summary;
        missing.threads = None;
        assert_eq!(Panel::Threads.value(&missing, counts, '.'), MISSING);
        let mut mixed = summary;
        mixed.disk.read_rate = None;
        mixed.disk.bytes_written = None;
        assert_eq!(
            Panel::Disk
                .value(&mixed, counts, '.')
                .lines()
                .collect::<Vec<_>>(),
            [MISSING, "512 B/s", "3.00 GB", MISSING]
        );
        missing.disk = DiskSummary::default();
        assert_eq!(
            Panel::Disk
                .value(&missing, counts, '.')
                .lines()
                .collect::<Vec<_>>(),
            [MISSING; 4]
        );
        missing.network.sent_rate = None;
        missing.network.received_rate = None;
        assert_eq!(
            Panel::Network.value(&missing, counts, '.'),
            "—\n—\n1 KB\n2 KB"
        );
    }

    #[test]
    fn energy_panel_says_whose_power_it_is_and_leaves_out_a_missing_battery() {
        let counts = Counts {
            processes: 588,
            apps: 24,
        };
        let lines = |battery| {
            let summary = Summary {
                power: PowerSummary {
                    readable: 415,
                    watts: Some(5.214),
                },
                battery,
                ..Summary::default()
            };
            Panel::Energy.lines(&summary, counts, HiddenCounts::default(), ',')
        };
        let (labels, values) = lines(None);
        assert_eq!(labels, "Readable Processes:\nTheir Power:");
        assert_eq!(values, "415 of 588\n5,21 W");

        let discharging = |minutes_left| BatteryState::Discharging { minutes_left };
        let charging = |minutes_to_full| BatteryState::Charging { minutes_to_full };
        for (state, label, value) in [
            (discharging(Some(192)), "Time Remaining:", "3:12"),
            (discharging(None), "Time Remaining:", "Calculating…"),
            (charging(Some(65)), "Time Until Full:", "1:05"),
            (charging(None), "Time Until Full:", "Calculating…"),
            (BatteryState::NotCharging, "Battery Status:", "Not Charging"),
            (BatteryState::Charged, "Battery Status:", "Fully Charged"),
        ] {
            let (labels, values) = lines(Some(Battery {
                charge_percent: 80,
                state,
            }));
            let last = |text: &str| text.lines().last().map(str::to_owned);
            assert_eq!(labels.lines().count(), 4);
            assert_eq!(values.lines().nth(2), Some("80 %"));
            assert_eq!(last(&labels).as_deref(), Some(label));
            assert_eq!(last(&values).as_deref(), Some(value));
        }

        let baseline = Panel::Energy.value(&Summary::default(), counts, '.');
        assert_eq!(baseline, "0 of 588\n—", "unknown is not 0 W");
    }

    #[test]
    fn power_graph_plots_only_fresh_sums() {
        let mut summary = Summary {
            power: PowerSummary {
                readable: 2,
                watts: Some(5.0),
            },
            fresh: GraphKind::Power.needs(),
            ..Summary::default()
        };
        let reading = GraphKind::Power.reading(&summary);
        assert!(!reading.gap);
        assert_eq!(reading.values[0], 5.0);
        let spec = GraphKind::Power.spec();
        assert_eq!(
            (spec.unit)(5.0, '.'),
            "5.00 W, readable processes only",
            "never the whole machine's power"
        );
        summary.fresh = Needs::NONE;
        assert!(GraphKind::Power.reading(&summary).gap);
        summary.fresh = GraphKind::Power.needs();
        summary.power.watts = None;
        assert!(GraphKind::Power.reading(&summary).gap);
    }

    #[test]
    fn gpu_panel_and_graph_tell_unknown_from_zero() {
        let read = |usage, processes| {
            let mut summary = Summary {
                gpu: GpuSummary { usage, processes },
                ..Summary::default()
            };
            summary.fresh.system_gpu = usage.is_some();
            let reading = GraphKind::Gpu.reading(&summary);
            let lines = Panel::Gpu.lines(&summary, Counts::default(), HiddenCounts::default(), ',');
            (lines.0, lines.1, reading.gap, reading.values[0])
        };
        lang::with(Lang::Es, || {
            let (labels, values, gap, value) = read(Some(74.0), Some(58));
            assert_eq!(labels, "Uso de la GPU:\nProcesos que la usan:");
            assert_eq!((values.as_str(), gap, value), ("74 %\n58", false, 74.0));
        });
        let (_, values, gap, _) = read(Some(0.0), Some(0));
        assert_eq!((values.as_str(), gap), ("0 %\n0", false));
        let (_, values, gap, _) = read(None, None);
        assert_eq!((values.as_str(), gap), ("—\n—", true));
        assert_eq!(GraphKind::Gpu.spec().scale, Scale::Fixed(100.0));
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
