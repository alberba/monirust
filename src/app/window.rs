//! Builds the main window: toolbar, process outline and summary bar.

use std::cell::RefCell;

use monirust::format::MISSING;
use monirust::monitor::Sort;
use monirust::texts;
use monirust::views::{GraphKind, View};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSBorderType, NSBox, NSBoxType, NSColor, NSFont,
    NSFontAttributeName, NSFontWeightRegular, NSForegroundColorAttributeName,
    NSMutableParagraphStyle, NSOutlineView, NSParagraphStyleAttributeName, NSScrollView,
    NSSegmentedControl, NSTableViewColumnAutoresizingStyle, NSTableViewRowSizeStyle,
    NSTableViewStyle, NSTextAlignment, NSTextField, NSToolbar, NSToolbarDisplayMode, NSView,
    NSWindow, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSet, NSSize,
    NSSortDescriptor, NSString, ns_string,
};

use super::cells::{Col, ROW_HEIGHT};
use super::controller::Controller;
use super::graph::GraphView;
use super::lang::ns;
use super::prefs;

/// Width of the content the first time the window opens. The toolbar shows the
/// view selector in it, also with the button of the abandoned processes.
pub const DEFAULT_WIDTH: f64 = 960.0;
/// Narrowest content of the window.
const MIN_WIDTH: f64 = 480.0;
/// Height of the summary bar below the table.
const SUMMARY_HEIGHT: f64 = 84.0;
const SUMMARY_INSET_X: f64 = 24.0;
const SUMMARY_INSET_Y: f64 = 12.0;
/// Between the labels and the figures of a summary panel.
const SUMMARY_GAP: f64 = 12.0;
/// Between two figure panels of the summary bar.
const PANEL_GAP: f64 = 12.0;
/// Between the figure panels and the graphs, and between two graphs.
const GRAPH_GAP: f64 = 16.0;
/// A graph narrower than this many points is left out, in view order.
const MIN_GRAPH_WIDTH: f64 = 32.0;

struct FigurePanel {
    root: Retained<NSView>,
    width: f64,
}

/// The summary panels and history graphs of the current view.
pub struct SummaryBar {
    pub root: Retained<NSView>,
    pub values: Vec<Retained<NSTextField>>,
    pub labels: Vec<Retained<NSTextField>>,
    panels: Vec<FigurePanel>,
    pub graphs: Vec<(GraphKind, Retained<GraphView>)>,
}

impl SummaryBar {
    /// Writes the labels and figures of panel `index`, keeping both aligned
    /// at the top of the panel as the number of lines changes. A line that is
    /// [`MISSING`] uses secondary text colour, even when the panel mixes
    /// undisclosed figures with available ones.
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

        let label_color = NSColor::labelColor();
        let secondary_color = NSColor::secondaryLabelColor();
        let label_color: &NSColor = &label_color;
        let secondary_color: &NSColor = &secondary_color;
        let style = NSMutableParagraphStyle::new();
        style.setAlignment(NSTextAlignment::Right);
        let text = NSString::from_str(values);
        let length = text.length();
        let attributed =
            NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &text);
        let all = NSRange::new(0, length);
        // SAFETY: AppKit attribute names and values of the documented types.
        unsafe {
            attributed.addAttribute_value_range(
                NSParagraphStyleAttributeName,
                as_any(&*style),
                all,
            );
            if let Some(font) = value.font() {
                attributed.addAttribute_value_range(NSFontAttributeName, as_any(&*font), all);
            }
            attributed.addAttribute_value_range(
                NSForegroundColorAttributeName,
                as_any(label_color),
                all,
            );
            let mut offset = 0;
            for line in values.split('\n') {
                let line_length = NSString::from_str(line).length();
                if line == MISSING {
                    attributed.addAttribute_value_range(
                        NSForegroundColorAttributeName,
                        as_any(secondary_color),
                        NSRange::new(offset, line_length),
                    );
                }
                offset += line_length + 1;
            }
        }
        value.setAttributedStringValue(&attributed);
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

/// Room beside the title of each segment of the view selector, both sides
/// added. AppKit leaves about 24 points, too much for seven views in a window
/// of the default width; with 8, it cuts the titles.
const SEGMENT_PADDING: f64 = 11.0;

