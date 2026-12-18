//! Builds the main window: toolbar, process outline and summary bar.

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSBorderType, NSBox, NSBoxType, NSColor, NSFont,
    NSFontWeightRegular, NSOutlineView, NSScrollView, NSTableViewColumnAutoresizingStyle,
    NSTableViewRowSizeStyle, NSTableViewStyle, NSTextAlignment, NSTextField, NSToolbar,
    NSToolbarDisplayMode, NSView, NSWindow, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSPoint, NSRect, NSSize, NSSortDescriptor, NSString, ns_string,
};

use super::cells::{Col, ROW_HEIGHT};
use super::controller::Controller;

/// Height of the summary bar below the table.
const SUMMARY_HEIGHT: f64 = 84.0;
const SUMMARY_INSET_X: f64 = 24.0;
const SUMMARY_INSET_Y: f64 = 12.0;
/// Between the labels and the figures of a summary panel.
const SUMMARY_GAP: f64 = 12.0;

pub struct Ui {
    pub window: Retained<NSWindow>,
    pub outline: Retained<NSOutlineView>,
    /// Value columns of the summary panels: CPU, memory and counts.
    pub summary: [Retained<NSTextField>; 3],
    /// Labels of the counts panel; they gain lines while filters hide rows.
    pub counts_label: Retained<NSTextField>,
}

impl Ui {
    /// Writes the labels and figures of the counts panel, keeping both
    /// aligned at the top of the panel as the number of lines changes.
    pub fn set_counts(&self, labels: &str, values: &str) {
        let label = &self.counts_label;
        label.setStringValue(&NSString::from_str(labels));
        label.sizeToFit();
        let size = label.frame().size;
        let panel_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
        label.setFrameOrigin(NSPoint::new(0.0, panel_height - size.height));
        let value = &self.summary[2];
        let frame = value.frame();
        value.setFrame(NSRect::new(
            NSPoint::new(frame.origin.x, panel_height - size.height),
            NSSize::new(frame.size.width, size.height),
        ));
        value.setStringValue(&NSString::from_str(values));
    }
}

pub fn build(controller: &Controller, mtm: MainThreadMarker) -> Ui {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(760.0, 560.0));
    // SAFETY: released-when-closed is turned off right below.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the controller keeps the window alive.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("monirust"));
    window.setSubtitle(ns_string!("All Processes by App"));
    window.setContentMinSize(NSSize::new(480.0, 300.0));
    window.center();
    window.setFrameAutosaveName(ns_string!("MainWindow"));
    window.setDelegate(Some(ProtocolObject::from_ref(controller)));

    let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!("Main"));
    toolbar.setDelegate(Some(ProtocolObject::from_ref(controller)));
    toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
    window.setToolbarStyle(NSWindowToolbarStyle::Unified);
    window.setToolbar(Some(&toolbar));

    let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let width = frame.size.width;
    let height = frame.size.height;

    let outline = build_outline(controller, mtm);
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(
            NSPoint::new(0.0, SUMMARY_HEIGHT),
            NSSize::new(width, height - SUMMARY_HEIGHT),
        ),
    );
    scroll.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(&outline));
    content.addSubview(&scroll);

    let (bar, summary, counts_label) = build_summary(width, mtm);
    content.addSubview(&bar);

    window.setContentView(Some(&content));
    window.setInitialFirstResponder(Some(&outline));
    Ui {
        window,
        outline,
        summary,
        counts_label,
    }
}

fn build_outline(controller: &Controller, mtm: MainThreadMarker) -> Retained<NSOutlineView> {
    let outline = NSOutlineView::new(mtm);
    for col in Col::ALL {
        let column = col.make_column(mtm);
        outline.addTableColumn(&column);
        if col == Col::Name {
            // SAFETY: the column belongs to this outline.
            unsafe { outline.setOutlineTableColumn(Some(&column)) };
        }
    }
    outline.setStyle(NSTableViewStyle::FullWidth);
    outline.setRowSizeStyle(NSTableViewRowSizeStyle::Custom);
    outline.setRowHeight(ROW_HEIGHT);
    outline.setUsesAlternatingRowBackgroundColors(true);
    outline.setColumnAutoresizingStyle(
        NSTableViewColumnAutoresizingStyle::FirstColumnOnlyAutoresizingStyle,
    );
    outline.setAllowsMultipleSelection(false);
    outline.setAutoresizesOutlineColumn(false);
    outline.setAutosaveName(Some(ns_string!("Processes")));
    outline.setAutosaveTableColumns(true);
    // Set before the data source, so it does not trigger a refresh.
    let default =
        NSSortDescriptor::sortDescriptorWithKey_ascending(Some(Col::Memory.identifier()), false);
    outline.setSortDescriptors(&NSArray::from_retained_slice(&[default]));
    // SAFETY: the controller outlives the outline view.
    unsafe {
        outline.setDataSource(Some(ProtocolObject::from_ref(controller)));
        outline.setDelegate(Some(ProtocolObject::from_ref(controller)));
    }
    // SAFETY: the menu's target, the controller, outlives the outline.
    unsafe { outline.setMenu(Some(&controller.context_menu(mtm))) };
    outline
}

