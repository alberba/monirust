//! Keeps the history graphs filling while the window cannot be seen.
//!
//! A [`Sampler`] reads only the counters behind the current view's graphs and
//! measures them against its own previous reading. It never touches the
//! [`Monitor`](crate::monitor::Monitor), whose process list and baselines wait
//! untouched for the window to come back.

use std::collections::HashMap;

use libc::pid_t;

use crate::gpu::{self, Clients};
use crate::monitor::{
    DiskSummary, Needs, NetworkSummary, PowerSummary, Summary, bytes_per_second, cpu_shares,
};
use crate::sys::{self, CpuTicks, DiskStats, MemoryPressure, NetworkTotals};

/// Shortest interval worth measuring a rate over. A window hidden for less,
/// such as one being uncovered again at once, records a gap instead.
const MIN_INTERVAL_NS: u64 = 1_000_000_000;

/// Energy counter of one process, with the start time that tells it apart
/// from another one reusing its pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Energy {
    start_ns: u64,
    energy_nj: u64,
}

/// One reading of the counters a set of graphs needs.
#[derive(Debug, Default)]
struct Counters {
    /// On the [`sys::now_ns`] clock, which stops while the Mac sleeps.
    at_ns: u64,
    cpu: Option<CpuTicks>,
    disk: Option<DiskStats>,
    network: Option<NetworkTotals>,
    energy: HashMap<pid_t, Energy>,
    gpu: Option<Clients>,
}

impl Counters {
    fn read(needs: Needs, pids: &mut Vec<pid_t>) -> Self {
        let mut energy = HashMap::new();
        if needs.system_power {
            // The one figure that is a sum over processes. Identity, name and
            // group are not needed, so only the usage is read.
            sys::list_pids(pids);
            energy.extend(pids.iter().filter_map(|&pid| {
                let usage = sys::usage(pid, false, true)?;
                let energy = Energy {
                    start_ns: usage.start_ns,
                    energy_nj: usage.energy_nj?,
                };
                Some((pid, energy))
            }));
        }
        Counters {
            at_ns: sys::now_ns(),
            cpu: needs.system_cpu.then(sys::cpu_ticks).flatten(),
            disk: needs.system_disk.then(sys::disk_stats).flatten(),
            network: needs.system_network.then(sys::network_totals).flatten(),
            energy,
            gpu: needs.system_gpu.then(gpu::clients).flatten(),
        }
    }

    /// Figures over the interval from `before` to `self`, marked fresh only
    /// where both readings have the counter.
    fn since(&self, before: &Counters) -> Summary {
        let mut summary = Summary::default();
        let elapsed = self.at_ns.saturating_sub(before.at_ns);
        if elapsed < MIN_INTERVAL_NS {
            return summary;
        }
        let rate = |now: u64, before: u64| {
            now.checked_sub(before)
                .map(|bytes| bytes_per_second(bytes, elapsed))
        };
        if let (Some(now), Some(before)) = (self.cpu, before.cpu)
            && let Some((user, system, idle)) = cpu_shares(before, now)
        {
            summary.cpu_user = user;
            summary.cpu_system = system;
            summary.cpu_idle = idle;
            summary.fresh.system_cpu = true;
        }
        if let (Some(now), Some(before)) = (self.disk, before.disk) {
            summary.disk = DiskSummary {
                bytes_read: Some(now.bytes_read),
                bytes_written: Some(now.bytes_written),
                read_rate: rate(now.bytes_read, before.bytes_read),
                write_rate: rate(now.bytes_written, before.bytes_written),
            };
            summary.fresh.system_disk = true;
        }
        if let (Some(now), Some(before)) = (self.network, before.network) {
            summary.network = NetworkSummary {
                sent: now.sent,
                received: now.received,
                sent_rate: rate(now.sent, before.sent),
                received_rate: rate(now.received, before.received),
            };
            summary.fresh.system_network = true;
        }
        if let (Some(now), Some(before)) = (&self.gpu, &before.gpu) {
            summary.gpu.usage = now.used_since(before, elapsed);
            summary.fresh.system_gpu = summary.gpu.usage.is_some();
        }
        summary.power = self.power_since(before, elapsed);
        summary.fresh.system_power = summary.power.watts.is_some();
        summary.fresh.energy = summary.fresh.system_power;
        summary
    }

