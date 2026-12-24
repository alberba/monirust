//! The apps that use the most CPU, for the menu of the menu bar item.
//!
//! Its figures come from the window's own sample when that has them. When it
//! does not, a [`Reader`] measures them against its own previous reading, so
//! the baselines of the [`Monitor`] stay as the window left them.

use std::collections::HashMap;
use std::rc::Rc;

use libc::pid_t;

use crate::format::Cpu;
use crate::monitor::{GroupId, Hidden, Monitor, compare_names, cpu_shares, rate};
use crate::sys::{self, CpuTicks};

/// Rows of the menu.
pub const TOP: usize = 3;

/// Shortest interval worth measuring over. A timer that is late to fire
/// because the Mac slept can leave less than it asked for.
const MIN_INTERVAL_NS: u64 = 500_000_000;

/// A row of the table, by its CPU.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: GroupId,
    pub name: Rc<str>,
    /// On the scale of the table: 100 is one core.
    pub cpu: f32,
}

/// What the menu says of the CPU.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// Share of the whole machine, as in the CPU graph.
    pub total: Option<f32>,
    /// At most [`TOP`], largest first.
    pub apps: Vec<App>,
}

impl Usage {
    /// From the last sample of `monitor`, if it measured the CPU over an
    /// interval of its own.
    pub fn of_sample(monitor: &Monitor, hidden: Hidden) -> Option<Self> {
        let summary = monitor.summary();
        summary.fresh.system_cpu.then(|| Usage {
            total: Some(summary.cpu_user + summary.cpu_system),
            apps: largest(monitor.visible_group_cpu(hidden, |process| process.cpu)),
        })
    }
}

/// The largest of `apps`. They go by the figure shown, and equal ones by name,
/// so rows that read the same do not swap places.
fn largest(mut apps: Vec<App>) -> Vec<App> {
    apps.sort_by(|a, b| {
        Cpu::new(b.cpu)
            .cmp(&Cpu::new(a.cpu))
            .then_with(|| compare_names(&a.name, &b.name))
            .then(a.id.cmp(&b.id))
    });
    apps.truncate(TOP);
    apps
}

#[derive(Debug, Clone, Copy)]
struct Spent {
    start_ns: u64,
    cpu_ns: u64,
}

#[derive(Debug, Default)]
struct Counters {
    /// On the [`sys::now_ns`] clock, which stops while the Mac sleeps.
    at_ns: u64,
    ticks: Option<CpuTicks>,
    processes: HashMap<pid_t, Spent>,
}

impl Counters {
    fn read(monitor: &Monitor) -> Self {
        let processes = monitor.processes().filter_map(|process| {
            let usage = sys::usage(process.pid, false, false)?;
            let spent = Spent {
                start_ns: usage.start_ns,
                cpu_ns: usage.cpu_ns,
            };
            Some((process.pid, spent))
        });
        Counters {
            at_ns: sys::now_ns(),
            ticks: sys::cpu_ticks(),
            processes: processes.collect(),
        }
    }

    /// Share of the machine used since `before`.
    fn total(&self, before: &Counters) -> Option<f32> {
        let (user, system, _) = cpu_shares(before.ticks?, self.ticks?)?;
        Some(user + system)
    }

    /// CPU of a process since `before`. One that was not there starts, as in
    /// the table, with its average since it started.
    fn cpu(&self, before: &Counters, pid: pid_t) -> Option<f32> {
        let now = self.processes.get(&pid)?;
        let (spent, since) = match before.processes.get(&pid) {
            Some(old) if old.start_ns == now.start_ns => {
                (now.cpu_ns.saturating_sub(old.cpu_ns), before.at_ns)
            }
            _ => (now.cpu_ns, now.start_ns),
        };
        Some(rate(spent, self.at_ns.saturating_sub(since)))
    }
}

/// Measures the CPU of the processes that a monitor has listed.
#[derive(Debug, Default)]
pub struct Reader {
    last: Option<Counters>,
}

impl Reader {
    /// Reads the counters. There is nothing to say before the second time.
    pub fn sample(&mut self, monitor: &Monitor, hidden: Hidden) -> Option<Usage> {
        self.advance(Counters::read(monitor), monitor, hidden)
    }

