//! One history graph of the bottom panel: an `NSView` that keeps a fixed-size
//! ring buffer of samples and draws it with `NSBezierPath` once per sample.
//! Pointing at it, or moving along it with the arrow keys, shows what each
//! point stands for ([`Panel`]).

use std::cell::{Cell, RefCell};

use monirust::history::{
    GraphSpec, History, Ink, MAX_SERIES, Mode, Reading, SLOT_NS, Slots, capacity_for_width,
    scale_label, scale_max,
};
use monirust::lang::Text;
use monirust::peaks::{Description, Moment};
use monirust::texts;
use monirust::views::GraphKind;
use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityPostNotification, NSAccessibilitySliderRole,
    NSAccessibilityValueChangedNotification, NSApplication, NSBezierPath, NSColor, NSEvent,
    NSEventType, NSFont, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSDate, NSDateFormatter, NSDateFormatterStyle, NSLocale, NSPoint, NSRect,
    NSSize, NSString,
};

use super::graph_panel::Panel;
use super::lang::ns;

/// Virtual key codes, the same on every keyboard layout.
const ESCAPE: u16 = 53;
const LEFT: u16 = 123;
const RIGHT: u16 = 124;

/// How a point was picked, which decides what a new sample does to it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pick {
    /// The one under the pointer, at this `x`: samples go by under it.
    Pointer(f64),
    /// The one this many places from the newest: it goes with its sample.
    Key(usize),
}

