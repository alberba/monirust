//! History graphs: a fixed-size ring buffer of samples and the data that
//! describes how to draw them.
//!
//! The window draws these samples with AppKit (`src/app/graph.rs`); this
//! module holds the UI-free part so tests cover the buffer and so other views
//! (Disk, Network, Energy) can describe their own series.

use crate::peaks::Moment;
use crate::sys::Clock;

/// Time each graph point stands for, in nanoseconds.
pub const SLOT_NS: u64 = 2_000_000_000;

/// Largest number of series a graph sample carries.
pub const MAX_SERIES: usize = 4;

/// How a graph combines its series vertically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Series are stacked bottom to top; the top of the last one is their sum.
    Stacked,
    /// Every series starts at the baseline and draws over the others.
    Overlaid,
}

/// Semantic system colour used by a graph, resolved by the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Blue,
    Red,
    Green,
    Yellow,
    Orange,
}

/// How a graph maps raw values to its height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// Values are divided by this fixed maximum, which fills the height.
    Fixed(f32),
    /// Values are divided by the peak in the visible history: the highest
    /// sum of the series in [`Mode::Stacked`], or the highest single series
    /// in [`Mode::Overlaid`]. Samples with a gap are ignored. The scale's
    /// top is never lower than `floor`, so a few hundred bytes per second at
    /// idle do not fill the whole height.
    PeakOfHistory { floor: f32 },
}

/// Formats a raw value at the top of a graph's scale in the graph's units,
/// with `decimal` as the decimal separator (for example `1.2 MB/s`).
pub type UnitFormatter = fn(f32, char) -> String;

/// What a graph draws: how many series, how they combine, their colours and
/// how their values map to the height.
#[derive(Debug, Clone, Copy)]
pub struct GraphSpec {
    /// What time the Mac spent asleep looks like.
    pub asleep: Asleep,
    /// How the series combine.
    pub mode: Mode,
    /// Number of values used in each [`Reading`].
    pub series: usize,
    /// Fixed colour per series, or one palette indexed by [`Reading::ink`]
    /// when `per_sample_ink` is set.
    pub inks: &'static [Ink],
    /// Whether each sample picks its own colour from `inks`.
    pub per_sample_ink: bool,
    /// How raw values map to the height of the graph.
    pub scale: Scale,
    /// Formats the value at the top of the scale in the graph's units; used
    /// by the peak label of a [`Scale::PeakOfHistory`] graph.
    pub unit: UnitFormatter,
}

/// One sample: each series as a raw value in the same units as the graph's
/// [`Scale`], the palette index when the graph is coloured sample by sample,
/// and whether the sample has no value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub values: [f32; MAX_SERIES],
    pub ink: u8,
    /// True for a sample with no value (for example the first sample after a
    /// pause): it keeps its place on the time axis, but the graph leaves its
    /// column blank and it does not affect auto-scaling.
    pub gap: bool,
}

impl Reading {
    /// Builds a reading from the leading raw values; remaining series stay
    /// zero.
    pub fn new(values: &[f32], ink: u8) -> Self {
        let mut reading = Reading {
            ink,
            ..Reading::default()
        };
        for (slot, value) in reading.values.iter_mut().zip(values) {
            *slot = *value;
        }
        reading
    }

    /// Builds a sample with no value, drawn as a gap.
    pub fn no_value(ink: u8) -> Self {
        Reading {
            ink,
            gap: true,
            ..Reading::default()
        }
    }
}

/// What a graph shows for the time the Mac was asleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asleep {
    /// The zero baseline: close to the truth for activity, which stops.
    Zero,
    /// A gap, for a level that sleep does not take to zero.
    Gap,
}

/// Graph points that have come due since the last recorded sample.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slots {
    /// Points the Mac slept through, taken to come first.
    pub asleep: usize,
    /// Points it was awake for, up to now.
    pub awake: usize,
}

/// Turns real elapsed time into graph points, so a late or slow timer still
/// moves the graph one point per [`SLOT_NS`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Timeline {
    /// Where the last point ends.
    last: Option<Clock>,
}

