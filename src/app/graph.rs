//! One history graph of the bottom panel: an `NSView` that keeps a fixed-size
//! ring buffer of samples and draws it with `NSBezierPath` once per sample.

use std::cell::RefCell;

use monirust::history::{GraphSpec, History, Ink, MAX_SERIES, Mode, Reading, capacity_for_width};
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBezierPath, NSColor, NSView};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect};

pub struct Ivars {
    spec: GraphSpec,
    history: RefCell<History>,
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
        let this = Self::alloc(mtm).set_ivars(Ivars {
            spec,
            history: RefCell::new(History::with_capacity(capacity)),
        });
        // SAFETY: NSView's designated initializer; the ivars are already set.
        unsafe { msg_send![super(this), initWithFrame: frame] }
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
        self.request_display();
    }

    /// Empties the history; the graph starts blank until the next sample.
    pub fn clear(&self) {
        self.ivars().history.borrow_mut().clear();
        self.request_display();
    }

    /// Keeps the history to the new width and redraws after a layout change.
    pub fn frame_changed(&self) {
        if self.isHiddenOrHasHiddenAncestor() {
            return;
        }
        let capacity = capacity_for_width(self.bounds().size.width);
        self.ivars().history.borrow_mut().set_capacity(capacity);
        self.request_display();
    }

    /// Shows or hides the graph. A graph that comes back starts empty.
    pub fn set_active(&self, active: bool) {
        if active == !self.isHidden() {
            return;
        }
        self.ivars().history.borrow_mut().clear();
        self.setHidden(!active);
        if active {
            self.request_display();
        }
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
        let spec = self.ivars().spec;
        let mut history = self.ivars().history.borrow_mut();
        history.set_capacity(capacity_for_width(width));
        let len = history.len();
        if len == 0 || spec.inks.is_empty() {
            return;
        }
        let x0 = width - len as f64;
        let series = spec.series.min(MAX_SERIES).min(spec.inks.len());
        if spec.per_sample_ink {
            draw_per_sample(&history, &spec, x0, height);
        } else if spec.mode == Mode::Stacked {
            for index in 0..series {
                let path = area_path(&history, x0, height, |sample| stacked_bounds(sample, index));
                fill(&path, spec.inks[index], 1.0);
            }
        } else {
            for index in 0..series {
                let path = area_path(&history, x0, height, |sample| {
                    (0.0, level(sample.values[index]))
                });
                // Overlaid series share the same baseline; a little
                // transparency keeps both visible where they cross.
                fill(&path, spec.inks[index], 0.65);
            }
        }
    }
}

/// Pixel height fraction of one series, clamped to the graph.
fn level(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Lower and upper bounds (as 0..1 fractions of the height) of `series` in a
/// stacked sample.
fn stacked_bounds(sample: Reading, series: usize) -> (f64, f64) {
    let mut base = 0.0;
    for index in 0..series.min(MAX_SERIES) {
        base = (base + level(sample.values[index])).min(1.0);
    }
    let value = sample.values.get(series).copied().unwrap_or(0.0);
    let top = (base + level(value)).min(1.0);
    (base, top)
}

/// One filled area polygon for a series across the whole history, between the
/// `bounds` returned for each sample.
fn area_path(
    history: &History,
    x0: f64,
    height: f64,
    bounds: impl Fn(Reading) -> (f64, f64),
) -> Retained<NSBezierPath> {
    let path = NSBezierPath::bezierPath();
    let len = history.len();
    if len == 0 {
        return path;
    }
    for index in 0..len {
        let Some(sample) = history.get(index) else {
            continue;
        };
        let (_, top) = bounds(sample);
        let x = x0 + index as f64;
        let y = top * height;
        if index == 0 {
            path.moveToPoint(NSPoint::new(x, y));
        } else {
            path.lineToPoint(NSPoint::new(x, y));
        }
        path.lineToPoint(NSPoint::new(x + 1.0, y));
    }
    for index in (0..len).rev() {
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
    path
}

/// Draws a per-sample coloured single-series graph, one path per palette ink.
fn draw_per_sample(history: &History, spec: &GraphSpec, x0: f64, height: f64) {
    let len = history.len();
    for (palette, &ink) in spec.inks.iter().enumerate() {
        let path = NSBezierPath::bezierPath();
        let mut any = false;
        let mut start = 0;
        while start < len {
            let sample_ink = |index: usize| {
                history
                    .get(index)
                    .map_or(0, |sample| usize::from(sample.ink).min(spec.inks.len() - 1))
            };
            if sample_ink(start) != palette {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < len && sample_ink(end) == palette {
                end += 1;
            }
            add_run(&path, history, start, end, x0, height);
            any = true;
            start = end;
        }
        if any {
            fill(&path, ink, 1.0);
        }
    }
}

/// Adds one closed area polygon for samples `start..end` to `path`.
fn add_run(path: &NSBezierPath, history: &History, start: usize, end: usize, x0: f64, height: f64) {
    let Some(first) = history.get(start) else {
        return;
    };
    let first_y = level(first.values[0]) * height;
    let first_x = x0 + start as f64;
    path.moveToPoint(NSPoint::new(first_x, first_y));
    path.lineToPoint(NSPoint::new(first_x + 1.0, first_y));
    for index in (start + 1)..end {
        let Some(sample) = history.get(index) else {
            continue;
        };
        let y = level(sample.values[0]) * height;
        let x = x0 + index as f64;
        path.lineToPoint(NSPoint::new(x, y));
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
    fn levels_are_clamped_fractions() {
        assert_eq!(level(0.25), 0.25);
        assert_eq!(level(-1.0), 0.0);
        assert_eq!(level(2.0), 1.0);
        assert_eq!(level(f32::NAN), 0.0);
    }

    #[test]
    fn stacked_bounds_accumulate_and_stop_at_the_top() {
        let sample = Reading::new(&[0.3, 0.5, 0.4], 0);
        let (low, high) = stacked_bounds(sample, 0);
        assert_eq!(low, 0.0);
        assert!((high - 0.3).abs() < 1e-6);
        let (low, high) = stacked_bounds(sample, 1);
        assert!((low - 0.3).abs() < 1e-6);
        assert!((high - 0.8).abs() < 1e-6);
        let full = Reading::new(&[0.7, 0.7], 0);
        let (low, high) = stacked_bounds(full, 1);
        assert!((low - 0.7).abs() < 1e-6);
        assert_eq!(high, 1.0);
    }
}
