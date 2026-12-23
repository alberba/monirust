//! The What's New sheet: the running version's notes, once on the first
//! launch after an update and at any time from Help › What's New.
//!
//! The sheet only presents the notes carried by the app; nothing is fetched
//! from the network and nothing runs while the window is hidden.

use std::cell::RefCell;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSBorderType, NSColor, NSControlSize, NSFont, NSFontAttributeName,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSLineBreakMode, NSLinkAttributeName,
    NSModalResponse, NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSScrollView,
    NSScroller, NSScrollerStyle, NSTextAlignment, NSTextTab, NSTextTabOptionKey, NSTextView,
    NSView, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDictionary, NSMutableAttributedString, NSPoint, NSRange, NSRect,
    NSSize, NSString, NSURL, NSUserDefaults, ns_string,
};

use monirust::release_notes::{self, Block, Span as NoteSpan};
use monirust::texts;

use super::controller::Controller;
use super::lang::ns;

/// Defaults key holding the last version that ran.
const SEEN_KEY: &str = "LastSeenVersion";

/// Defaults keys that 0.1.0 left behind: the window frame and the process
/// table's columns and order, saved under their autosave names. A genuine
/// first install has none of them before the window is built.
const PREVIOUS_INSTALL_KEYS: [&str; 3] = [
    "NSWindow Frame MainWindow",
    "NSTableView Columns v3 Processes",
    "NSTableView Supports v2 Processes",
];

/// Fixed width of the notes list in the sheets, in points.
pub const NOTES_WIDTH: f64 = 400.0;
/// Distance from the bullet to the text and between wrapped lines, in points.
const BULLET_INDENT: f64 = 16.0;
/// Space between list items, in points.
const ITEM_SPACING: f64 = 8.0;
const BULLET: &str = "•";

/// Whether an older version of monirust ran on this machine, judged by the
/// keys 0.1.0 left in `NSUserDefaults`. Call before building the window,
/// which can write the frame key on a first install too.
pub fn previous_install() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    PREVIOUS_INSTALL_KEYS
        .iter()
        .any(|key| defaults.objectForKey(&NSString::from_str(key)).is_some())
}

/// Shows the running version's notes the first time a new version launches,
/// including an upgrade from a version that stored no last version; a
/// first-ever install only records the version.
pub fn show_on_update(controller: &Controller, previous_install: bool) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(SEEN_KEY);
    let seen = defaults.stringForKey(&key).map(|seen| seen.to_string());
    let current = release_notes::VERSION;
    if release_notes::should_record_seen(seen.as_deref(), current) {
        let value = NSString::from_str(current);
        // SAFETY: `value` is an NSString, a valid property list object.
        unsafe { defaults.setObject_forKey(Some(&value), &key) };
    }
    if release_notes::should_show_on_launch(seen.as_deref(), previous_install, current) {
        present(
            controller.sheet_window(),
            controller.mtm(),
            current,
            release_notes::NOTES,
        );
    }
}

/// Shows the running version's notes from Help › What's New.
pub fn show(controller: &Controller) {
    present(
        controller.sheet_window(),
        controller.mtm(),
        release_notes::VERSION,
        release_notes::NOTES,
    );
}

/// Presents release notes in a What's New sheet on `window`. Takes any
/// version and its Markdown notes, so the update flow can reuse it.
pub fn present(window: &NSWindow, mtm: MainThreadMarker, version: &str, notes: &str) {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&texts::whats_new_in(version)));
    alert.setInformativeText(ns_string!(""));
    let max_height = (window.frame().size.height * 0.6).max(120.0);
    let view = notes_view(mtm, notes, max_height);
    alert.setAccessoryView(Some(&view));
    alert.addButtonWithTitle(&ns(texts::OK));
    // Hold the alert and its accessory view only until the sheet ends, then
    // drop our references in the completion handler so nothing outlives it.
    let held = Rc::new(RefCell::new(Some((alert, view))));
    let release = Rc::clone(&held);
    let handler = RcBlock::new(move |_: NSModalResponse| {
        let _ = release.borrow_mut().take();
    });
    {
        let hold = held.borrow();
        let (alert, view) = hold.as_ref().expect("just stored");
        alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
        scroll_to_top(view);
    }
}

/// Shows the top of a notes view from [`notes_view`]. Call right after
/// `beginSheetModalForWindow`: ordering the sheet in focuses the selectable
/// text and starts an animated scroll that centres it in the clip view, and
/// scrolling here cancels that animation.
pub fn scroll_to_top(view: &NSView) {
    if let Some(scroll) = view.downcast_ref::<NSScrollView>() {
        let clip = scroll.contentView();
        clip.scrollToPoint(NSPoint::new(0.0, 0.0));
        scroll.reflectScrolledClipView(&clip);
    }
}