    /// Average power of the processes with a known energy at both ends. One
    /// started in between spent all of its energy inside the interval; one
    /// that has exited took its counter with it and is left out.
    fn power_since(&self, before: &Counters, elapsed_ns: u64) -> PowerSummary {
        let mut spent = 0u64;
        let mut measured = false;
        for (pid, now) in &self.energy {
            let base = match before.energy.get(pid) {
                Some(old) if old.start_ns == now.start_ns => old.energy_nj,
                _ if now.start_ns >= before.at_ns => 0,
                _ => continue,
            };
            if let Some(energy) = now.energy_nj.checked_sub(base) {
                spent = spent.saturating_add(energy);
                measured = true;
            }
        }
        PowerSummary {
            readable: self.energy.len(),
            // One nanojoule per nanosecond is one watt.
            watts: measured.then(|| (spent as f64 / elapsed_ns as f64) as f32),
        }
    }
}

/// Samples the counters of one view's graphs while the window is hidden.
#[derive(Debug)]
pub struct Sampler {
    needs: Needs,
    last: Counters,
    pids: Vec<pid_t>,
}

impl Sampler {
    /// Takes the first baseline. `needs` are the figures of the graphs alone.
    pub fn new(needs: Needs) -> Self {
        let mut pids = Vec::new();
        Sampler {
            needs,
            last: Counters::read(needs, &mut pids),
            pids,
        }
    }