impl Timeline {
    /// Starts over; the next sample is one point.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// The points due at `now`. Rounding carries over to the next call, so
    /// timer jitter does not add up.
    pub fn advance(&mut self, now: Clock) -> Slots {
        let Some(last) = self.last else {
            self.last = Some(now);
            return Slots {
                asleep: 0,
                awake: 1,
            };
        };
        let round = |ns: u64| ns.saturating_add(SLOT_NS / 2) / SLOT_NS;
        let total_ns = now.total_ns.saturating_sub(last.total_ns);
        let awake_ns = now.awake_ns.saturating_sub(last.awake_ns);
        let total = round(total_ns);
        if total == 0 {
            return Slots::default();
        }
        // The newest point always belongs to the sample just taken.
        let asleep = round(total_ns.saturating_sub(awake_ns)).min(total - 1);
        let recorded = total * SLOT_NS;
        self.last = Some(Clock {
            total_ns: last.total_ns + recorded,
            // As far from `now` as the end of the last point is.
            awake_ns: (now.awake_ns + recorded).saturating_sub(total_ns),
        });
        Slots {
            asleep: asleep as usize,
            awake: (total - asleep) as usize,
        }
    }
}

/// Highest value the vertical axis shows for a graph with `scale`, `mode` and
/// `series` over the visible `history`. Returns `0.0` when there is nothing
/// to scale.
pub fn scale_max(scale: Scale, mode: Mode, series: usize, history: &History) -> f32 {
    match scale {
        Scale::Fixed(max) => {
            if max.is_finite() && max > 0.0 {
                max
            } else {
                0.0
            }
        }
        Scale::PeakOfHistory { floor } => {
            let floor = if floor.is_finite() && floor > 0.0 {
                floor
            } else {
                0.0
            };
            let series = series.min(MAX_SERIES);
            let mut peak = 0.0_f32;
            for sample in history.iter() {
                if sample.gap {
                    continue;
                }
                let value = match mode {
                    Mode::Stacked => sample
                        .values
                        .iter()
                        .take(series)
                        .copied()
                        .filter(|value| value.is_finite() && *value > 0.0)
                        .sum::<f32>(),
                    Mode::Overlaid => sample
                        .values
                        .iter()
                        .take(series)
                        .copied()
                        .filter(|value| value.is_finite())
                        .fold(0.0_f32, f32::max),
                };
                if value.is_finite() && value > peak {
                    peak = value;
                }
            }
            peak.max(floor)
        }
    }
}

/// Text for the label at the top of a graph drawn from `spec` over
/// `history`, with `decimal` as the decimal separator. Fixed scales show no
/// label; [`Scale::PeakOfHistory`] formats the scale top with the graph's
/// [`UnitFormatter`].
pub fn scale_label(spec: &GraphSpec, history: &History, decimal: char) -> Option<String> {
    match spec.scale {
        Scale::Fixed(_) => None,
        Scale::PeakOfHistory { .. } => {
            let series = spec.series.min(MAX_SERIES).min(spec.inks.len());
            let top = scale_max(spec.scale, spec.mode, series, history);
            Some((spec.unit)(top, decimal))
        }
    }
}

/// Number of 1-point samples that fit across a graph `width` points wide.
pub fn capacity_for_width(width: f64) -> usize {
    if !width.is_finite() || width < 1.0 {
        return 0;
    }
    width.floor() as usize
}

/// A sample and where it comes from, in one place so that they cannot come
/// apart.
#[derive(Debug, Clone, Default)]
struct Sample {
    reading: Reading,
    moment: Moment,
}

/// A fixed-capacity ring buffer of samples, oldest first when iterated.
#[derive(Debug, Clone, Default)]
pub struct History {
    samples: Vec<Sample>,
    next: usize,
    len: usize,
}