/// Builds the reusable notes list: one bulleted entry per change, with a
/// semibold title above its secondary-colour sentence and wrapped lines
/// aligned with the title. Section headings and generic Markdown release
/// bodies use the same list. Scrolls only when taller than `max_height`.
pub fn notes_view(mtm: MainThreadMarker, notes: &str, max_height: f64) -> Retained<NSView> {
    let document = release_notes::blocks(notes);
    let paragraphs = paragraphs(&document);
    let attributed = attributed(&paragraphs);

    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(NOTES_WIDTH, 1.0));
    let text = NSTextView::initWithFrame(NSTextView::alloc(mtm), frame);
    text.setEditable(false);
    text.setSelectable(true);
    text.setRichText(true);
    text.setDrawsBackground(false);
    text.setTextContainerInset(NSSize::new(0.0, 0.0));
    text.setHorizontallyResizable(false);
    text.setVerticallyResizable(false);
    text.setUsesFontPanel(false);
    text.setUsesFindPanel(false);
    text.setAllowsUndo(false);
    text.setAutomaticLinkDetectionEnabled(false);
    text.setDisplaysLinkToolTips(true);
    let size = NSFont::systemFontSize();
    text.setFont(Some(&NSFont::systemFontOfSize(size)));
    text.setTextColor(Some(&NSColor::labelColor()));
    if let Some(storage) = unsafe { text.textStorage() } {
        storage.setAttributedString(&attributed);
    }

    let container = unsafe { text.textContainer() }.expect("NSTextView has a text container");
    container.setLineFragmentPadding(0.0);
    container.setWidthTracksTextView(false);
    container.setHeightTracksTextView(false);
    container.setContainerSize(NSSize::new(NOTES_WIDTH, 100_000.0));
    let layout = unsafe { text.layoutManager() }.expect("NSTextView has a layout manager");
    let height_at = |width: f64| {
        container.setContainerSize(NSSize::new(width, 100_000.0));
        layout.ensureLayoutForTextContainer(&container);
        layout
            .usedRectForTextContainer(&container)
            .size
            .height
            .ceil()
            .max(1.0)
    };
    let mut width = NOTES_WIDTH;
    let mut height = height_at(width);
    if height > max_height {
        // The vertical scroller takes its width from the clip view, so lay
        // the text out narrower or the ends of long lines are cut off.
        let scroller = NSScroller::scrollerWidthForControlSize_scrollerStyle(
            NSControlSize::Regular,
            NSScrollerStyle::Legacy,
            mtm,
        );
        width = NOTES_WIDTH - scroller;
        height = height_at(width);
    }
    container.setContainerSize(NSSize::new(width, height));
    text.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(width, height),
    ));
    text.setMaxSize(NSSize::new(width, height));
    // Replacing the text leaves the selection at its end; the sheet makes the
    // selectable text first responder and would scroll that end into view.
    text.setSelectedRange(NSRange::new(0, 0));

    if height <= max_height {
        // SAFETY: NSTextView is a kind of NSView.
        unsafe { Retained::cast_unchecked::<NSView>(text) }
    } else {
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(NOTES_WIDTH, max_height)),
        );
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&text));
        // SAFETY: NSScrollView is a kind of NSView.
        unsafe { Retained::cast_unchecked::<NSView>(scroll) }
    }
}

#[derive(Clone, Copy)]
enum ColorRole {
    Label,
    Secondary,
    Link,
}

struct Run {
    text: String,
    bold: bool,
    color: ColorRole,
    link: Option<String>,
}

struct Paragraph {
    runs: Vec<Run>,
    first_indent: f64,
    head_indent: f64,
    before: f64,
    after: f64,
    bullet_tab: bool,
}

fn paragraphs(document: &[Block]) -> Vec<Paragraph> {
    let mut result = Vec::new();
    for (index, block) in document.iter().enumerate() {
        let last = index + 1 == document.len();
        match block {
            Block::Heading(text) => result.push(Paragraph {
                runs: vec![Run {
                    text: text.clone(),
                    bold: true,
                    color: ColorRole::Label,
                    link: None,
                }],
                first_indent: 0.0,
                head_indent: 0.0,
                before: if result.is_empty() { 0.0 } else { 4.0 },
                after: if last { 0.0 } else { 4.0 },
                bullet_tab: false,
            }),
            Block::Item {
                title: Some(title),
                body,
            } => {
                result.push(Paragraph {
                    runs: vec![
                        bullet_run(),
                        Run {
                            text: title.clone(),
                            bold: true,
                            color: ColorRole::Label,
                            link: None,
                        },
                    ],
                    first_indent: 0.0,
                    head_indent: BULLET_INDENT,
                    before: 0.0,
                    after: 0.0,
                    bullet_tab: true,
                });
                result.push(Paragraph {
                    runs: spans_to_runs(body, ColorRole::Secondary),
                    first_indent: BULLET_INDENT,
                    head_indent: BULLET_INDENT,
                    before: 0.0,
                    after: if last { 0.0 } else { ITEM_SPACING },
                    bullet_tab: false,
                });
            }
            Block::Item { title: None, body } => {
                let mut runs = vec![bullet_run()];
                runs.extend(spans_to_runs(body, ColorRole::Secondary));
                result.push(Paragraph {
                    runs,
                    first_indent: 0.0,
                    head_indent: BULLET_INDENT,
                    before: 0.0,
                    after: if last { 0.0 } else { ITEM_SPACING },
                    bullet_tab: true,
                });
            }
            Block::Paragraph(spans) => result.push(Paragraph {
                runs: spans_to_runs(spans, ColorRole::Secondary),
                first_indent: 0.0,
                head_indent: 0.0,
                before: 0.0,
                after: if last { 0.0 } else { ITEM_SPACING },
                bullet_tab: false,
            }),
        }
    }
    result
}

