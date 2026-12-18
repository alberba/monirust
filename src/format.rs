//! Number formats shared by the window and the command line.
//!
//! Values are first rounded to what is displayed, so two values that print
//! the same compare equal and a refresh can skip rows whose text would not
//! change.

use std::fmt::Write;

/// Placeholder for figures macOS does not disclose without root.
pub const MISSING: &str = "—";

/// A memory size rounded the way it is displayed: whole KB below 1 MB, one
/// decimal in MB below 1 GB, two decimals in GB above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Memory {
    Kb(u64),
    MbTenths(u64),
    GbHundredths(u64),
}

const KB: f64 = 1024.0;
const MB: f64 = KB * 1024.0;
const GB: f64 = MB * 1024.0;

impl Memory {
    pub fn new(bytes: u64) -> Self {
        let bytes = bytes as f64;
        if bytes < MB {
            Memory::Kb((bytes / KB).round() as u64)
        } else if bytes < GB {
            Memory::MbTenths((bytes / MB * 10.0).round() as u64)
        } else {
            Memory::GbHundredths((bytes / GB * 100.0).round() as u64)
        }
    }

    /// Appends e.g. `412.5 MB`, with `decimal` as the decimal separator.
    pub fn write(self, out: &mut String, decimal: char) {
        let (whole, fraction, digits, unit) = match self {
            Memory::Kb(kb) => (kb, 0, 0, "KB"),
            Memory::MbTenths(tenths) => (tenths / 10, tenths % 10, 1, "MB"),
            Memory::GbHundredths(hundredths) => (hundredths / 100, hundredths % 100, 2, "GB"),
        };
        write_fixed(out, whole, fraction, digits, decimal);
        out.push(' ');
        out.push_str(unit);
    }
}

/// CPU usage rounded to one decimal, where 100 is one full core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpu(u64);

impl Cpu {
    pub fn new(percent: f32) -> Self {
        Cpu((f64::from(percent.max(0.0)) * 10.0).round() as u64)
    }

    /// Appends e.g. `12.3`, with `decimal` as the decimal separator.
    pub fn write(self, out: &mut String, decimal: char) {
        write_fixed(out, self.0 / 10, self.0 % 10, 1, decimal);
    }
}

/// Cumulative CPU time rounded to hundredths of a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTime(u64);

impl CpuTime {
    pub fn new(nanos: u64) -> Self {
        // 10 ms = one hundredth of a second; round half up.
        let hundredths = (u128::from(nanos) + 5_000_000) / 10_000_000;
        CpuTime(u64::try_from(hundredths).unwrap_or(u64::MAX))
    }

    /// Appends `M:SS.ss`, or `H:MM:SS.ss` from an hour on, with `decimal` as
    /// the decimal separator.
    pub fn write(self, out: &mut String, decimal: char) {
        let fraction = self.0 % 100;
        let total_seconds = self.0 / 100;
        let seconds = total_seconds % 60;
        let minutes = (total_seconds / 60) % 60;
        let hours = total_seconds / 3600;
        if hours > 0 {
            let _ = write!(out, "{hours}:{minutes:02}:{seconds:02}");
        } else {
            let _ = write!(out, "{minutes}:{seconds:02}");
        }
        out.push(decimal);
        let _ = write!(out, "{fraction:02}");
    }
}

fn write_fixed(out: &mut String, whole: u64, fraction: u64, digits: usize, decimal: char) {
    // Writing to a String cannot fail.
    let _ = write!(out, "{whole}");
    if digits > 0 {
        out.push(decimal);
        let _ = write!(out, "{fraction:0digits$}");
    }
}

/// A byte rate rounded the way it is displayed, using the largest binary
/// unit: `512 B/s`, `1.0 KB/s`, `1.2 MB/s`, `1.50 GB/s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rate {
    Bps(u64),
    KbTenths(u64),
    MbTenths(u64),
    GbHundredths(u64),
}

impl Rate {
    pub fn new(value: f32) -> Self {
        if !value.is_finite() || value <= 0.0 {
            return Rate::Bps(0);
        }
        let bytes = f64::from(value);
        // Each unit is chosen after rounding, so 1023.8 B/s reads 1.0 KB/s
        // and not 1024 B/s.
        let kb_tenths = (bytes / KB * 10.0).round() as u64;
        let mb_tenths = (bytes / MB * 10.0).round() as u64;
        if (bytes.round() as u64) < 1024 {
            Rate::Bps(bytes.round() as u64)
        } else if kb_tenths < 10_240 {
            Rate::KbTenths(kb_tenths)
        } else if mb_tenths < 10_240 {
            Rate::MbTenths(mb_tenths)
        } else {
            Rate::GbHundredths((bytes / GB * 100.0).round() as u64)
        }
    }

    /// Appends e.g. `1.2 MB/s`, with `decimal` as the decimal separator.
    pub fn write(self, out: &mut String, decimal: char) {
        match self {
            Rate::Bps(bytes) => {
                let _ = write!(out, "{bytes} B/s");
            }
            Rate::KbTenths(tenths) => {
                write_fixed(out, tenths / 10, tenths % 10, 1, decimal);
                out.push_str(" KB/s");
            }
            Rate::MbTenths(tenths) => {
                write_fixed(out, tenths / 10, tenths % 10, 1, decimal);
                out.push_str(" MB/s");
            }
            Rate::GbHundredths(hundredths) => {
                write_fixed(out, hundredths / 100, hundredths % 100, 2, decimal);
                out.push_str(" GB/s");
            }
        }
    }
}

