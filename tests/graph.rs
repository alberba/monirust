//! Drives a real history graph in a real window with keys and samples, and
//! checks its panel, its focus and what VoiceOver reads.
//!
//! AppKit only works on the main thread, which the usual test harness does not
//! give, so this is a plain program. Its window never appears.

#[path = "../src/app/graph.rs"]
#[allow(dead_code, unused_imports)]
mod graph;
#[path = "../src/app/graph_panel.rs"]
#[allow(unused_imports)]
mod graph_panel;

/// The one function of `src/app/lang.rs` that the graph uses.
mod lang {
    use objc2::rc::Retained;
    use objc2_foundation::NSString;

    pub fn ns(text: impl std::fmt::Display) -> Retained<NSString> {
        NSString::from_str(&text.to_string())
    }
}

use graph::GraphView;
use monirust::history::{Reading, Slots};
use monirust::peaks::Moment;
use monirust::views::GraphKind;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
    NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, ns_string};

const LEFT: u16 = 123;
const RIGHT: u16 = 124;
const ESCAPE: u16 = 53;

struct Bench {
    window: Retained<NSWindow>,
    content: Retained<NSView>,
    graph: Retained<GraphView>,
}

impl Bench {
    fn new(mtm: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(600.0, 300.0));
        // SAFETY: the window is released by `Retained` alone, as set below.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                true,
            )
        };
        // SAFETY: as above.
        unsafe { window.setReleasedWhenClosed(false) };
        let content = window.contentView().unwrap();
        let frame = NSRect::new(NSPoint::new(400.0, 12.0), NSSize::new(100.0, 60.0));
        let graph = GraphView::new(frame, GraphKind::Cpu, mtm);
        content.addSubview(&graph);
        Bench {
            window,
            content,
            graph,
        }
    }

    fn record(&self, value: f32, moment: Moment) {
        let one = Slots {
            asleep: 0,
            awake: 1,
        };
        self.graph
            .record(one, Reading::new(&[value], 0), || moment.clone());
        self.graph.show_history();
    }

    /// An event of the pointer at `x` of the graph.
    fn pointer(&self, x: f64) -> Retained<NSEvent> {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::MouseMoved,
            NSPoint::new(400.0 + x, 40.0),
            NSEventModifierFlags::empty(),
            0.0,
            self.window.windowNumber(),
            None,
            0,
            0,
            0.0,
        )
        .unwrap()
    }

    fn key(&self, code: u16) {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            self.window.windowNumber(),
            None,
            ns_string!(""),
            ns_string!(""),
            false,
            code,
        )
        .unwrap();
        self.graph.keyDown(&event);
    }

    /// The panel's frame, if there is one.
    fn panel(&self) -> Option<NSRect> {
        self.panel_view().map(|panel| panel.frame())
    }

    fn panel_view(&self) -> Option<Retained<NSView>> {
        let views = self.content.subviews();
        assert!(views.len() <= 2, "one panel at most");
        views.iter().nth(1)
    }

    fn spoken(&self) -> String {
        // SAFETY: the graph answers with a string.
        let value: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*self.graph, accessibilityValue] };
        value.unwrap().downcast::<NSString>().unwrap().to_string()
    }

    fn says(&self, value: &str) {
        let spoken = self.spoken();
        assert!(spoken.contains(value), "{value} is not in: {spoken}");
    }
}

