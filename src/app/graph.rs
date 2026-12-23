//! One history graph of the bottom panel: an `NSView` that keeps a fixed-size
//! ring buffer of samples and draws it with `NSBezierPath` once per sample.

use std::cell::RefCell;

use monirust::history::{
    GraphSpec, History, Ink, MAX_SERIES, Mode, Reading, Slots, capacity_for_width, scale_label,
    scale_max,
};
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBezierPath, NSColor, NSFont, NSTextField, NSView};
use objc2_foundation::{MainThreadMarker, NSLocale, NSPoint, NSRect, NSSize, NSString};

pub struct Ivars {
    spec: GraphSpec,
    history: RefCell<History>,
    decimal: char,
    peak_label: Retained<NSTextField>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements and `GraphView` does not
    // implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct GraphView;

    impl GraphView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            // SAFETY: forwarding to the superclass implementation.
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.request_display();
        }
    }
);

impl GraphView {
    pub fn new(frame: NSRect, spec: GraphSpec, mtm: MainThreadMarker) -> Retained<Self> {
        let capacity = capacity_for_width(frame.size.width);
        let decimal = NSLocale::currentLocale()
            .decimalSeparator()
            .to_string()
            .chars()
            .next()
            .unwrap_or('.');
        let peak_label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        peak_label.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        peak_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        peak_label.setHidden(true);
        let this = Self::alloc(mtm).set_ivars(Ivars {
            spec,
            history: RefCell::new(History::with_capacity(capacity)),
            decimal,
            peak_label,
        });
        // SAFETY: NSView's designated initializer; the ivars are already set.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.addSubview(&view.ivars().peak_label);
        view.update_peak_label();
        view
    }

    /// Adds the sample of `slots` to the history and touches nothing on
    /// screen, unless the graph is hidden for lack of width.
    pub fn record(&self, slots: Slots, reading: Reading) {
        if self.isHidden() {
            return;
        }
        let capacity = capacity_for_width(self.bounds().size.width);
        let mut history = self.ivars().history.borrow_mut();
        if history.capacity() != capacity {
            history.set_capacity(capacity);
        }
        history.record(slots, reading, self.ivars().spec.asleep);
    }

    /// Shows what was recorded, with one redraw.
    pub fn show_history(&self) {
        if self.isHidden() {
            return;
        }
        self.update_peak_label();
        self.request_display();
    }

    /// Keeps the history to the new width and redraws after a layout change.
    pub fn frame_changed(&self) {
        if self.isHiddenOrHasHiddenAncestor() {
            return;
        }
        let capacity = capacity_for_width(self.bounds().size.width);
        self.ivars().history.borrow_mut().set_capacity(capacity);
        self.update_peak_label();
        self.request_display();
    }

    /// Shows or hides the graph. A graph that comes back starts empty.
    pub fn set_active(&self, active: bool) {
        if active == !self.isHidden() {
            return;
        }
        self.ivars().history.borrow_mut().clear();
        self.update_peak_label();
        self.setHidden(!active);
        if active {
            self.request_display();
        }
    }

    /// Shows the formatted top of a [`Scale::PeakOfHistory`] graph in a small
    /// secondary label at the top-left of the graph; fixed scales have no
    /// label.
    fn update_peak_label(&self) {
        let spec = self.ivars().spec;
        let label = &self.ivars().peak_label;
        let text = {
            let history = self.ivars().history.borrow();
            scale_label(&spec, &history, self.ivars().decimal)
        };
        let Some(text) = text else {
            label.setHidden(true);
            return;
        };
        label.setHidden(false);
        if label.stringValue().to_string() != text {
            label.setStringValue(&NSString::from_str(&text));
        }
        label.sizeToFit();
        self.place_peak_label();
    }

    fn place_peak_label(&self) {
        let bounds = self.bounds();
        let label = &self.ivars().peak_label;
        let mut frame = label.frame();
        frame.origin = NSPoint::new(4.0, (bounds.size.height - frame.size.height - 2.0).max(0.0));
        frame.size.width = frame.size.width.min((bounds.size.width - 8.0).max(0.0));
        label.setFrame(frame);
    }