/// `12.3 MB`-style text for the command line.
pub fn memory(bytes: u64) -> String {
    let mut out = String::new();
    Memory::new(bytes).write(&mut out, '.');
    out
}

pub fn cpu(percent: f32) -> String {
    let mut out = String::new();
    Cpu::new(percent).write(&mut out, '.');
    out
}

/// Formats a graph scale's percentage top, e.g. `100.0 %`, with `decimal`
/// as the decimal separator.
pub fn percent(value: f32, decimal: char) -> String {
    let mut out = String::new();
    Cpu::new(value).write(&mut out, decimal);
    out.push_str(" %");
    out
}

/// Formats a byte rate as the largest binary unit: `512 B/s`, `1.0 KB/s`,
/// `1.2 MB/s`, `1.50 GB/s`, with `decimal` as the decimal separator.
pub fn rate(value: f32, decimal: char) -> String {
    let mut out = String::new();
    Rate::new(value).write(&mut out, decimal);
    out
}

/// A process lifetime as the largest whole unit: `45 s`, `3 min`, `23 h`,
/// `2 d`.
pub fn age(seconds: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    if seconds < MINUTE {
        format!("{seconds} s")
    } else if seconds < HOUR {
        format!("{} min", seconds / MINUTE)
    } else if seconds < DAY {
        format!("{} h", seconds / HOUR)
    } else {
        format!("{} d", seconds / DAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_picks_the_unit_by_size() {
        assert_eq!(memory(512 * 1024), "512 KB");
        assert_eq!(memory(412 * 1024 * 1024 + 512 * 1024), "412.5 MB");
        assert_eq!(memory(3 * 1024 * 1024 * 1024 / 2), "1.50 GB");
        assert_eq!(memory(0), "0 KB");
    }

    #[test]
    fn rounding_decides_equality() {
        assert_eq!(
            Memory::new(100 * 1024 * 1024),
            Memory::new(100 * 1024 * 1024 + 1000)
        );
        assert_ne!(
            Memory::new(100 * 1024 * 1024),
            Memory::new(101 * 1024 * 1024)
        );
        assert_eq!(Cpu::new(12.34), Cpu::new(12.26));
    }

    #[test]
    fn age_uses_the_largest_whole_unit() {
        assert_eq!(age(0), "0 s");
        assert_eq!(age(45), "45 s");
        assert_eq!(age(59), "59 s");
        assert_eq!(age(60), "1 min");
        assert_eq!(age(59 * 60 + 59), "59 min");
        assert_eq!(age(60 * 60), "1 h");
        assert_eq!(age(23 * 60 * 60), "23 h");
        assert_eq!(age(24 * 60 * 60), "1 d");
        assert_eq!(age(50 * 60 * 60), "2 d");
    }

    #[test]
    fn cpu_uses_the_given_separator() {
        assert_eq!(cpu(7.06), "7.1");
        let mut out = String::new();
        Cpu::new(130.0).write(&mut out, ',');
        assert_eq!(out, "130,0");
        out.clear();
        Memory::new(2 * 1024 * 1024 * 1024).write(&mut out, ',');
        assert_eq!(out, "2,00 GB");
    }

    #[test]
    fn rates_use_the_largest_binary_unit_and_separator() {
        assert_eq!(rate(0.0, '.'), "0 B/s");
        assert_eq!(rate(-10.0, '.'), "0 B/s");
        assert_eq!(rate(f32::NAN, '.'), "0 B/s");
        assert_eq!(rate(512.4, '.'), "512 B/s");
        assert_eq!(rate(1024.0, '.'), "1.0 KB/s");
        assert_eq!(rate(1023.8, '.'), "1.0 KB/s");
        assert_eq!(rate(1024.0 * 1023.96, '.'), "1.0 MB/s");
        assert_eq!(rate(1024.0, ','), "1,0 KB/s");
        assert_eq!(rate(1.2 * 1024.0 * 1024.0, '.'), "1.2 MB/s");
        assert_eq!(rate(1.5 * 1024.0 * 1024.0 * 1024.0, '.'), "1.50 GB/s");
    }

    #[test]
    fn percent_formats_a_graph_scale_top() {
        assert_eq!(percent(100.0, '.'), "100.0 %");
        assert_eq!(percent(100.0, ','), "100,0 %");
        assert_eq!(percent(0.0, '.'), "0.0 %");
    }

    #[test]
    fn cpu_time_formats_minutes_and_hours() {
        let mut out = String::new();
        CpuTime::new(0).write(&mut out, '.');
        assert_eq!(out, "0:00.00");
        out.clear();
        CpuTime::new(67_750_000_000).write(&mut out, ',');
        assert_eq!(out, "1:07,75");
        out.clear();
        CpuTime::new(3_723_450_000_000).write(&mut out, '.');
        assert_eq!(out, "1:02:03.45");
        assert_eq!(CpuTime::new(999_999_999), CpuTime::new(1_000_000_000));
        assert_ne!(CpuTime::new(1_000_000_000), CpuTime::new(1_010_000_000));
    }
}