    /// The graphs' figures since the previous sample.
    pub fn sample(&mut self) -> Summary {
        let now = Counters::read(self.needs, &mut self.pids);
        let mut summary = now.since(&self.last);
        self.last = now;
        if self.needs.system_memory {
            summary.pressure = sys::memory_pressure();
            summary.pressure_free_percent = sys::memory_pressure_free_percent();
            summary.fresh.system_memory = true;
        } else {
            summary.pressure = MemoryPressure::default();
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views;

    const SECOND: u64 = 1_000_000_000;

    fn counters(at_ns: u64, amount: u64) -> Counters {
        Counters {
            at_ns,
            cpu: Some(CpuTicks {
                user: amount as u32,
                system: amount as u32,
                idle: 2 * amount as u32,
                nice: 0,
            }),
            disk: Some(DiskStats {
                bytes_read: amount,
                bytes_written: 2 * amount,
            }),
            network: Some(NetworkTotals {
                sent: amount,
                received: 3 * amount,
            }),
            energy: HashMap::new(),
            gpu: None,
        }
    }

    #[test]
    fn rates_cover_the_real_interval() {
        // A tick delayed from 10 s to 50 s averages over all 50 s.
        let summary = counters(60 * SECOND, 6_000).since(&counters(10 * SECOND, 1_000));
        assert_eq!(summary.cpu_user, 25.0);
        assert_eq!(summary.cpu_system, 25.0);
        assert_eq!(summary.disk.read_rate, Some(100.0));
        assert_eq!(summary.disk.write_rate, Some(200.0));
        assert_eq!(summary.network.sent_rate, Some(100.0));
        assert_eq!(summary.network.received_rate, Some(300.0));
        assert!(summary.fresh.system_cpu && summary.fresh.system_disk);
        assert!(summary.fresh.system_network && !summary.fresh.system_power);
    }

    #[test]
    fn no_figure_without_two_readings_or_a_real_interval() {
        let now = counters(10 * SECOND, 6_000);
        let missing = Counters {
            at_ns: SECOND,
            ..Counters::default()
        };
        assert_eq!(now.since(&missing).fresh, Needs::NONE);
        let just_before = counters(10 * SECOND - 1_000_000, 0);
        assert_eq!(now.since(&just_before).fresh, Needs::NONE);
        // Counters that went backwards (an interface or disk went away).
        let summary = now.since(&counters(SECOND, 9_000));
        assert_eq!(summary.network.sent_rate, None);
        assert_eq!(summary.disk.read_rate, None);
    }

    #[test]
    fn power_handles_reused_new_and_exited_processes() {
        let reading = |at_ns, processes: &[(pid_t, u64, u64)]| Counters {
            at_ns,
            energy: processes
                .iter()
                .map(|&(pid, start_ns, joules)| {
                    let energy = Energy {
                        start_ns,
                        energy_nj: joules * SECOND,
                    };
                    (pid, energy)
                })
                .collect(),
            ..Counters::default()
        };
        let before = reading(100 * SECOND, &[(1, 5, 1_000), (2, 5, 500), (3, 5, 700)]);
        let after = reading(
            110 * SECOND,
            &[
                (1, 5, 1_020),           // 20 J
                (2, 104 * SECOND, 30),   // pid reused during the interval: 30 J
                (4, 105 * SECOND, 10),   // new: 10 J
                (5, 50 * SECOND, 9_999), // unreadable before: no baseline
            ],
        );
        let power = after.since(&before).power;
        assert_eq!(power.watts, Some(6.0));
        assert_eq!(power.readable, 4);
        // Only undisclosed counters: unknown, not 0 W.
        let nothing = reading(120 * SECOND, &[]).since(&after);
        assert_eq!(nothing.power.watts, None);
        assert!(!nothing.fresh.system_power);
    }

    /// The clients of the GPU at a moment, as (id, pid, seconds used).
    fn gpu_at(second: u64, clients: &[(u64, pid_t, u64)]) -> Counters {
        let clients: Vec<_> = clients
            .iter()
            .map(|&(id, pid, used)| (id, pid, used * SECOND))
            .collect();
        Counters {
            at_ns: second * SECOND,
            gpu: Some(gpu::tests::reading(&clients)),
            ..Counters::default()
        }
    }

    #[test]
    fn the_gpu_out_of_sight_is_the_sum_of_its_clients() {
        let before = gpu_at(100, &[(1, 10, 50), (2, 20, 7)]);
        // One goes on, one closes and gives its pid to another, one opens.
        let after = gpu_at(110, &[(1, 10, 52), (3, 20, 1), (4, 30, 1)]);
        let summary = after.since(&before);
        assert_eq!(summary.gpu.usage, Some(40.0));
        assert!(summary.fresh.system_gpu);
        assert_eq!(
            gpu_at(120, &[(1, 10, 99)]).since(&after).gpu.usage,
            Some(100.0)
        );
        for unknown in [gpu_at(120, &[(1, 10, 51)]), counters(120 * SECOND, 0)] {
            let summary = unknown.since(&after);
            assert_eq!(summary.gpu.usage, None);
            assert!(!summary.fresh.system_gpu);
        }
    }

    #[test]
    fn hiding_and_showing_neither_skip_nor_repeat_gpu_time() {
        use crate::monitor::Monitor;
        // Half of the GPU all along, in bursts that no moment stands for.
        let at = |second: u64| gpu_at(second, &[(1, 10, 1_000 + second / 2)]);
        let mut monitor = Monitor::new();
        let mut visible = |second, resuming| {
            monitor.apply_gpu(at(second).gpu, second * SECOND, resuming, false);
            monitor.summary().gpu.usage
        };
        assert_eq!(visible(100, false), None);
        assert_eq!(visible(102, false), Some(50.0));
        // Hidden at 104, asked at 114, and brought up to 120 to show it.
        assert_eq!(at(114).since(&at(104)).gpu.usage, Some(50.0));
        assert_eq!(at(120).since(&at(114)).gpu.usage, Some(50.0));
        assert_eq!(visible(120, true), None, "18 s are not an interval");
        assert_eq!(visible(122, false), Some(50.0));
    }

    #[test]
    fn reads_only_what_the_graphs_need() {
        for view in views::VIEWS {
            let needs = view.graph_needs();
            let read = Counters::read(needs, &mut Vec::new());
            assert_eq!(read.cpu.is_some(), needs.system_cpu, "{}", view.title);
            assert_eq!(read.disk.is_some(), needs.system_disk);
            assert_eq!(read.network.is_some(), needs.system_network);
            assert!(needs.system_power || read.energy.is_empty());
            assert!(!needs.network, "never the NetworkStatistics manager");
            assert!(!needs.gpu, "never the figures of each process");
            let summary = Sampler::new(needs).sample();
            assert_eq!(summary.fresh.system_memory, needs.system_memory);
            let discloses = needs.system_gpu && gpu::clients().is_some();
            assert_eq!(read.gpu.is_some(), discloses, "{}", view.title);
        }
    }
}
