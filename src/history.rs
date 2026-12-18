//! History graphs: a fixed-size ring buffer of samples and the data that
//! describes how to draw them.
//!
//! The window draws these samples with AppKit (`src/app/graph.rs`); this
//! module holds the UI-free part so tests cover the buffer and so other views
//! (Disk, Network, Energy) can describe their own series.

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

/// What a graph draws: how many series, how they combine and their colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphSpec {
    /// How the series combine.
    pub mode: Mode,
    /// Number of values used in each [`Reading`].
    pub series: usize,
    /// Fixed colour per series, or one palette indexed by [`Reading::ink`]
    /// when `per_sample_ink` is set.
    pub inks: &'static [Ink],
    /// Whether each sample picks its own colour from `inks`.
    pub per_sample_ink: bool,
}

/// One sample: each series as a fraction of the graph's full height
/// (`0.0..=1.0`), plus the palette index when the graph is coloured sample by
/// sample.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub values: [f32; MAX_SERIES],
    pub ink: u8,
}

impl Reading {
    /// Builds a reading from the leading values; remaining series stay zero.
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
}

/// Number of 1-point samples that fit across a graph `width` points wide.
pub fn capacity_for_width(width: f64) -> usize {
    if !width.is_finite() || width < 1.0 {
        return 0;
    }
    width.floor() as usize
}

/// A fixed-capacity ring buffer of samples, oldest first when iterated.
#[derive(Debug, Clone, Default)]
pub struct History {
    samples: Vec<Reading>,
    next: usize,
    len: usize,
}

impl History {
    pub fn with_capacity(capacity: usize) -> Self {
        History {
            samples: vec![Reading::default(); capacity],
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
    }

    /// Changes how many samples fit, keeping the newest ones in order.
    pub fn set_capacity(&mut self, capacity: usize) {
        let old_capacity = self.samples.len();
        if capacity == old_capacity {
            return;
        }
        let keep = self.len.min(capacity);
        let mut samples = vec![Reading::default(); capacity];
        if old_capacity > 0 && keep > 0 {
            let oldest = (self.next + old_capacity - self.len) % old_capacity;
            let skip = self.len - keep;
            for (offset, slot) in samples.iter_mut().take(keep).enumerate() {
                *slot = self.samples[(oldest + skip + offset) % old_capacity];
            }
        }
        self.next = if capacity == 0 { 0 } else { keep % capacity };
        self.len = keep;
        self.samples = samples;
    }

    /// Adds `sample` as the newest one, dropping the oldest if full.
    pub fn push(&mut self, sample: Reading) {
        let capacity = self.samples.len();
        if capacity == 0 {
            return;
        }
        self.samples[self.next] = sample;
        self.next = (self.next + 1) % capacity;
        if self.len < capacity {
            self.len += 1;
        }
    }

    /// The sample `index` places from the oldest, if it exists.
    pub fn get(&self, index: usize) -> Option<Reading> {
        if index >= self.len || self.samples.is_empty() {
            return None;
        }
        let capacity = self.samples.len();
        let oldest = (self.next + capacity - self.len) % capacity;
        Some(self.samples[(oldest + index) % capacity])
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
}