pub struct Ivars {
    kind: GraphKind,
    /// When the newest point was recorded, in seconds as [`NSDate`] counts
    /// them.
    recorded_at: Cell<f64>,
    picked: Cell<Option<Pick>>,
    /// Places from the newest of the point the panel is about.
    shown: Cell<Option<usize>>,
    panel: RefCell<Option<Retained<Panel>>>,
    spec: GraphSpec,
    history: RefCell<History>,
    decimal: char,
    peak_label: Retained<NSTextField>,
    /// Shown in place of the top of a fixed scale.
    caption: Option<Text>,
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

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.point_at(event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.point_at(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if matches!(self.ivars().picked.get(), Some(Pick::Pointer(_))) {
                self.close();
            }
        }

        /// Only the keyboard brings the focus here: a click would take it
        /// from the table. AppKit was seen to ask only for the left button; the
        /// right one is a precaution, as nothing documents it.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            NSApplication::sharedApplication(self.mtm())
                .currentEvent()
                .is_none_or(|event| {
                    !matches!(
                        event.r#type(),
                        NSEventType::LeftMouseDown | NSEventType::RightMouseDown
                    )
                })
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            self.pick(Pick::Key(0));
            true
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            self.close();
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                LEFT => self.step(1),
                RIGHT => self.step(-1),
                ESCAPE => self.close(),
                // SAFETY: forwarding to the superclass implementation.
                _ => unsafe { msg_send![super(self), keyDown: event] },
            }
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring_mask(&self) {
            NSBezierPath::fillRect(self.bounds());
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_mask_bounds(&self) -> NSRect {
            self.bounds()
        }

        /// The panel is in the window, not in this view.
        #[unsafe(method(viewWillMoveToWindow:))]
        fn view_will_move_to_window(&self, window: Option<&NSWindow>) {
            self.close();
            // SAFETY: forwarding to the superclass implementation.
            let _: () = unsafe { msg_send![super(self), viewWillMoveToWindow: window] };
        }

        /// Worked out only when something asks for it.
        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSString>> {
            let age = self.ivars().shown.get().unwrap_or(0);
            let text = self.describe(age).map_or_else(
                || texts::NO_POINTS.to_string(),
                |(time, point)| point.spoken(&time),
            );
            Some(NSString::from_str(&text))
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn accessibility_perform_increment(&self) -> bool {
            self.step_from_voice_over(-1)
        }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn accessibility_perform_decrement(&self) -> bool {
            self.step_from_voice_over(1)
        }
    }
);

impl GraphView {
    pub fn new(frame: NSRect, kind: GraphKind, mtm: MainThreadMarker) -> Retained<Self> {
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
            kind,
            recorded_at: Cell::new(0.0),
            picked: Cell::new(None),
            shown: Cell::new(None),
            panel: RefCell::new(None),
            spec: kind.spec(),
            history: RefCell::new(History::with_capacity(capacity)),
            decimal,
            peak_label,
            caption: kind.caption(),
        });
        // SAFETY: NSView's designated initializer; the ivars are already set.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.addSubview(&view.ivars().peak_label);
        view.update_peak_label();
        // SAFETY: the view owns the area and outlives it, and implements the
        // methods that these options call. The rectangle follows the view.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::MouseMoved
                    | NSTrackingAreaOptions::ActiveInActiveApp
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        view.setAccessibilityElement(true);
        // SAFETY: reading an AppKit constant.
        view.setAccessibilityRole(Some(unsafe { NSAccessibilitySliderRole }));
        view.setAccessibilityRoleDescription(Some(&ns(texts::GRAPH_ROLE)));
        view.setAccessibilityLabel(Some(&ns(kind.title())));
        view
    }

    /// Adds the sample of `slots` to the history and touches nothing on
    /// screen, unless the graph is hidden for lack of width. `moment` is asked
    /// for only if it is kept.
    pub fn record(&self, slots: Slots, reading: Reading, moment: impl FnOnce() -> Moment) {
        if self.isHidden() {
            return;
        }
        let capacity = capacity_for_width(self.bounds().size.width);
        let added = slots.asleep.saturating_add(slots.awake);
        if added == 0 {
            return;
        }
        let mut history = self.ivars().history.borrow_mut();
        if history.capacity() != capacity {
            history.set_capacity(capacity);
        }
        history.record(slots, reading, self.ivars().spec.asleep, moment());
        let now = NSDate::now().timeIntervalSinceReferenceDate();
        self.ivars().recorded_at.set(now);
        if let Some(Pick::Key(age)) = self.ivars().picked.get() {
            let age = age.saturating_add(added);
            self.ivars().picked.set(Some(Pick::Key(age)));
        }
    }

    /// Shows what was recorded, with one redraw.
    pub fn show_history(&self) {
        if self.isHidden() {
            return;
        }
        self.update_peak_label();
        self.request_display();
        self.follow();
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
        self.follow();
    }

    /// Shows or hides the graph. A graph that comes back starts empty.
    pub fn set_active(&self, active: bool) {
        if active == !self.isHidden() {
            return;
        }
        self.close();
        self.ivars().history.borrow_mut().clear();
        self.update_peak_label();
        self.setHidden(!active);
        if active {
            self.request_display();
        }
    }

    /// Whether the keyboard moves along this graph.
    pub fn has_focus(&self) -> bool {
        self.window()
            .and_then(|window| window.firstResponder())
            .is_some_and(|responder| std::ptr::addr_eq(&raw const *responder, &raw const *self))
    }

    fn point_at(&self, event: &NSEvent) {
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        self.pick(Pick::Pointer(at.x));
    }

    /// Moves `older` points back from the one shown, or shows the newest.
    fn step(&self, older: isize) {
        let age = match self.ivars().shown.get() {
            Some(age) => age.saturating_add_signed(older),
            None => 0,
        };
        self.pick(Pick::Key(age));
        // SAFETY: the element is this view, and the name an AppKit constant.
        unsafe { NSAccessibilityPostNotification(self, NSAccessibilityValueChangedNotification) };
    }

    /// VoiceOver can move along a graph without its having the focus, which
    /// is what closes the panel later.
    fn step_from_voice_over(&self, older: isize) -> bool {
        if !self.has_focus()
            && let Some(window) = self.window()
        {
            window.makeFirstResponder(Some(self));
        }
        self.step(older);
        true
    }

    /// Shows the panel of a point, and does nothing if it is the one shown.
    fn pick(&self, pick: Pick) {
        if self.ivars().picked.replace(Some(pick)).is_none() {
            self.close_others();
        }
        if self.picked_age() != self.ivars().shown.get() {
            self.refresh_panel();
            self.request_display();
        }
    }

    /// Leaves this as the only graph of its bar with a point picked: their
    /// panels would lie over each other.
    fn close_others(&self) {
        // SAFETY: the superview is alive, as this view is in it.
        let Some(bar) = (unsafe { self.superview() }) else {
            return;
        };
        for view in &bar.subviews() {
            if let Some(graph) = view.downcast_ref::<GraphView>()
                && !std::ptr::eq(graph, self)
            {
                graph.close();
            }
        }
    }

    /// Places from the newest of the point picked, which can no longer be
    /// there.
    fn picked_age(&self) -> Option<usize> {
        let history = self.ivars().history.borrow();
        let last = history.len().checked_sub(1)?;
        match self.ivars().picked.get()? {
            Pick::Pointer(x) => age_at(x, self.bounds().size.width, history.len()),
            Pick::Key(age) => Some(age.min(last)),
        }
    }

    /// Keeps the panel right after the graph changed under it.
    fn follow(&self) {
        // Leaving the app or being covered does not always say that the
        // pointer is gone.
        if matches!(self.ivars().picked.get(), Some(Pick::Pointer(_))) && !self.has_pointer() {
            self.close();
        } else {
            self.refresh_panel();
        }
    }

    /// Brings the panel in line with the point picked, if there is one.
    fn refresh_panel(&self) {
        let ivars = self.ivars();
        if ivars.picked.get().is_none() {
            return;
        }
        let age = self.picked_age();
        if let Some(old) = ivars.panel.take() {
            old.removeFromSuperview();
        }
        ivars.shown.set(age);
        let Some(age) = age else {
            return;
        };
        if let Some(Pick::Key(_)) = ivars.picked.get() {
            ivars.picked.set(Some(Pick::Key(age)));
        }
        let Some(content) = self.window().and_then(|window| window.contentView()) else {
            return;
        };
        let Some((time, point)) = self.describe(age) else {
            return;
        };
        let panel = Panel::new(&time, &point, self.mtm());
        let bounds = self.bounds();
        let graph = self.convertRect_toView(bounds, Some(&content));
        panel.place(
            graph.origin.x + line_at(age, bounds.size.width),
            graph.origin.y,
            graph.origin.y + graph.size.height,
            content.bounds().size.width,
        );
        content.addSubview(&panel);
        *ivars.panel.borrow_mut() = Some(panel);
    }

    fn has_pointer(&self) -> bool {
        self.window().is_some_and(|window| {
            let at = window.mouseLocationOutsideOfEventStream();
            let at = self.convertPoint_fromView(at, None);
            NSApplication::sharedApplication(self.mtm()).isActive()
                && self.mouse_inRect(at, self.bounds())
        })
    }

    fn close(&self) {
        let ivars = self.ivars();
        ivars.picked.set(None);
        if let Some(panel) = ivars.panel.take() {
            panel.removeFromSuperview();
        }
        if ivars.shown.take().is_some() {
            self.request_display();
        }
    }

    /// The time of a point and what it says.
    fn describe(&self, age: usize) -> Option<(String, Description)> {
        let ivars = self.ivars();
        let history = ivars.history.borrow();
        let index = history.len().checked_sub(age + 1)?;
        let point = Description::new(
            ivars.kind,
            history.get(index)?,
            history.moment(index)?,
            ivars.decimal,
        );
        let seconds = age as f64 * (SLOT_NS / 1_000_000_000) as f64;
        let date =
            NSDate::dateWithTimeIntervalSinceReferenceDate(ivars.recorded_at.get() - seconds);
        let time = NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
            &date,
            NSDateFormatterStyle::NoStyle,
            NSDateFormatterStyle::MediumStyle,
        );
        Some((time.to_string(), point))
    }

    /// Shows the formatted top of a [`Scale::PeakOfHistory`] graph in a small
    /// secondary label at the top-left of the graph; fixed scales have only
    /// the caption of the graph, if it has one.
    fn update_peak_label(&self) {
        let spec = self.ivars().spec;
        let label = &self.ivars().peak_label;
        let text = {
            let history = self.ivars().history.borrow();
            scale_label(&spec, &history, self.ivars().decimal)
                .or_else(|| self.ivars().caption.map(|caption| caption.to_string()))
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
        if let Some(age) = self.ivars().shown.get() {
            draw_line(line_at(age, width), height);
        }
    }
}

