//! Builds the main window: toolbar, process outline and summary bar.

use std::cell::RefCell;

use monirust::monitor::Sort;
use monirust::views::{Panel, View};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSBorderType, NSBox, NSBoxType, NSColor, NSFont,
    NSFontWeightRegular, NSOutlineView, NSScrollView, NSTableViewColumnAutoresizingStyle,
    NSTableViewRowSizeStyle, NSTableViewStyle, NSTextAlignment, NSTextField, NSToolbar,
    NSToolbarDisplayMode, NSView, NSWindow, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSPoint, NSRect, NSSet, NSSize, NSSortDescriptor, NSString,
    ns_string,
};

use super::cells::{Col, ROW_HEIGHT};
use super::controller::Controller;
use super::prefs;

/// Height of the summary bar below the table.
const SUMMARY_HEIGHT: f64 = 84.0;
const SUMMARY_INSET_X: f64 = 24.0;
const SUMMARY_INSET_Y: f64 = 12.0;
/// Between the labels and the figures of a summary panel.
const SUMMARY_GAP: f64 = 12.0;

/// The summary panels of the current view and their value fields.
pub struct SummaryBar {
    pub root: Retained<NSView>,
    pub values: Vec<Retained<NSTextField>>,
    pub labels: Vec<Retained<NSTextField>>,
}

impl SummaryBar {
    /// Writes the labels and figures of panel `index`, keeping both aligned
    /// at the top of the panel as the number of lines changes.
    pub fn set_lines(&self, index: usize, labels: &str, values: &str) {
        let (Some(label), Some(value)) = (self.labels.get(index), self.values.get(index)) else {
            return;
        };
        label.setStringValue(&NSString::from_str(labels));
        label.sizeToFit();
        let size = label.frame().size;
        let panel_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
        label.setFrameOrigin(NSPoint::new(0.0, panel_height - size.height));
        let frame = value.frame();
        value.setFrame(NSRect::new(
            NSPoint::new(frame.origin.x, panel_height - size.height),
            NSSize::new(frame.size.width, size.height),
        ));
        value.setStringValue(&NSString::from_str(values));
    }
}

pub struct Ui {
    pub window: Retained<NSWindow>,
    pub outline: Retained<NSOutlineView>,
    pub scroll: Retained<NSScrollView>,
    pub content: Retained<NSView>,
    /// Rebuilt when the view changes, since each view has its own panels.
    pub summary: RefCell<SummaryBar>,
}

/// Centers `identifier` in the toolbar. `centeredItemIdentifiers` is macOS
/// 13+; the app still runs on macOS 11 and 12, where the older single-item
/// property (macOS 10.14+) does the same.
fn center_toolbar_item(toolbar: &NSToolbar, identifier: &NSString) {
    if toolbar.respondsToSelector(sel!(setCenteredItemIdentifiers:)) {
        let identifiers = NSSet::setWithObject(identifier);
        toolbar.setCenteredItemIdentifiers(&identifiers);
    } else {
        #[allow(deprecated)]
        toolbar.setCenteredItemIdentifier(Some(identifier));
    }
}

pub fn build(controller: &Controller, view: &View, sort: Sort, mtm: MainThreadMarker) -> Ui {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(900.0, 560.0));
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
    center_toolbar_item(&toolbar, ns_string!("views"));

    let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let width = frame.size.width;
    let height = frame.size.height;

    let outline = build_outline(controller, view, sort, mtm);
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

    let summary = build_summary(width, view.panels, mtm);
    content.addSubview(&summary.root);

    window.setContentView(Some(&content));
    window.setInitialFirstResponder(Some(&outline));
    Ui {
        window,
        outline,
        scroll,
        content,
        summary: RefCell::new(summary),
    }
}

/// Puts the summary panels of `panels` under the table, replacing the
/// previous view's bar.
pub fn replace_summary(ui: &Ui, panels: &[Panel], mtm: MainThreadMarker) {
    let width = ui.content.frame().size.width;
    let summary = build_summary(width, panels, mtm);
    let old = ui.summary.replace(summary);
    old.root.removeFromSuperview();
    let root = ui.summary.borrow().root.clone();
    ui.content.addSubview(&root);
}

fn build_outline(
    controller: &Controller,
    view: &View,
    sort: Sort,
    mtm: MainThreadMarker,
) -> Retained<NSOutlineView> {
    let outline = NSOutlineView::new(mtm);
    for (col, width) in prefs::load_columns(view) {
        let column = col.make_column(mtm);
        column.setWidth(width);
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
    // Column widths, order and sort are remembered per view by `prefs`.
    outline.setAutosaveTableColumns(false);
    // Set before the data source, so it does not trigger a refresh.
    let col = Col::for_column(sort.column);
    let default =
        NSSortDescriptor::sortDescriptorWithKey_ascending(Some(col.identifier()), sort.ascending);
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

/// The bar below the table: one panel per figure group of the current view.
/// Returns the bar, a text field per panel that holds its values, and its
/// labels (counts panels gain lines while filters hide rows).
pub fn build_summary(width: f64, panels: &[Panel], mtm: MainThreadMarker) -> SummaryBar {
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
    let inner = width - 2.0 * SUMMARY_INSET_X;
    let count = panels.len();
    let mut values = Vec::with_capacity(count);
    let mut labels_fields = Vec::with_capacity(count);
    for (index, panel) in panels.iter().enumerate() {
        let label = multiline(panel.labels(), mtm);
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

        let value_width = panel.value_width();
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
        // First panel on the left, last on the right; a single panel centred.
        // Flexible margins keep them there as the window resizes.
        let (x, mask) = if count == 1 {
            (
                SUMMARY_INSET_X + (inner - panel_width).max(0.0) / 2.0,
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            )
        } else if index == 0 {
            (SUMMARY_INSET_X, NSAutoresizingMaskOptions::ViewMaxXMargin)
        } else if index + 1 == count {
            (
                width - SUMMARY_INSET_X - panel_width,
                NSAutoresizingMaskOptions::ViewMinXMargin,
            )
        } else {
            (
                SUMMARY_INSET_X + (inner - panel_width) * index as f64 / (count - 1) as f64,
                NSAutoresizingMaskOptions::ViewMinXMargin
                    | NSAutoresizingMaskOptions::ViewMaxXMargin,
            )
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

    SummaryBar {
        root: bar,
        values,
        labels: labels_fields,
    }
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