    fn advance(&mut self, now: Counters, monitor: &Monitor, hidden: Hidden) -> Option<Usage> {
        let Some(before) = &self.last else {
            self.last = Some(now);
            return None;
        };
        if now.at_ns.saturating_sub(before.at_ns) < MIN_INTERVAL_NS {
            return None;
        }
        let cpu = monitor.visible_group_cpu(hidden, |process| now.cpu(before, process.pid));
        let usage = Usage {
            total: now.total(before),
            apps: largest(cpu),
        };
        self.last = Some(now);
        Some(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    fn app(id: GroupId, name: &str, cpu: f32) -> App {
        App {
            id,
            name: name.into(),
            cpu,
        }
    }

    fn counters(at_ns: u64, busy: u32, processes: &[(pid_t, u64, u64)]) -> Counters {
        Counters {
            at_ns,
            ticks: Some(CpuTicks {
                user: busy,
                system: busy,
                idle: 6 * busy,
                nice: 0,
            }),
            processes: processes
                .iter()
                .map(|&(pid, start_ns, cpu_ns)| (pid, Spent { start_ns, cpu_ns }))
                .collect(),
        }
    }

    #[test]
    fn the_largest_three_go_by_the_figure_shown() {
        let apps = vec![
            app(1, "Cedar", 0.02),
            app(2, "atlas", 0.04),
            app(3, "Birch", 12.31),
            app(4, "Atlas", 12.34),
            app(5, "Delta", 250.0),
        ];
        let ids = |apps: Vec<App>| -> Vec<GroupId> { apps.iter().map(|app| app.id).collect() };
        assert_eq!(ids(largest(apps.clone())), [5, 4, 3]);
        assert_eq!(ids(largest(apps[..2].to_vec())), [2, 1]);
    }

    #[test]
    fn figures_cover_the_time_between_two_readings() {
        let before = counters(10 * SECOND, 100, &[(1, 5, SECOND), (2, 5, SECOND)]);
        let now = counters(
            12 * SECOND,
            200,
            &[
                (1, 5, 4 * SECOND),           // 3 s in 2 s
                (2, 11 * SECOND, SECOND / 2), // its number went to another one
                (3, 8 * SECOND, 2 * SECOND),  // not seen before
            ],
        );
        assert_eq!(now.total(&before), Some(25.0));
        assert_eq!(now.cpu(&before, 1), Some(150.0));
        assert_eq!(now.cpu(&before, 2), Some(50.0));
        assert_eq!(now.cpu(&before, 3), Some(50.0));
        assert_eq!(now.cpu(&before, 4), None);
    }

    #[test]
    fn there_are_no_figures_before_a_second_reading_or_too_soon() {
        let monitor = Monitor::new();
        let mut reader = Reader::default();
        let mut at = |at_ns| {
            let now = counters(at_ns, (at_ns / 1_000_000) as u32, &[]);
            reader.advance(now, &monitor, Hidden::default())
        };
        assert_eq!(at(10 * SECOND), None);
        assert_eq!(at(10 * SECOND + 1_000_000), None);
        assert_eq!(at(11 * SECOND).unwrap().total, Some(25.0));
    }

    /// The rows and sums of the menu are those of the table.
    #[test]
    fn apps_are_the_rows_of_the_table() {
        use crate::monitor::{Column, Filter, Needs, Sort};
        let _guard = crate::test_support::spawn_lock();
        let mut monitor = Monitor::new();
        monitor.refresh(Needs {
            cpu: true,
            system_cpu: true,
            ..Needs::NONE
        });
        for macos in [false, true] {
            let hidden = Hidden {
                macos,
                apple: false,
            };
            let usage = Usage::of_sample(&monitor, hidden).unwrap();
            let summary = monitor.summary();
            assert_eq!(usage.total, Some(summary.cpu_user + summary.cpu_system));
            let sort = Sort {
                column: Column::Cpu,
                ascending: false,
            };
            let everything = Filter::default();
            let mut table = Vec::new();
            monitor.visible_groups(sort, &everything, hidden, &mut table);
            assert_eq!(usage.apps.len(), TOP.min(table.len()));
            for (app, row) in usage.apps.iter().zip(table) {
                let figure = |id| {
                    let figures = monitor.visible_group_figures(id, &everything, hidden);
                    figures
                        .and_then(|figures| figures.readable_cpu())
                        .map(Cpu::new)
                };
                assert_eq!(Some(Cpu::new(app.cpu)), figure(app.id));
                assert_eq!(figure(app.id), figure(row));
                assert_eq!(app.name, monitor.group(app.id).unwrap().shown_name);
            }
        }
    }

    #[test]
    fn listing_the_apps_leaves_the_figures_of_the_window_alone() {
        use crate::monitor::Needs;
        let _guard = crate::test_support::spawn_lock();
        let needs = Needs {
            cpu: true,
            system_cpu: true,
            ..Needs::NONE
        };
        let mut monitor = Monitor::new();
        monitor.refresh(needs);
        let own = std::process::id() as pid_t;
        let shown = monitor.process(own).unwrap().cpu;
        let group = monitor.process(own).unwrap().group;
        assert!(shown.is_some());
        monitor.list_apps();
        assert_eq!(monitor.process(own).unwrap().cpu, shown);
        assert_eq!(monitor.process(own).unwrap().group, group);
        // What follows is a baseline: nothing is measured over the time out of
        // sight.
        monitor.refresh(needs);
        assert_eq!(monitor.process(own).unwrap().cpu, None);
        assert!(!monitor.summary().fresh.system_cpu);
    }
}