fn bullet_run() -> Run {
    Run {
        text: format!("{BULLET}\t"),
        bold: false,
        color: ColorRole::Secondary,
        link: None,
    }
}

fn spans_to_runs(spans: &[NoteSpan], default_color: ColorRole) -> Vec<Run> {
    spans
        .iter()
        .map(|span| Run {
            text: span.text.clone(),
            bold: span.bold,
            color: if span.link.is_some() {
                ColorRole::Link
            } else {
                default_color
            },
            link: span.link.clone(),
        })
        .collect()
}

fn paragraph_style(paragraph: &Paragraph) -> Retained<NSMutableParagraphStyle> {
    let style = NSMutableParagraphStyle::new();
    style.setFirstLineHeadIndent(paragraph.first_indent);
    style.setHeadIndent(paragraph.head_indent);
    style.setParagraphSpacingBefore(paragraph.before);
    style.setParagraphSpacing(paragraph.after);
    style.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    if paragraph.bullet_tab {
        let options: Retained<NSDictionary<NSTextTabOptionKey, AnyObject>> = NSDictionary::new();
        // SAFETY: `options` is an empty options dictionary of the expected type.
        let tab = unsafe {
            NSTextTab::initWithTextAlignment_location_options(
                NSTextTab::alloc(),
                NSTextAlignment::Left,
                BULLET_INDENT,
                &options,
            )
        };
        let tabs = NSArray::from_retained_slice(&[tab]);
        style.setTabStops(Some(&tabs));
    }
    style
}

fn attributed(paragraphs: &[Paragraph]) -> Retained<NSMutableAttributedString> {
    let result = NSMutableAttributedString::new();
    let size = NSFont::systemFontSize();
    let regular = NSFont::systemFontOfSize(size);
    // SAFETY: reading an AppKit constant.
    let semibold_weight = unsafe { NSFontWeightSemibold };
    let semibold = NSFont::systemFontOfSize_weight(size, semibold_weight);
    let label = NSColor::labelColor();
    let secondary = NSColor::secondaryLabelColor();
    let link_color = NSColor::linkColor();

    for (index, paragraph) in paragraphs.iter().enumerate() {
        let line = NSMutableAttributedString::new();
        for run in &paragraph.runs {
            let string = NSString::from_str(&run.text);
            let piece = NSMutableAttributedString::initWithString(
                NSMutableAttributedString::alloc(),
                &string,
            );
            let range = NSRange::new(0, string.length());
            let font: &NSFont = if run.bold { &semibold } else { &regular };
            let color: &NSColor = match run.color {
                ColorRole::Label => &label,
                ColorRole::Secondary => &secondary,
                ColorRole::Link => &link_color,
            };
            // SAFETY: AppKit attribute names and values of the documented types.
            unsafe {
                piece.addAttribute_value_range(NSFontAttributeName, as_any(font), range);
                piece.addAttribute_value_range(
                    NSForegroundColorAttributeName,
                    as_any(color),
                    range,
                );
                if let Some(url) = &run.link {
                    let url_string = NSString::from_str(url);
                    if let Some(url) = NSURL::URLWithString(&url_string) {
                        piece.addAttribute_value_range(NSLinkAttributeName, as_any(&*url), range);
                    }
                }
            }
            line.appendAttributedString(&piece);
        }
        if index + 1 < paragraphs.len() {
            let newline = NSMutableAttributedString::initWithString(
                NSMutableAttributedString::alloc(),
                ns_string!("\n"),
            );
            line.appendAttributedString(&newline);
        }
        let style = paragraph_style(paragraph);
        let length = line.length();
        if length > 0 {
            let range = NSRange::new(0, length);
            // SAFETY: the paragraph style is an NSParagraphStyle for this range.
            unsafe {
                line.addAttribute_value_range(
                    NSParagraphStyleAttributeName,
                    as_any(&*style),
                    range,
                );
            }
        }
        result.appendAttributedString(&line);
    }
    result
}

fn as_any<T>(value: &T) -> &AnyObject {
    // SAFETY: Objective-C objects share the same root layout.
    unsafe { &*(value as *const T).cast::<AnyObject>() }
}