/// Makes each segment of `control` as wide as its title needs.
pub fn fit_segments(control: &NSSegmentedControl) {
    let font = control
        .font()
        .unwrap_or_else(|| NSFont::systemFontOfSize(NSFont::systemFontSize()));
    for segment in 0..control.segmentCount() {
        if let Some(title) = control.labelForSegment(segment) {
            let title = NSTextField::labelWithString(&title, control.mtm());
            title.setFont(Some(&font));
            let width = title.intrinsicContentSize().width;
            control.setWidth_forSegment(width.ceil() + SEGMENT_PADDING, segment);
        }
    }
    control.sizeToFit();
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

/// Builds the window. Only one that will `remember_frame` reads and writes its
/// size and position in the defaults.
pub fn build(
    controller: &Controller,
    view: &View,
    sort: Sort,
    remember_frame: bool,
    mtm: MainThreadMarker,
) -> Ui {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(DEFAULT_WIDTH, 560.0));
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
    window.setSubtitle(&ns(texts::SUBTITLE));
    window.setContentMinSize(NSSize::new(MIN_WIDTH, 300.0));
    window.center();
    if remember_frame {
        window.setFrameAutosaveName(ns_string!("MainWindow"));
    }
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

    let summary = build_summary(width, view, mtm);
    content.addSubview(&summary.root);

    window.setContentView(Some(&content));
    window.setInitialFirstResponder(Some(&outline));
    let ui = Ui {
        window,
        outline,
        scroll,
        content,
        summary: RefCell::new(summary),
    };
    layout_summary(&ui);
    link_graphs(&ui);
    ui
}

/// Lets Tab go from the table to the graphs and back. The table keeps the
/// focus the window opens with.
fn link_graphs(ui: &Ui) {
    let bar = ui.summary.borrow();
    let mut last: &NSView = &ui.outline;
    for (_, graph) in &bar.graphs {
        // SAFETY: both views are in the window, and AppKit clears the link
        // when either goes.
        unsafe { last.setNextKeyView(Some(graph)) };
        last = graph;
    }
    // SAFETY: as above.
    unsafe { last.setNextKeyView(Some(&ui.outline)) };
}

/// Puts the summary panels and graphs of `view` under the table, replacing
/// the previous view's bar.
pub fn replace_summary(ui: &Ui, view: &View, mtm: MainThreadMarker) {
    let width = ui.content.bounds().size.width;
    let summary = build_summary(width, view, mtm);
    let old = ui.summary.replace(summary);
    if old.graphs.iter().any(|(_, graph)| graph.has_focus()) {
        ui.window.makeFirstResponder(Some(&ui.outline));
    }
    old.root.removeFromSuperview();
    let root = ui.summary.borrow().root.clone();
    ui.content.addSubview(&root);
    link_graphs(ui);
}

/// Re-lays the summary bar after the content width changed.
pub fn layout_summary(ui: &Ui) {
    let width = ui.content.bounds().size.width;
    apply_layout(&ui.summary.borrow(), width);
}

/// Shows what every graph recorded while the window could not be seen.
pub fn show_graph_history(summary: &SummaryBar) {
    for (_, graph) in &summary.graphs {
        graph.show_history();
    }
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
    // SAFETY: the controller outlives the outline, and `getInfo:` takes a
    // single sender argument.
    unsafe {
        outline.setTarget(Some(controller));
        outline.setDoubleAction(Some(sel!(getInfo:)));
    }
    outline
}

/// The bar below the table: one panel per figure group of the current view
/// and its history graphs. Returns the bar, a text field per panel, its
/// labels (counts panels gain lines while filters hide rows) and the graph
/// views.
pub fn build_summary(width: f64, view: &View, mtm: MainThreadMarker) -> SummaryBar {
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
    let panel_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
    let mut values = Vec::with_capacity(view.panels.len());
    let mut labels_fields = Vec::with_capacity(view.panels.len());
    let mut panels = Vec::with_capacity(view.panels.len());
    for panel in view.panels {
        let label = multiline("", mtm);
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let mut width: f64 = 0.0;
        for other in panel.other_labels() {
            label.setStringValue(&ns(other));
            label.sizeToFit();
            width = width.max(label.frame().size.width);
        }
        label.setStringValue(&ns(panel.labels()));
        label.sizeToFit();
        labels_fields.push(label.clone());
        let mut label_size = label.frame().size;
        label_size.width = label_size.width.max(width);

        let value = multiline("", mtm);
        value.setAlignment(NSTextAlignment::Right);
        value.setFont(Some(&figures_font()));

        let value_width = panel.value_width();
        let panel_width = label_size.width + SUMMARY_GAP + value_width;
        label.setFrameOrigin(NSPoint::new(0.0, panel_height - label_size.height));
        value.setFrame(NSRect::new(
            NSPoint::new(
                label_size.width + SUMMARY_GAP,
                panel_height - label_size.height,
            ),
            NSSize::new(value_width, label_size.height),
        ));
        let root = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(
                NSPoint::new(0.0, SUMMARY_INSET_Y),
                NSSize::new(panel_width, panel_height),
            ),
        );
        root.addSubview(&label);
        root.addSubview(&value);
        bar.addSubview(&root);
        values.push(value);
        panels.push(FigurePanel {
            root,
            width: panel_width,
        });
    }

    let graph_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
    let mut graphs = Vec::with_capacity(view.graphs.len());
    for &kind in view.graphs {
        let graph = GraphView::new(
            NSRect::new(
                NSPoint::new(0.0, SUMMARY_INSET_Y),
                NSSize::new(0.0, graph_height),
            ),
            kind,
            mtm,
        );
        bar.addSubview(&graph);
        graphs.push((kind, graph));
    }

    let summary = SummaryBar {
        root: bar,
        values,
        labels: labels_fields,
        panels,
        graphs,
    };
    apply_layout(&summary, width);
    summary
}