impl History {
    pub fn with_capacity(capacity: usize) -> Self {
        History {
            samples: vec![Sample::default(); capacity],
            next: 0,
            len: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.samples.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.next = 0;
        self.len = 0;
        // Lets go of the names of the apps.
        self.samples.fill(Sample::default());
    }

    /// Changes how many samples fit, keeping the newest ones in order.
    pub fn set_capacity(&mut self, capacity: usize) {
        let old_capacity = self.samples.len();
        if capacity == old_capacity {
            return;
        }
        let keep = self.len.min(capacity);
        let mut samples = vec![Sample::default(); capacity];
        if old_capacity > 0 && keep > 0 {
            let oldest = (self.next + old_capacity - self.len) % old_capacity;
            let skip = self.len - keep;
            for (offset, slot) in samples.iter_mut().take(keep).enumerate() {
                *slot = std::mem::take(&mut self.samples[(oldest + skip + offset) % old_capacity]);
            }
        }
        self.next = if capacity == 0 { 0 } else { keep % capacity };
        self.len = keep;
        self.samples = samples;
    }

    /// Adds `sample` as the newest one, dropping the oldest if full.
    pub fn push(&mut self, reading: Reading) {
        self.push_from(reading, Moment::default());
    }

    fn push_from(&mut self, reading: Reading, moment: Moment) {
        let capacity = self.samples.len();
        if capacity == 0 {
            return;
        }
        self.samples[self.next] = Sample { reading, moment };
        self.next = (self.next + 1) % capacity;
        if self.len < capacity {
            self.len += 1;
        }
    }

    /// Adds `reading` as the sample of `slots`. Slots it covers on its own are
    /// gaps, which the graph bridges from the previous value. Sleep shown as
    /// [`Asleep::Zero`] is the zero baseline, like any time with no history,
    /// and the reading then holds since the wake: bridging from zero would
    /// invent a ramp. `moment` goes with the reading alone, but what leads to
    /// one taken out of sight was out of sight too.
    pub fn record(&mut self, slots: Slots, reading: Reading, asleep: Asleep, moment: Moment) {
        // More than the buffer holds would only push itself out.
        let capacity = self.capacity();
        let gap = Reading::no_value(reading.ink);
        let (sleep, earlier) = match asleep {
            Asleep::Zero if slots.asleep > 0 => (Reading::default(), reading),
            _ => (gap, gap),
        };
        let hidden = moment == Moment::Hidden;
        let filled = if hidden {
            Moment::HiddenBetween
        } else {
            Moment::Between
        };
        for _ in 0..slots.asleep.min(capacity) {
            self.push_from(sleep, Moment::Asleep);
        }
        for _ in 1..slots.awake.min(capacity) {
            self.push_from(earlier, filled.clone());
        }
        if slots.awake > 0 {
            let moment = match reading.gap {
                true if hidden => Moment::HiddenBetween,
                true => Moment::Unmeasured,
                false => moment,
            };
            self.push_from(reading, moment);
        }
    }

    fn sample(&self, index: usize) -> Option<&Sample> {
        if index >= self.len || self.samples.is_empty() {
            return None;
        }
        let capacity = self.samples.len();
        let oldest = (self.next + capacity - self.len) % capacity;
        Some(&self.samples[(oldest + index) % capacity])
    }

    /// The sample `index` places from the oldest, if it exists.
    pub fn get(&self, index: usize) -> Option<Reading> {
        self.sample(index).map(|sample| sample.reading)
    }

    /// Where that sample comes from.
    pub fn moment(&self, index: usize) -> Option<&Moment> {
        self.sample(index).map(|sample| &sample.moment)
    }

    /// Samples from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = Reading> + '_ {
        (0..self.len).filter_map(|index| self.get(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(value: f32) -> Reading {
        Reading::new(&[value], 0)
    }

    fn values(history: &History) -> Vec<f32> {
        history.iter().map(|reading| reading.values[0]).collect()
    }

    #[test]
    fn reading_fills_the_leading_series() {
        let reading = Reading::new(&[0.25, 0.5, 0.75], 2);
        assert_eq!(&reading.values[..3], &[0.25, 0.5, 0.75]);
        assert_eq!(reading.values[3], 0.0);
        assert_eq!(reading.ink, 2);
        assert!(!reading.gap);
        let gap = Reading::no_value(1);
        assert!(gap.gap);
        assert_eq!(gap.ink, 1);
        assert_eq!(gap.values, [0.0; MAX_SERIES]);
    }

    #[test]
    fn fixed_scale_uses_its_maximum() {
        let history = History::with_capacity(2);
        assert_eq!(
            scale_max(Scale::Fixed(100.0), Mode::Stacked, 2, &history),
            100.0
        );
        assert_eq!(
            scale_max(Scale::Fixed(-5.0), Mode::Stacked, 2, &history),
            0.0
        );
        assert_eq!(
            scale_max(Scale::Fixed(f32::NAN), Mode::Stacked, 2, &history),
            0.0
        );
    }

    #[test]
    fn peak_of_history_scales_to_the_visible_samples_only() {
        let mut history = History::with_capacity(3);
        history.push(Reading::new(&[20.0, 30.0], 0));
        history.push(Reading::no_value(0));
        history.push(Reading::new(&[10.0, 5.0], 0));
        // Stacked uses the sum of the series and ignores gap samples.
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 0.0 },
                Mode::Stacked,
                2,
                &history
            ),
            50.0
        );
        // Overlaid uses the largest single series.
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 0.0 },
                Mode::Overlaid,
                2,
                &history
            ),
            30.0
        );
        // Only the samples that fit count: the peak drops when it scrolls out.
        history.push(Reading::new(&[15.0, 15.0], 0));
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 0.0 },
                Mode::Stacked,
                2,
                &history
            ),
            30.0
        );
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 0.0 },
                Mode::Overlaid,
                2,
                &history
            ),
            15.0
        );
        // Non-finite values are ignored.
        let mut odd = History::with_capacity(1);
        odd.push(Reading::new(&[f32::NAN, 12.0], 0));
        assert_eq!(
            scale_max(Scale::PeakOfHistory { floor: 0.0 }, Mode::Overlaid, 2, &odd),
            12.0
        );
    }

    #[test]
    fn peak_of_history_keeps_a_minimum_floor() {
        let mut history = History::with_capacity(3);
        // Idle rates stay tiny: the floor is the top of the scale.
        history.push(Reading::new(&[0.2, 0.3], 0));
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 10.0 },
                Mode::Stacked,
                2,
                &history
            ),
            10.0
        );
        // Once the visible peak rises above the floor, the peak is the top.
        history.push(Reading::new(&[12.0, 8.0], 0));
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 10.0 },
                Mode::Stacked,
                2,
                &history
            ),
            20.0
        );
        // An empty history uses the floor when it is valid.
        let empty = History::with_capacity(0);
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: 25.0 },
                Mode::Stacked,
                1,
                &empty
            ),
            25.0
        );
        // Invalid floors are ignored, as are invalid fixed maxima.
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: -5.0 },
                Mode::Stacked,
                1,
                &empty
            ),
            0.0
        );
        assert_eq!(
            scale_max(
                Scale::PeakOfHistory { floor: f32::NAN },
                Mode::Stacked,
                1,
                &empty
            ),
            0.0
        );
    }

    #[test]
    fn scale_label_is_only_shown_for_peak_scales() {
        let fixed = GraphSpec {
            asleep: Asleep::Zero,
            mode: Mode::Stacked,
            series: 2,
            inks: &[Ink::Blue, Ink::Red],
            per_sample_ink: false,
            scale: Scale::Fixed(100.0),
            unit: crate::format::percent,
        };
        let history = History::with_capacity(2);
        assert_eq!(scale_label(&fixed, &history, ','), None);

        let peak = GraphSpec {
            asleep: Asleep::Zero,
            mode: Mode::Overlaid,
            series: 1,
            inks: &[Ink::Green],
            per_sample_ink: false,
            scale: Scale::PeakOfHistory { floor: 1024.0 },
            unit: crate::format::rate,
        };
        assert_eq!(
            scale_label(&peak, &history, ','),
            Some("1,0 KB/s".to_owned())
        );
        let mut history = History::with_capacity(2);
        history.push(Reading::new(&[1_258_291.2], 0)); // 1.2 MB/s
        assert_eq!(
            scale_label(&peak, &history, '.'),
            Some("1.2 MB/s".to_owned())
        );
        let mut history = History::with_capacity(2);
        history.push(Reading::new(&[512.0], 0));
        assert_eq!(
            scale_label(&peak, &history, '.'),
            Some("1.0 KB/s".to_owned())
        );
    }

    #[test]
    fn capacity_is_one_sample_per_point() {
        assert_eq!(capacity_for_width(0.0), 0);
        assert_eq!(capacity_for_width(-10.0), 0);
        assert_eq!(capacity_for_width(f64::NAN), 0);
        assert_eq!(capacity_for_width(0.9), 0);
        assert_eq!(capacity_for_width(1.0), 1);
        assert_eq!(capacity_for_width(123.9), 123);
    }

    #[test]
    fn ring_buffer_keeps_the_newest_samples() {
        let mut history = History::with_capacity(3);
        assert!(history.is_empty());
        for value in [1.0, 2.0, 3.0] {
            history.push(sample(value));
        }
        assert_eq!(values(&history), [1.0, 2.0, 3.0]);
        assert_eq!(history.len(), 3);

        history.push(sample(4.0));
        assert_eq!(values(&history), [2.0, 3.0, 4.0]);
        assert_eq!(history.get(0).unwrap().values[0], 2.0);
        assert_eq!(history.get(2).unwrap().values[0], 4.0);
        assert!(history.get(3).is_none());

        history.clear();
        assert!(history.is_empty());
        assert_eq!(history.iter().count(), 0);
    }

    fn at(awake_ms: u64, total_ms: u64) -> Clock {
        Clock {
            awake_ns: awake_ms * 1_000_000,
            total_ns: total_ms * 1_000_000,
        }
    }

    fn slots(asleep: usize, awake: usize) -> Slots {
        Slots { asleep, awake }
    }

    #[test]
    fn timeline_follows_real_time() {
        let mut timeline = Timeline::default();
        assert_eq!(timeline.advance(at(1_000, 1_000)), slots(0, 1));
        // On time, a little late, a little early.
        assert_eq!(timeline.advance(at(3_000, 3_000)), slots(0, 1));
        assert_eq!(timeline.advance(at(5_200, 5_200)), slots(0, 1));
        assert_eq!(timeline.advance(at(7_000, 7_000)), slots(0, 1));
        // A hidden sample after 10 s, and one App Nap held back to 61 s.
        assert_eq!(timeline.advance(at(17_000, 17_000)), slots(0, 5));
        assert_eq!(timeline.advance(at(78_000, 78_000)), slots(0, 31));
        // Too soon for a point; the time still counts for the next.
        assert_eq!(timeline.advance(at(79_500, 79_500)), slots(0, 0));
        assert_eq!(timeline.advance(at(81_000, 81_000)), slots(0, 1));
        timeline.reset();
        assert_eq!(timeline.advance(at(900_000, 900_000)), slots(0, 1));
    }

    #[test]
    fn timeline_rounding_does_not_add_up() {
        let mut timeline = Timeline::default();
        timeline.advance(at(0, 0));
        let mut points = 0;
        for tick in 1..=100 {
            points += timeline.advance(at(tick * 11_300, tick * 11_300)).awake;
        }
        assert_eq!(points, 565, "1130 s at one point per 2 s");
    }

    #[test]
    fn timeline_tells_sleep_apart() {
        let mut timeline = Timeline::default();
        timeline.advance(at(0, 0));
        // Ten seconds awake around an hour asleep.
        assert_eq!(timeline.advance(at(10_000, 3_610_000)), slots(1_800, 5));
        assert_eq!(timeline.advance(at(20_000, 3_620_000)), slots(0, 5));
        // Woken at once: the newest point is still the sample's own.
        assert_eq!(timeline.advance(at(20_100, 3_720_100)), slots(49, 1));
        assert_eq!(timeline.advance(at(22_100, 3_722_100)), slots(0, 1));
    }

    #[test]
    fn record_fills_every_slot_once() {
        let mut history = History::with_capacity(8);
        history.record(slots(0, 1), sample(1.0), Asleep::Zero, Moment::Hidden);
        history.record(slots(0, 3), sample(4.0), Asleep::Zero, Moment::Hidden);
        let gaps: Vec<_> = history.iter().map(|reading| reading.gap).collect();
        assert_eq!(gaps, [false, true, true, false]);
        assert_eq!(values(&history), [1.0, 0.0, 0.0, 4.0]);
        history.record(slots(0, 0), sample(9.0), Asleep::Zero, Moment::Hidden);
        assert_eq!(history.len(), 4, "no point is due");

        // Asleep reads zero, then the figure holds since the wake.
        history.record(slots(2, 2), sample(6.0), Asleep::Zero, Moment::Hidden);
        assert_eq!(values(&history), [1.0, 0.0, 0.0, 4.0, 0.0, 0.0, 6.0, 6.0]);
        assert!(history.iter().skip(3).all(|reading| !reading.gap));

        // A night asleep costs no more than one buffer.
        history.record(
            slots(usize::MAX, 1),
            sample(3.0),
            Asleep::Zero,
            Moment::Hidden,
        );
        assert_eq!(values(&history), [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0]);
        history.record(
            slots(0, usize::MAX),
            sample(5.0),
            Asleep::Zero,
            Moment::Hidden,
        );
        assert_eq!(history.iter().filter(|reading| !reading.gap).count(), 1);
    }

    #[test]
    fn sleep_can_be_a_gap() {
        let mut history = History::with_capacity(8);
        history.record(slots(0, 1), sample(60.0), Asleep::Gap, Moment::Hidden);
        history.record(slots(3, 2), sample(50.0), Asleep::Gap, Moment::Hidden);
        let recorded: Vec<_> = history
            .iter()
            .map(|reading| (!reading.gap).then_some(reading.values[0]))
            .collect();
        // Bridged from 60 to 50, never down to 0.
        assert_eq!(recorded, [Some(60.0), None, None, None, None, Some(50.0)]);
    }

    #[test]
    fn a_zero_capacity_buffer_stays_empty() {
        let mut history = History::with_capacity(0);
        history.push(sample(1.0));
        assert!(history.is_empty());
        assert_eq!(history.capacity(), 0);
    }

    #[test]
    fn resizing_keeps_the_newest_samples_in_order() {
        let mut history = History::with_capacity(5);
        for value in 1..=5 {
            history.push(sample(value as f32));
        }
        history.push(sample(6.0));
        assert_eq!(values(&history), [2.0, 3.0, 4.0, 5.0, 6.0]);

        history.set_capacity(3);
        assert_eq!(history.capacity(), 3);
        assert_eq!(values(&history), [4.0, 5.0, 6.0]);

        history.push(sample(7.0));
        assert_eq!(values(&history), [5.0, 6.0, 7.0]);

        history.set_capacity(5);
        assert_eq!(values(&history), [5.0, 6.0, 7.0]);

        history.push(sample(8.0));
        assert_eq!(values(&history), [5.0, 6.0, 7.0, 8.0]);

        history.set_capacity(0);
        assert!(history.is_empty());
        history.set_capacity(2);
        assert!(history.is_empty());
    }

    #[test]
    fn each_point_says_where_it_comes_from() {
        let mut history = History::with_capacity(8);
        let slots = |asleep, awake| Slots { asleep, awake };
        history.record(slots(0, 1), sample(1.0), Asleep::Zero, Moment::Hidden);
        history.record(slots(2, 2), sample(2.0), Asleep::Zero, Moment::Hidden);
        let seen = Moment::Seen(Default::default());
        history.record(
            slots(0, 1),
            Reading::no_value(0),
            Asleep::Zero,
            seen.clone(),
        );
        history.record(slots(0, 1), sample(3.0), Asleep::Zero, seen.clone());
        let moments: Vec<_> = (0..8).filter_map(|i| history.moment(i)).collect();
        assert_eq!(
            moments,
            [
                &Moment::Hidden,
                &Moment::Asleep,
                &Moment::Asleep,
                &Moment::HiddenBetween,
                &Moment::Hidden,
                &Moment::Unmeasured,
                &seen,
            ]
        );
        history.record(
            slots(0, 1),
            Reading::no_value(0),
            Asleep::Zero,
            Moment::Hidden,
        );
        history.record(slots(0, 3), sample(4.0), Asleep::Zero, seen.clone());
        let moments: Vec<_> = (4..8).filter_map(|i| history.moment(i)).collect();
        assert_eq!(
            moments,
            [
                &Moment::HiddenBetween,
                &Moment::Between,
                &Moment::Between,
                &seen
            ]
        );
    }

    #[test]
    fn moments_stay_with_their_samples_through_wraps_resizes_and_resets() {
        // Even samples were read with the window hidden.
        let moment = |value: usize| match value % 2 {
            0 => Moment::Hidden,
            _ => Moment::Seen(Default::default()),
        };
        let one = Slots {
            asleep: 0,
            awake: 1,
        };
        let mut history = History::with_capacity(5);
        for step in 1..200usize {
            history.record(one, sample(step as f32), Asleep::Zero, moment(step));
            match step % 37 {
                5 => history.set_capacity(9),
                11 => history.set_capacity(3),
                17 => history.set_capacity(0),
                19 => history.set_capacity(6),
                29 => history.clear(),
                _ => {}
            }
            for index in 0..history.len() {
                let value = history.get(index).unwrap().values[0] as usize;
                assert_eq!(history.moment(index), Some(&moment(value)), "step {step}");
            }
            assert_eq!(history.moment(history.len()), None);
        }
    }

    #[test]
    fn a_point_takes_no_more_than_the_pull_request_says() {
        assert!(size_of::<Sample>() <= 88, "{}", size_of::<Sample>());
    }
}