    /// True while the view is attached to a window that is on screen. AppKit
    /// does not draw occluded, minimised or hidden windows, and the hidden
    /// timer only records, without asking for a redraw.
    fn window_is_visible(&self) -> bool {
        self.window().is_some_and(|window| window.isVisible())
    }

    fn request_display(&self) {
        if !self.isHiddenOrHasHiddenAncestor() && self.window_is_visible() {
            self.setNeedsDisplay(true);
        }
    }

    fn draw(&self) {
        if self.isHiddenOrHasHiddenAncestor() || !self.window_is_visible() {
            return;
        }
        let bounds = self.bounds();
        let width = bounds.size.width;
        let height = bounds.size.height;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        // The area is always drawn, so an empty or idle graph is still a
        // visible graph and not a hole in the bottom panel.
        draw_background(bounds);
        let spec = self.ivars().spec;
        {
            let mut history = self.ivars().history.borrow_mut();
            history.set_capacity(capacity_for_width(width));
            let series = spec.series.min(MAX_SERIES).min(spec.inks.len());
            if !history.is_empty() && series > 0 {
                let max = scale_max(spec.scale, spec.mode, series, &history);
                if spec.per_sample_ink {
                    let points = series_points(&history, width, |sample| {
                        (0.0, level(sample.values[0], max))
                    });
                    let mut paths: Vec<Retained<NSBezierPath>> = spec
                        .inks
                        .iter()
                        .map(|_| NSBezierPath::bezierPath())
                        .collect();
                    add_colored_areas(&mut paths, &points, height);
                    for (path, &ink) in paths.iter().zip(spec.inks) {
                        if !path.isEmpty() {
                            fill(path, ink, 1.0);
                        }
                    }
                } else if spec.mode == Mode::Stacked {
                    for (index, &ink) in spec.inks.iter().enumerate().take(series) {
                        let points = series_points(&history, width, |sample| {
                            stacked_bounds(sample, index, max)
                        });
                        if points.len() < 2 {
                            continue;
                        }
                        let path = NSBezierPath::bezierPath();
                        add_area_subpath(&path, &points, height);
                        fill(&path, ink, 1.0);
                    }
                } else {
                    for (index, &ink) in spec.inks.iter().enumerate().take(series) {
                        let points = series_points(&history, width, |sample| {
                            (0.0, level(sample.values[index], max))
                        });
                        if points.len() < 2 {
                            continue;
                        }
                        let path = NSBezierPath::bezierPath();
                        add_area_subpath(&path, &points, height);
                        // Overlaid series share the same baseline; a little
                        // transparency keeps both visible where they cross.
                        fill(&path, ink, 0.65);
                    }
                }
            }
        }
        draw_border(bounds);
    }
}

/// Subtle semantic fill behind the series so the graph area stays visible
/// with no samples or when every value is near zero.
fn draw_background(bounds: NSRect) {
    NSColor::quaternaryLabelColor().setFill();
    NSBezierPath::fillRect(bounds);
}

/// One-point semantic separator around the graph area.
fn draw_border(bounds: NSRect) {
    let inset = NSRect::new(
        NSPoint::new(bounds.origin.x + 0.5, bounds.origin.y + 0.5),
        NSSize::new(
            (bounds.size.width - 1.0).max(0.0),
            (bounds.size.height - 1.0).max(0.0),
        ),
    );
    let border = NSBezierPath::bezierPathWithRect(inset);
    border.setLineWidth(1.0);
    NSColor::separatorColor().setStroke();
    border.stroke();
}

