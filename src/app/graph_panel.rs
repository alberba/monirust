//! The small panel that says what a point of a history graph stands for. It
//! exists only while a point is picked.

use monirust::peaks::Description;
use objc2::rc::Retained;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBox, NSBoxType, NSColor, NSFont, NSFontWeightRegular, NSLineBreakMode,
    NSTextAlignment, NSTextField, NSTitlePosition, NSView,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};

use super::lang::ns;

const WIDTH: f64 = 256.0;
/// Between the border and the text, and between an app and its figure.
const INSET: f64 = 8.0;
/// Between the panel and the line, and at least to the edge of the window.
const GAP: f64 = 8.0;
const LINE_GAP: f64 = 2.0;
const CORNER: f64 = 6.0;

define_class!(
    // SAFETY: NSBox has no subclassing requirements and `Panel` does not
    // implement Drop.
    #[unsafe(super(NSBox))]
    #[thread_kind = MainThreadOnly]
    pub struct Panel;

    impl Panel {
        /// Clicks go to what is under it.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

impl Panel {
    /// A panel with what `point` says, not yet in a window.
    pub fn new(time: &str, point: &Description, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSBox's designated initializer.
        let panel: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        panel.setBoxType(NSBoxType::Custom);
        panel.setTitlePosition(NSTitlePosition::NoTitle);
        panel.setContentViewMargins(NSSize::ZERO);
        panel.setCornerRadius(CORNER);
        panel.setBorderColor(&NSColor::separatorColor());
        panel.setFillColor(&NSColor::windowBackgroundColor());
        // The graph itself says all this to VoiceOver.
        panel.setAccessibilityHidden(true);

        // From the bottom up.
        let width = WIDTH - 2.0 * INSET;
        let note = label(point.note, false, mtm);
        note.setTextColor(Some(&NSColor::secondaryLabelColor()));
        note.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        note.setMaximumNumberOfLines(0);
        if let Some(cell) = note.cell() {
            cell.setWraps(true);
        }
        let size = note.sizeThatFits(NSSize::new(width, f64::MAX));
        note.setFrame(NSRect::new(
            NSPoint::new(INSET, INSET),
            NSSize::new(width, size.height),
        ));
        panel.addSubview(&note);
        let mut y = INSET + size.height + 2.0 * LINE_GAP;
        for (name, figure) in point.apps.iter().rev() {
            y += panel.add_row(name, figure, y, mtm) + LINE_GAP;
        }
        if !point.apps.is_empty() {
            y += LINE_GAP;
        }
        y += panel.add_row(time, &point.value, y, mtm);
        panel.setFrameSize(NSSize::new(WIDTH, y + INSET));
        panel
    }

    /// Adds a line with `name` on the left, shortened if it must be, and
    /// `figure` on the right. Returns its height.
    fn add_row(&self, name: &str, figure: &str, y: f64, mtm: MainThreadMarker) -> f64 {
        let name = label(name, true, mtm);
        let figure = label(figure, true, mtm);
        figure.setAlignment(NSTextAlignment::Right);
        let (name_size, size) = (name.frame().size, figure.frame().size);
        let x = WIDTH - INSET - size.width;
        figure.setFrameOrigin(NSPoint::new(x, y));
        name.setFrame(NSRect::new(
            NSPoint::new(INSET, y),
            NSSize::new(
                name_size.width.min((x - 2.0 * INSET).max(0.0)),
                name_size.height,
            ),
        ));
        self.addSubview(&name);
        self.addSubview(&figure);
        name_size.height.max(size.height)
    }

    /// Puts the panel beside the point `line`, with the graph from `bottom`
    /// to `top`, inside a window of `width`.
    pub fn place(&self, line: f64, bottom: f64, top: f64, width: f64) {
        self.setFrameOrigin(origin(line, bottom, top, width));
    }
}

/// On the right of the line; on its left near the edge; and above the graph
/// where a narrow window leaves room on neither side.
fn origin(line: f64, bottom: f64, top: f64, width: f64) -> NSPoint {
    let last = (width - GAP - WIDTH).max(0.0);
    if line + GAP <= last {
        NSPoint::new(line + GAP, bottom)
    } else if line - GAP - WIDTH >= GAP {
        NSPoint::new(line - GAP - WIDTH, bottom)
    } else {
        NSPoint::new((line - WIDTH / 2.0).min(last).max(GAP.min(last)), top + GAP)
    }
}

fn label(text: &str, figures: bool, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&ns(text), mtm);
    let size = NSFont::smallSystemFontSize();
    let font = if figures {
        // SAFETY: reading an AppKit constant.
        let weight = unsafe { NSFontWeightRegular };
        NSFont::monospacedDigitSystemFontOfSize_weight(size, weight)
    } else {
        NSFont::systemFontOfSize(size)
    };
    label.setFont(Some(&font));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.sizeToFit();
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_stays_inside_the_window_and_off_the_line() {
        for width in [480.0, 760.0, 900.0, 1600.0] {
            for line in 24..(width as usize - 24) {
                let line = line as f64;
                let at = origin(line, 12.0, 72.0, width);
                assert!(
                    at.x >= GAP && at.x + WIDTH <= width - GAP,
                    "{line} of {width}"
                );
                let beside = at.x > line || at.x + WIDTH < line;
                assert!(beside || at.y > 72.0, "{line} of {width}");
            }
        }
        assert_eq!(origin(600.0, 12.0, 72.0, 900.0).x, 608.0);
        assert_eq!(origin(860.0, 12.0, 72.0, 900.0).x, 596.0);
    }
}