fn apply_layout(bar: &SummaryBar, width: f64) {
    let panel_widths: Vec<f64> = bar.panels.iter().map(|panel| panel.width).collect();
    let layout = layout_bar(width, &panel_widths, bar.graphs.len());
    for (panel, &x) in bar.panels.iter().zip(&layout.panels) {
        panel.root.setFrameOrigin(NSPoint::new(x, SUMMARY_INSET_Y));
    }
    let graph_height = SUMMARY_HEIGHT - 2.0 * SUMMARY_INSET_Y;
    for ((_, graph), &(x, graph_width)) in bar.graphs.iter().zip(&layout.graphs) {
        let active = graph_width > 0.0;
        if active {
            graph.setFrame(NSRect::new(
                NSPoint::new(x, SUMMARY_INSET_Y),
                NSSize::new(graph_width, graph_height),
            ));
        }
        graph.set_active(active);
        if active {
            graph.frame_changed();
        }
    }
}

struct BarLayout {
    panels: Vec<f64>,
    /// Origin x and width of each graph; width 0 means the graph is hidden.
    graphs: Vec<(f64, f64)>,
}

/// Positions the figure panels and the graphs in a summary bar `width`
/// points wide. Figures keep their natural widths; graphs share what is left,
/// and the later graphs of a view are dropped if each cannot be at least
/// [`MIN_GRAPH_WIDTH`] wide.
fn layout_bar(width: f64, panel_widths: &[f64], graph_count: usize) -> BarLayout {
    let inner = (width - 2.0 * SUMMARY_INSET_X).max(0.0);
    let left = SUMMARY_INSET_X;
    let count = panel_widths.len();
    let widths: f64 = panel_widths.iter().sum();
    let gap = if count > 1 {
        ((inner - widths) / (count - 1) as f64).clamp(0.0, PANEL_GAP)
    } else {
        0.0
    };
    let figures_width = widths + gap * count.saturating_sub(1) as f64;
    let available = (inner - figures_width - GRAPH_GAP).max(0.0);
    let mut shown = 0;
    let mut graph_width = 0.0;
    for k in (1..=graph_count).rev() {
        let needed = k as f64 * MIN_GRAPH_WIDTH + k.saturating_sub(1) as f64 * GRAPH_GAP;
        if available >= needed {
            shown = k;
            graph_width = (available - k.saturating_sub(1) as f64 * GRAPH_GAP) / k as f64;
            break;
        }
    }
    let panels = if shown == 0 {
        let mut end = left;
        panel_widths
            .iter()
            .enumerate()
            .map(|(index, panel_width)| {
                let x = if count == 1 {
                    left + (inner - panel_width).max(0.0) / 2.0
                } else {
                    // A wide panel in the middle must not cover the one before.
                    end.max(left + (inner - panel_width) * index as f64 / (count - 1) as f64)
                };
                end = x + panel_width;
                x
            })
            .collect()
    } else {
        let mut x = left;
        let mut origins = Vec::with_capacity(count);
        for panel_width in panel_widths {
            origins.push(x);
            x += panel_width + gap;
        }
        origins
    };
    let mut graphs = vec![(0.0, 0.0); graph_count];
    if shown > 0 {
        let start = left + figures_width + GRAPH_GAP;
        for (index, slot) in graphs.iter_mut().take(shown).enumerate() {
            let x = start + index as f64 * (graph_width + GRAPH_GAP);
            *slot = (x, graph_width);
        }
    }
    BarLayout { panels, graphs }
}

/// Font of the figures of the bottom panels.
fn figures_font() -> Retained<NSFont> {
    // SAFETY: reading an AppKit constant.
    let weight = unsafe { NSFontWeightRegular };
    NSFont::monospacedDigitSystemFontOfSize_weight(NSFont::smallSystemFontSize(), weight)
}