/// Fraction of the graph height for a raw `value` on a scale whose top is
/// `max`, clamped to the graph.
fn level(value: f32, max: f32) -> f64 {
    if value.is_finite() && max.is_finite() && max > 0.0 {
        (f64::from(value) / f64::from(max)).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Lower and upper bounds (as 0..1 fractions of the height) of `series` in a
/// stacked sample on a scale whose top is `max`.
fn stacked_bounds(sample: Reading, series: usize, max: f32) -> (f64, f64) {
    let mut base = 0.0;
    for &value in sample.values.iter().take(series.min(MAX_SERIES)) {
        base = (base + level(value, max)).min(1.0);
    }
    let value = sample.values.get(series).copied().unwrap_or(0.0);
    let top = (base + level(value, max)).min(1.0);
    (base, top)
}

/// One vertex of a series' continuous area: its `x` position, the lower and
/// upper fractions of the graph height at that vertex, and the palette index
/// of the sample that colour paints the segment to its right (for per-sample
/// palettes).
#[derive(Debug, Clone, Copy, PartialEq)]
struct SeriesPoint {
    x: f64,
    lower: f64,
    upper: f64,
    ink: u8,
}

/// Turns the valid samples of `history` into a continuous series polyline in
/// a graph `width` points wide, using `bounds` for each valid sample:
///
/// - Missing history before the first sample is a flat zero baseline from the
///   left edge, ramping to the first value with the normal slope between
///   samples. In a full buffer nothing is missing: leading gaps only lost
///   their earlier end off the left edge, so the first value is held back to
///   it.
/// - A gap keeps its slot on the x axis but contributes no vertex, so the
///   line joins the neighbouring valid samples by linear interpolation.
/// - The last value is held to the right edge, including trailing gaps and
///   the newest sample's own column.
fn series_points(
    history: &History,
    width: f64,
    bounds: impl Fn(Reading) -> (f64, f64),
) -> Vec<SeriesPoint> {
    let mut points = Vec::new();
    let full = history.len() == history.capacity();
    let x0 = width - history.len() as f64;
    for (index, sample) in history.iter().enumerate() {
        if sample.gap {
            continue;
        }
        let x = x0 + index as f64;
        let (lower, upper) = bounds(sample);
        if points.is_empty() && x > 0.0 && (full || x < 1.0) {
            // Leading gaps of a full history, or a fractional width that
            // puts the oldest sample less than a column from the edge: hold
            // the value there instead of ramping up from zero.
            points.push(SeriesPoint {
                x: 0.0,
                lower,
                upper,
                ink: sample.ink,
            });
        } else if points.is_empty() && x > 0.0 {
            points.push(SeriesPoint {
                x: 0.0,
                lower: 0.0,
                upper: 0.0,
                ink: sample.ink,
            });
            let ramp_start = (x - 1.0).max(0.0);
            if ramp_start > 0.0 && ramp_start < x {
                points.push(SeriesPoint {
                    x: ramp_start,
                    lower: 0.0,
                    upper: 0.0,
                    ink: sample.ink,
                });
            }
        }
        points.push(SeriesPoint {
            x,
            lower,
            upper,
            ink: sample.ink,
        });
    }
    if let Some(&last) = points.last()
        && last.x < width
    {
        points.push(SeriesPoint { x: width, ..last });
    }
    points
}

/// Adds the closed area polygon between the upper and lower bounds of
/// `points` to `path`.
fn add_area_subpath(path: &NSBezierPath, points: &[SeriesPoint], height: f64) {
    if points.len() < 2 {
        return;
    }
    for (index, point) in points.iter().enumerate() {
        let at = NSPoint::new(point.x, point.upper * height);
        if index == 0 {
            path.moveToPoint(at);
        } else {
            path.lineToPoint(at);
        }
    }
    for point in points.iter().rev() {
        path.lineToPoint(NSPoint::new(point.x, point.lower * height));
    }
    path.closePath();
}

/// Adds a per-sample coloured polyline's area to `paths`, one path per
/// palette ink. Each segment takes the ink of the sample at its left end;
/// a gap bridge keeps the previous valid sample's ink until the next sample.
fn add_colored_areas(paths: &mut [Retained<NSBezierPath>], points: &[SeriesPoint], height: f64) {
    let Some(last_ink) = paths.len().checked_sub(1) else {
        return;
    };
    if points.len() < 2 {
        return;
    }
    let ink_of = |point: &SeriesPoint| usize::from(point.ink).min(last_ink);
    let mut start = 0;
    while start + 1 < points.len() {
        let ink = ink_of(&points[start]);
        let mut end = start + 1;
        while end + 1 < points.len() && ink_of(&points[end]) == ink {
            end += 1;
        }
        add_area_subpath(&paths[ink], &points[start..=end], height);
        start = end;
    }
}

fn ink_color(ink: Ink) -> Retained<NSColor> {
    match ink {
        Ink::Blue => NSColor::systemBlueColor(),
        Ink::Red => NSColor::systemRedColor(),
        Ink::Green => NSColor::systemGreenColor(),
        Ink::Yellow => NSColor::systemYellowColor(),
        Ink::Orange => NSColor::systemOrangeColor(),
    }
}

fn fill(path: &NSBezierPath, ink: Ink, alpha: f64) {
    let color = ink_color(ink);
    let color = if alpha < 1.0 {
        color.colorWithAlphaComponent(alpha)
    } else {
        color
    };
    color.setFill();
    path.fill();
}

#[cfg(test)]
mod tests {
    use super::*;
    use monirust::history::Asleep;

    #[test]
    fn levels_are_clamped_fractions_of_the_scale() {
        assert_eq!(level(25.0, 100.0), 0.25);
        assert_eq!(level(-1.0, 100.0), 0.0);
        assert_eq!(level(200.0, 100.0), 1.0);
        assert_eq!(level(f32::NAN, 100.0), 0.0);
        assert_eq!(level(1.0, 0.0), 0.0);
        assert_eq!(level(1.0, f32::NAN), 0.0);
    }

    #[test]
    fn stacked_bounds_accumulate_and_stop_at_the_top() {
        let sample = Reading::new(&[30.0, 50.0, 40.0], 0);
        let (low, high) = stacked_bounds(sample, 0, 100.0);
        assert_eq!(low, 0.0);
        assert!((high - 0.3).abs() < 1e-6);
        let (low, high) = stacked_bounds(sample, 1, 100.0);
        assert!((low - 0.3).abs() < 1e-6);
        assert!((high - 0.8).abs() < 1e-6);
        let full = Reading::new(&[70.0, 70.0], 0);
        let (low, high) = stacked_bounds(full, 1, 100.0);
        assert!((low - 0.7).abs() < 1e-6);
        assert_eq!(high, 1.0);
    }

    fn points(history: &History, width: f64) -> Vec<SeriesPoint> {
        series_points(history, width, |sample| (0.0, f64::from(sample.values[0])))
    }

    fn assert_points(actual: &[SeriesPoint], expected: &[(f64, f64, f64, u8)]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (point, &(x, lower, upper, ink)) in actual.iter().zip(expected) {
            assert!((point.x - x).abs() < 1e-6, "{point:?}");
            assert!((point.lower - lower).abs() < 1e-6, "{point:?}");
            assert!((point.upper - upper).abs() < 1e-6, "{point:?}");
            assert_eq!(point.ink, ink, "{point:?}");
        }
    }

    #[test]
    fn history_starts_from_a_zero_baseline_and_holds_the_newest_sample() {
        let mut history = History::with_capacity(10);
        history.push(Reading::new(&[0.25], 0));
        // One sample: flat zero from the left edge, one normal slope up to
        // the first value, then the newest sample's column to the right edge.
        assert_points(
            &points(&history, 10.0),
            &[
                (0.0, 0.0, 0.0, 0),
                (8.0, 0.0, 0.0, 0),
                (9.0, 0.0, 0.25, 0),
                (10.0, 0.0, 0.25, 0),
            ],
        );

        history.push(Reading::new(&[0.5], 0));
        assert_points(
            &points(&history, 10.0),
            &[
                (0.0, 0.0, 0.0, 0),
                (7.0, 0.0, 0.0, 0),
                (8.0, 0.0, 0.25, 0),
                (9.0, 0.0, 0.5, 0),
                (10.0, 0.0, 0.5, 0),
            ],
        );

        // Cleared, as after a width change that hid it: it starts again from 0.
        history.clear();
        history.push(Reading::new(&[0.75], 0));
        assert_points(
            &points(&history, 10.0),
            &[
                (0.0, 0.0, 0.0, 0),
                (8.0, 0.0, 0.0, 0),
                (9.0, 0.0, 0.75, 0),
                (10.0, 0.0, 0.75, 0),
            ],
        );
    }

    #[test]
    fn gaps_are_bridged_and_the_newest_end_holds_the_last_value() {
        let mut history = History::with_capacity(5);
        history.push(Reading::new(&[0.2], 0));
        history.push(Reading::no_value(0));
        history.push(Reading::new(&[0.6], 0));
        history.push(Reading::no_value(0));
        history.push(Reading::no_value(0));
        let series = points(&history, 5.0);
        // The middle gap adds no vertex: the direct segment from x=0 to
        // x=2 is linear interpolation (0.4 at the gap's x=1 column).
        // Trailing gaps and the newest column hold the last valid value.
        assert_points(
            &series,
            &[(0.0, 0.0, 0.2, 0), (2.0, 0.0, 0.6, 0), (5.0, 0.0, 0.6, 0)],
        );
        let at_gap = series[0].upper + (series[1].upper - series[0].upper) * 0.5;
        assert!((at_gap - 0.4).abs() < 1e-6);
    }

    #[test]
    fn leading_gaps_keep_the_zero_baseline_and_all_gaps_draw_nothing() {
        let mut history = History::with_capacity(4);
        history.push(Reading::no_value(0));
        history.push(Reading::no_value(0));
        history.push(Reading::new(&[0.5], 0));
        assert_points(
            &points(&history, 4.0),
            &[
                (0.0, 0.0, 0.0, 0),
                (2.0, 0.0, 0.0, 0),
                (3.0, 0.0, 0.5, 0),
                (4.0, 0.0, 0.5, 0),
            ],
        );

        let mut only_gaps = History::with_capacity(3);
        only_gaps.push(Reading::no_value(0));
        only_gaps.push(Reading::no_value(0));
        assert!(points(&only_gaps, 3.0).is_empty());
    }

    #[test]
    fn leading_gaps_of_a_full_history_hold_the_first_value() {
        // A steady 0.5 sampled every 5 slots while hidden, for longer than
        // the graph covers: whatever scrolled off, no notch at the left.
        let mut history = History::with_capacity(20);
        let hidden = Slots {
            asleep: 0,
            awake: 5,
        };
        for _ in 0..5 {
            history.record(hidden, Reading::new(&[0.5], 0), Asleep::Zero);
        }
        for _ in 0..10 {
            history.push(Reading::new(&[0.5], 0));
            let series = points(&history, 20.0);
            assert_eq!(series[0].x, 0.0);
            assert!(series.iter().all(|point| point.upper == 0.5), "{series:?}");
        }
    }

    #[test]
    fn per_sample_inks_keep_their_columns_and_bridge_with_the_previous_ink() {
        let mut history = History::with_capacity(4);
        history.push(Reading::new(&[0.2], 1));
        history.push(Reading::no_value(2));
        history.push(Reading::new(&[0.6], 2));
        // Leading baseline and ramp use the first valid sample's ink; the
        // bridge and trailing hold use the last valid sample's ink.
        let series = points(&history, 4.0);
        assert_points(
            &series,
            &[
                (0.0, 0.0, 0.0, 1),
                (1.0, 0.0, 0.2, 1),
                (3.0, 0.0, 0.6, 2),
                (4.0, 0.0, 0.6, 2),
            ],
        );
    }
}
