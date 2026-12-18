//! One history graph of the bottom panel: an `NSView` that keeps a fixed-size
//! ring buffer of samples and draws it with `NSBezierPath` once per sample.

use std::cell::RefCell;

use monirust::history::{
    GraphSpec, History, Ink, MAX_SERIES, Mode, Reading, capacity_for_width, scale_label, scale_max,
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

    /// Adds one sample and asks for one redraw, unless the graph is hidden.
    pub fn push(&self, reading: Reading) {
        if self.isHidden() {
            return;
        }
        let capacity = capacity_for_width(self.bounds().size.width);
        {
            let mut history = self.ivars().history.borrow_mut();
            if history.capacity() != capacity {
                history.set_capacity(capacity);
            }
            history.push(reading);
        }
        self.update_peak_label();
        self.request_display();
    }

    /// Empties the history; the graph starts blank until the next sample.
    pub fn clear(&self) {
        self.ivars().history.borrow_mut().clear();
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
            label.sizeToFit();
        }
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
    /// does not draw occluded, minimised or hidden windows, and the refresh
    /// timer stops when the window cannot be seen.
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
            let len = history.len();
            let series = spec.series.min(MAX_SERIES).min(spec.inks.len());
            if len > 0 && series > 0 {
                let max = scale_max(spec.scale, spec.mode, series, &history);
                let x0 = width - len as f64;
                if spec.per_sample_ink {
                    draw_per_sample(&history, &spec, x0, height, max);
                } else if spec.mode == Mode::Stacked {
                    for (index, &ink) in spec.inks.iter().enumerate().take(series) {
                        let path = NSBezierPath::bezierPath();
                        for_each_run(&history, |start, end| {
                            add_area_run(&path, &history, start, end, x0, height, |sample| {
                                stacked_bounds(sample, index, max)
                            });
                        });
                        fill(&path, ink, 1.0);
                    }
                } else {
                    for (index, &ink) in spec.inks.iter().enumerate().take(series) {
                        let path = NSBezierPath::bezierPath();
                        for_each_run(&history, |start, end| {
                            add_area_run(&path, &history, start, end, x0, height, |sample| {
                                (0.0, level(sample.values[index], max))
                            });
                        });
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

/// Calls `f(start, end)` for each maximal run of consecutive samples that
/// have a value. Gap samples split runs and are never included.
fn for_each_run(history: &History, mut f: impl FnMut(usize, usize)) {
    let mut start: Option<usize> = None;
    for (index, sample) in history.iter().enumerate() {
        if sample.gap {
            if let Some(run_start) = start.take() {
                f(run_start, index);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(run_start) = start {
        f(run_start, history.len());
    }
}

/// Adds the closed area polygon of samples `start..end` (all with a value) to
/// `path`, between the `bounds` returned for each sample.
fn add_area_run(
    path: &NSBezierPath,
    history: &History,
    start: usize,
    end: usize,
    x0: f64,
    height: f64,
    bounds: impl Fn(Reading) -> (f64, f64),
) {
    let count = end.saturating_sub(start);
    for (index, sample) in history.iter().enumerate().skip(start).take(count) {
        let (_, top) = bounds(sample);
        let x = x0 + index as f64;
        let y = top * height;
        if index == start {
            path.moveToPoint(NSPoint::new(x, y));
        } else {
            path.lineToPoint(NSPoint::new(x, y));
        }
        path.lineToPoint(NSPoint::new(x + 1.0, y));
    }
    for index in (start..end).rev() {
        let Some(sample) = history.get(index) else {
            continue;
        };
        let (bottom, _) = bounds(sample);
        let x = x0 + index as f64;
        let y = bottom * height;
        path.lineToPoint(NSPoint::new(x + 1.0, y));
        path.lineToPoint(NSPoint::new(x, y));
    }
    path.closePath();
}

/// Draws a per-sample coloured single-series graph, one path per palette ink.
fn draw_per_sample(history: &History, spec: &GraphSpec, x0: f64, height: f64, max: f32) {
    let len = history.len();
    let last_ink = spec.inks.len().saturating_sub(1);
    let ink_of = |index: usize| {
        history
            .get(index)
            .filter(|sample| !sample.gap)
            .map(|sample| usize::from(sample.ink).min(last_ink))
    };
    for (palette, &ink) in spec.inks.iter().enumerate() {
        let path = NSBezierPath::bezierPath();
        let mut any = false;
        let mut start = 0;
        while start < len {
            if ink_of(start) != Some(palette) {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < len && ink_of(end) == Some(palette) {
                end += 1;
            }
            add_single_run(&path, history, start, end, x0, height, max);
            any = true;
            start = end;
        }
        if any {
            fill(&path, ink, 1.0);
        }
    }
}

/// Adds one closed area polygon for series 0 of samples `start..end` (all
/// with a value) to `path`.
fn add_single_run(
    path: &NSBezierPath,
    history: &History,
    start: usize,
    end: usize,
    x0: f64,
    height: f64,
    max: f32,
) {
    let count = end.saturating_sub(start);
    for (index, sample) in history.iter().enumerate().skip(start).take(count) {
        let y = level(sample.values[0], max) * height;
        let x = x0 + index as f64;
        if index == start {
            path.moveToPoint(NSPoint::new(x, y));
        } else {
            path.lineToPoint(NSPoint::new(x, y));
        }
        path.lineToPoint(NSPoint::new(x + 1.0, y));
    }
    for index in (start..end).rev() {
        let x = x0 + index as f64;
        path.lineToPoint(NSPoint::new(x + 1.0, 0.0));
        path.lineToPoint(NSPoint::new(x, 0.0));
    }
    path.closePath();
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

    #[test]
    fn gaps_split_value_runs() {
        let mut history = History::with_capacity(5);
        history.push(Reading::new(&[10.0], 0));
        history.push(Reading::no_value(0));
        history.push(Reading::new(&[20.0], 0));
        history.push(Reading::new(&[30.0], 0));
        history.push(Reading::no_value(0));
        let mut runs = Vec::new();
        for_each_run(&history, |start, end| runs.push((start, end)));
        assert_eq!(runs, [(0, 1), (2, 4)]);
    }
}