/// The point drawn at `x` in a graph `width` points wide with `len` of them,
/// as places from the newest. There is none before the first sample.
fn age_at(x: f64, width: f64, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let age = (width - x).max(0.0).ceil() as usize;
    let age = age.saturating_sub(1);
    // A fractional width leaves less than a point before the oldest.
    if age > last && width - x >= len as f64 + 1.0 {
        return None;
    }
    Some(age.min(last))
}

/// The middle of the column of a point.
fn line_at(age: usize, width: f64) -> f64 {
    (width - age as f64 - 0.5).max(0.5)
}

fn draw_line(x: f64, height: f64) {
    let line = NSBezierPath::bezierPath();
    line.moveToPoint(NSPoint::new(x, 0.0));
    line.lineToPoint(NSPoint::new(x, height));
    line.setLineWidth(1.0);
    let dashes = [3.0, 2.0];
    // SAFETY: AppKit copies the two lengths, which live through the call.
    unsafe { line.setLineDash_count_phase(dashes.as_ptr(), 2, 0.0) };
    NSColor::labelColor().setStroke();
    line.stroke();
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
            history.record(
                hidden,
                Reading::new(&[0.5], 0),
                Asleep::Zero,
                Moment::Hidden,
            );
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

    #[test]
    fn the_pointer_and_the_line_agree_on_the_point() {
        for width in [100.0, 113.75] {
            for len in [1, 40, 100] {
                for age in 0..len {
                    let x = line_at(age, width);
                    assert_eq!(age_at(x, width, len), Some(age), "{age} of {len}");
                }
            }
        }
        assert_eq!(age_at(100.0, 100.0, 5), Some(0));
        assert_eq!(age_at(99.01, 100.0, 5), Some(0));
        assert_eq!(age_at(98.9, 100.0, 5), Some(1));
        assert_eq!(age_at(20.0, 100.0, 5), None);
        assert_eq!(age_at(0.0, 113.75, 113), Some(112));
        assert_eq!(age_at(50.0, 100.0, 0), None);
    }
}