/// The bar below the table: CPU split, memory and counts, as in Activity
/// Monitor. Returns the bar, the three text fields that hold the values, and
/// the labels of the counts panel.
fn build_summary(
    width: f64,
    mtm: MainThreadMarker,
) -> (
    Retained<NSView>,
    [Retained<NSTextField>; 3],
    Retained<NSTextField>,
) {
    let bar = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, SUMMARY_HEIGHT)),
    );
    bar.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMaxYMargin,
    );

    let separator = NSBox::initWithFrame(
        NSBox::alloc(mtm),
        NSRect::new(
            NSPoint::new(0.0, SUMMARY_HEIGHT - 1.0),
            NSSize::new(width, 1.0),
        ),
    );
    separator.setBoxType(NSBoxType::Separator);
    separator.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    bar.addSubview(&separator);

    // Laid out with frames and autoresizing, like the rest of the window:
    // a single Auto Layout constraint would pull every table cell into the
    // layout engine, which costs CPU and memory on each refresh.
    let panels = [
        ("System:\nUser:\nIdle:", 64.0),
        (
            "Physical Memory:\nMemory Used:\nCached Files:\nSwap Used:",
            76.0,
        ),
        ("Processes:\nApps:", 48.0),
    ];
    let inner = width - 2.0 * SUMMARY_INSET_X;
    let mut values = Vec::with_capacity(panels.len());
    let mut labels_fields = Vec::with_capacity(panels.len());
    for (index, (labels, value_width)) in panels.into_iter().enumerate() {
        let label = multiline(labels, mtm);
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        label.sizeToFit();
        labels_fields.push(label.clone());
        let label_size = label.frame().size;

        let value = multiline("", mtm);
        value.setAlignment(NSTextAlignment::Right);
        let size = NSFont::smallSystemFontSize();
        // SAFETY: reading an AppKit constant.
        let weight = unsafe { NSFontWeightRegular };
        value.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
            size, weight,
        )));

        let panel_width = label_size.width + SUMMARY_GAP + value_width;
        let panel_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
        label.setFrameOrigin(NSPoint::new(0.0, panel_height - label_size.height));
        value.setFrame(NSRect::new(
            NSPoint::new(
                label_size.width + SUMMARY_GAP,
                panel_height - label_size.height,
            ),
            NSSize::new(value_width, label_size.height),
        ));
        // First panel on the left, last on the right, the middle one centred;
        // flexible margins keep them so as the window resizes.
        let (x, mask) = match index {
            0 => (SUMMARY_INSET_X, NSAutoresizingMaskOptions::ViewMaxXMargin),
            1 => (
                SUMMARY_INSET_X + (inner - panel_width) / 2.0,
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            ),
            _ => (
                width - SUMMARY_INSET_X - panel_width,
                NSAutoresizingMaskOptions::ViewMinXMargin,
            ),
        };
        let panel = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(
                NSPoint::new(x, SUMMARY_INSET_Y),
                NSSize::new(panel_width, panel_height),
            ),
        );
        panel.setAutoresizingMask(mask);
        panel.addSubview(&label);
        panel.addSubview(&value);
        bar.addSubview(&panel);
        values.push(value);
    }

    let [cpu, memory, counts]: [Retained<NSTextField>; 3] = values
        .try_into()
        .unwrap_or_else(|_| unreachable!("three panels"));
    let counts_label = labels_fields
        .pop()
        .unwrap_or_else(|| unreachable!("counts panel"));
    (bar, [cpu, memory, counts], counts_label)
}

fn multiline(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    field.setMaximumNumberOfLines(0);
    field.setUsesSingleLineMode(false);
    field
}