fn main() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

    let bench = Bench::new(mtm);
    assert_eq!(bench.spoken(), "Nothing recorded yet");
    for value in 1..=5 {
        bench.record(value as f32, Moment::Hidden);
    }
    assert!(bench.panel().is_none(), "nothing is shown unasked");
    bench.says("5 % CPU");

    // The pointer: nothing before the first sample, and one panel per point.
    bench.graph.mouseMoved(&bench.pointer(50.0));
    assert!(bench.panel().is_none(), "there is no point there");
    bench.graph.mouseMoved(&bench.pointer(97.1));
    bench.says(", 3 % CPU");
    let panel = bench.panel_view().unwrap();
    bench.graph.mouseMoved(&bench.pointer(97.9));
    assert!(
        std::ptr::eq(&*panel, &*bench.panel_view().unwrap()),
        "nothing is made again within a point"
    );
    let middle = NSPoint::new(panel.frame().origin.x + 20.0, 40.0);
    let hit = bench.content.hitTest(middle).unwrap();
    assert!(std::ptr::eq(&*hit, &*bench.content), "clicks pass through");
    bench.graph.mouseMoved(&bench.pointer(98.1));
    bench.says(", 4 % CPU");
    bench.graph.mouseExited(&bench.pointer(200.0));
    assert!(bench.panel().is_none(), "it goes with the pointer");
    // The real pointer is not here, as when leaving the app says nothing.
    bench.graph.mouseMoved(&bench.pointer(98.1));
    assert!(bench.panel().is_some());
    bench.graph.show_history();
    assert!(bench.panel().is_none(), "or at the next sample");

    // Two graphs side by side, as in All: one panel, of the last one picked.
    let frame = NSRect::new(NSPoint::new(280.0, 12.0), NSSize::new(100.0, 60.0));
    let other = GraphView::new(frame, GraphKind::Memory, mtm);
    bench.content.addSubview(&other);
    bench.window.makeFirstResponder(Some(&other));
    bench.graph.mouseMoved(&bench.pointer(98.1));
    // Neither has shown the first sample of the other yet.
    let one = Slots {
        asleep: 0,
        awake: 1,
    };
    other.record(one, Reading::new(&[1.0], 0), || Moment::Hidden);
    other.show_history();
    let panels = || bench.content.subviews().len() - 2;
    assert_eq!(panels(), 1, "the pointer closes the one of the keyboard");
    other.mouseMoved(&bench.pointer(98.1 - 120.0));
    assert_eq!(panels(), 1, "and one pointer the other");
    other.mouseExited(&bench.pointer(200.0));
    assert_eq!(panels(), 0);
    other.removeFromSuperview();
    bench.window.makeFirstResponder(None);

    // The keyboard: the newest first, then back and forth, and no further.
    assert!(bench.window.makeFirstResponder(Some(&bench.graph)));
    assert!(bench.graph.has_focus());
    let first = bench.panel().expect("focus shows the newest point");
    bench.key(LEFT);
    bench.key(LEFT);
    bench.says(", 3 % CPU");
    assert!(bench.panel().unwrap().origin.x < first.origin.x);
    bench.key(RIGHT);
    bench.says(", 4 % CPU");
    for _ in 0..9 {
        bench.key(LEFT);
    }
    bench.says(", 1 % CPU");
    for _ in 0..9 {
        bench.key(RIGHT);
    }
    bench.says(", 5 % CPU");

    // A picked point stays with its sample as others arrive.
    bench.key(LEFT);
    bench.record(6.0, Moment::Hidden);
    bench.record(7.0, Moment::Hidden);
    bench.says(", 4 % CPU");

    // Narrower, it is still the same one while there is room for it.
    bench.graph.setFrameSize(NSSize::new(50.0, 60.0));
    bench.graph.frame_changed();
    bench.says(", 4 % CPU");
    bench.graph.setFrameSize(NSSize::new(2.0, 60.0));
    bench.graph.frame_changed();
    bench.says(", 6 % CPU");

    bench.key(ESCAPE);
    assert!(bench.panel().is_none(), "Escape closes it");
    assert!(bench.graph.has_focus());
    bench.key(LEFT);
    assert!(bench.panel().is_some());
    bench.window.makeFirstResponder(None);
    assert!(bench.panel().is_none(), "and so does losing the focus");

    // A graph that goes takes its panel along.
    bench.window.makeFirstResponder(Some(&bench.graph));
    assert!(bench.panel().is_some());
    bench.graph.set_active(false);
    assert!(bench.panel().is_none(), "hidden");
    bench.graph.set_active(true);
    bench.record(1.0, Moment::Hidden);
    bench.window.makeFirstResponder(None);
    bench.window.makeFirstResponder(Some(&bench.graph));
    assert!(bench.panel().is_some());
    bench.graph.removeFromSuperview();
    assert_eq!(bench.content.subviews().len(), 0, "removed");
    println!("the graph follows the keyboard");
}
