//! Table columns and the cell views that fill them.

use monirust::monitor::Column;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSFont, NSFontWeightRegular, NSImageScaling, NSImageView,
    NSLineBreakMode, NSTableCellView, NSTableColumn, NSTableColumnResizingOptions, NSTextAlignment,
    NSTextField, NSUserInterfaceItemIdentification,
};
use objc2_foundation::{
    MainThreadMarker, NSPoint, NSRect, NSSize, NSSortDescriptor, NSString, ns_string,
};

/// Height of every row, in points (Activity Monitor's compact rows).
pub const ROW_HEIGHT: f64 = 20.0;
const ICON: f64 = 16.0;
const TEXT_HEIGHT: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Name,
    Cpu,
    Memory,
    Count,
    Pid,
}

impl Col {
    pub const ALL: [Col; 5] = [Col::Name, Col::Cpu, Col::Memory, Col::Count, Col::Pid];

    pub fn identifier(self) -> &'static NSString {
        match self {
            Col::Name => ns_string!("name"),
            Col::Cpu => ns_string!("cpu"),
            Col::Memory => ns_string!("memory"),
            Col::Count => ns_string!("count"),
            Col::Pid => ns_string!("pid"),
        }
    }

    pub fn from_identifier(identifier: &NSString) -> Option<Col> {
        Col::ALL
            .into_iter()
            .find(|col| identifier.isEqualToString(col.identifier()))
    }

    fn title(self) -> &'static NSString {
        match self {
            Col::Name => ns_string!("Name"),
            Col::Cpu => ns_string!("% CPU"),
            Col::Memory => ns_string!("Memory"),
            Col::Count => ns_string!("Processes"),
            Col::Pid => ns_string!("PID"),
        }
    }

    fn width(self) -> f64 {
        match self {
            Col::Name => 280.0,
            Col::Cpu => 64.0,
            Col::Memory => 84.0,
            Col::Count => 72.0,
            Col::Pid => 64.0,
        }
    }

    pub fn sort_column(self) -> Column {
        match self {
            Col::Name => Column::Name,
            Col::Cpu => Column::Cpu,
            Col::Memory => Column::Memory,
            Col::Count => Column::Processes,
            Col::Pid => Column::Pid,
        }
    }

    fn is_numeric(self) -> bool {
        self != Col::Name
    }

    pub fn make_column(self, mtm: MainThreadMarker) -> Retained<NSTableColumn> {
        let column =
            NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), self.identifier());
        column.setTitle(self.title());
        column.setWidth(self.width());
        column.setMinWidth(if self == Col::Name { 120.0 } else { 40.0 });
        if self.is_numeric() {
            column.headerCell().setAlignment(NSTextAlignment::Right);
            column.setResizingMask(NSTableColumnResizingOptions::UserResizingMask);
        } else {
            column.setResizingMask(
                NSTableColumnResizingOptions::UserResizingMask
                    | NSTableColumnResizingOptions::AutoresizingMask,
            );
        }
        // Names read best A to Z; figures, largest first.
        let descriptor = NSSortDescriptor::sortDescriptorWithKey_ascending(
            Some(self.identifier()),
            !self.is_numeric(),
        );
        column.setSortDescriptorPrototype(Some(&descriptor));
        column
    }

    /// A new cell view for this column; the table reuses it afterwards.
    pub fn make_cell(self, width: f64, mtm: MainThreadMarker) -> Retained<NSTableCellView> {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, ROW_HEIGHT));
        let cell = NSTableCellView::initWithFrame(NSTableCellView::alloc(mtm), frame);
        cell.setIdentifier(Some(self.identifier()));

        let text_x = if self == Col::Name { ICON + 6.0 } else { 2.0 };
        let text = NSTextField::labelWithString(ns_string!(""), mtm);
        text.setFrame(NSRect::new(
            NSPoint::new(text_x, (ROW_HEIGHT - TEXT_HEIGHT) / 2.0),
            NSSize::new((width - text_x - 2.0).max(0.0), TEXT_HEIGHT),
        ));
        text.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewMinYMargin
                | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        text.setUsesSingleLineMode(true);
        let size = NSFont::systemFontSize();
        if self.is_numeric() {
            text.setAlignment(NSTextAlignment::Right);
            // Digits of equal width keep columns of figures aligned.
            // SAFETY: reading an AppKit constant.
            let weight = unsafe { NSFontWeightRegular };
            text.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
                size, weight,
            )));
        } else {
            text.setFont(Some(&NSFont::systemFontOfSize(size)));
        }
        cell.addSubview(&text);
        // SAFETY: the text field is a subview of the cell, as required.
        unsafe { cell.setTextField(Some(&text)) };

        if self == Col::Name {
            let image = NSImageView::new(mtm);
            image.setFrame(NSRect::new(
                NSPoint::new(2.0, (ROW_HEIGHT - ICON) / 2.0),
                NSSize::new(ICON, ICON),
            ));
            image.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewMinYMargin
                    | NSAutoresizingMaskOptions::ViewMaxYMargin,
            );
            image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            cell.addSubview(&image);
            // SAFETY: the image view is a subview of the cell, as required.
            unsafe { cell.setImageView(Some(&image)) };
        }
        cell
    }
}