fn as_any<T>(value: &T) -> &AnyObject {
    // SAFETY: Objective-C objects share the same root layout.
    unsafe { &*(value as *const T).cast::<AnyObject>() }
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

#[cfg(test)]
mod tests {
    use monirust::lang::{self, Lang};
    use monirust::views;

    use super::super::lang::{text_width, width_in_font};
    use super::*;

    #[test]
    fn bars_without_graphs_keep_the_old_spread() {
        let layout = layout_bar(760.0, &[120.0, 180.0, 120.0], 0);
        assert_eq!(layout.panels, [24.0, 290.0, 616.0]);
        assert!(layout.graphs.is_empty());

        let centered = layout_bar(760.0, &[180.0], 0);
        assert_eq!(centered.panels, [24.0 + (712.0 - 180.0) / 2.0]);
    }

    #[test]
    fn graphs_take_the_remaining_width_and_drop_in_priority_order() {
        // With the panel widths measured at 760 points, two graphs of about
        // 114 points fit in All; one fits when narrower; none in the minimum
        // window width.
        let widths = [122.5, 184.5, 121.5];
        let wide = layout_bar(760.0, &widths, 2);
        assert_eq!(wide.panels, [24.0, 158.5, 355.0]);
        assert_eq!(wide.graphs, [(492.5, 113.75), (622.25, 113.75)]);
        assert!(wide.graphs.iter().all(|&(_, w)| w >= MIN_GRAPH_WIDTH));

        let single = layout_bar(570.0, &widths, 2);
        assert!(single.graphs[0].1 >= MIN_GRAPH_WIDTH);
        assert_eq!(single.graphs[1].1, 0.0);

        let tight = layout_bar(480.0, &widths, 2);
        assert!(tight.graphs.iter().all(|&(_, w)| w == 0.0));
        // No graph: the figure panels spread as before.
        assert_eq!(tight.panels[0], SUMMARY_INSET_X);
    }

    #[test]
    fn panels_fit_at_the_minimum_width_in_every_language() {
        // The text field adds 4 points to the text it shows.
        let size = NSFont::smallSystemFontSize();
        for lang in Lang::ALL {
            for view in views::VIEWS {
                let widths: Vec<f64> = view
                    .panels
                    .iter()
                    .map(|panel| {
                        let labels = lang::with(lang, || panel.labels());
                        let others = lang::with(lang, || {
                            panel
                                .other_labels()
                                .iter()
                                .map(|label| text_width(label.get(), size))
                                .fold(0.0, f64::max)
                        });
                        let label = text_width(&labels, size).max(others) + 4.0;
                        label + SUMMARY_GAP + lang::with(lang, || panel.value_width())
                    })
                    .collect();
                let total: f64 = widths.iter().sum();
                assert!(
                    total <= MIN_WIDTH - 2.0 * SUMMARY_INSET_X,
                    "{lang:?} {}: {widths:?}",
                    view.key
                );
                let layout = layout_bar(MIN_WIDTH, &widths, view.graphs.len());
                if view.key == "cpu" {
                    assert!(layout.graphs[0].1 >= MIN_GRAPH_WIDTH, "{lang:?}: no graph");
                }
                for index in 1..widths.len() {
                    let end = layout.panels[index - 1] + widths[index - 1];
                    assert!(end <= layout.panels[index] + 1e-9, "{lang:?} {}", view.key);
                }
            }
        }
    }

    #[test]
    fn the_largest_figures_fit_their_panel() {
        use monirust::views::Panel;
        for (panel, figures) in [
            (Panel::Cpu, "100.00 %"),
            (Panel::Cpu, "100,00 %"),
            (Panel::Threads, "99999"),
            (Panel::Processes, "99999"),
            (Panel::Counts, "99999"),
        ] {
            // The text field adds 4 points to the text it shows.
            let width = width_in_font(figures, figures_font()) + 4.0;
            assert!(width <= panel.value_width(), "{figures}: {width}");
        }
    }

    #[test]
    fn a_single_graph_fits_at_the_minimum_window_width() {
        // CPU-like panels measured at the minimum window width leave room for
        // a small graph; Memory-like panels much more.
        let cpu = layout_bar(480.0, &[122.5, 110.5, 121.5], 1);
        assert!(cpu.graphs[0].1 >= MIN_GRAPH_WIDTH);
        assert_eq!(cpu.graphs[0].1, 37.5);
        assert!(cpu.graphs[0].0 + cpu.graphs[0].1 <= 480.0 - SUMMARY_INSET_X + 1e-9);

        let memory = layout_bar(480.0, &[184.5], 1);
        assert!(memory.graphs[0].1 > 200.0);
    }
}
