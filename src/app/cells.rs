//! Table columns and the cell views that fill them.

use monirust::lang::{self, Lang, Text};
use monirust::monitor::Column;
use monirust::texts;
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

use super::lang::ns;

/// Height of every row, in points (Activity Monitor's compact rows).
pub const ROW_HEIGHT: f64 = 20.0;
const ICON: f64 = 16.0;
const TEXT_HEIGHT: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Col {
    Name,
    Cpu,
    CpuTime,
    Threads,
    Memory,
    CompressedMemory,
    BytesWritten,
    BytesRead,
    WriteRate,
    ReadRate,
    SentBytes,
    ReceivedBytes,
    SentRate,
    ReceivedRate,
    Power,
    PreventingSleep,
    Gpu,
    GpuTime,
    Count,
    Pid,
}

impl Col {
    pub fn id(self) -> &'static str {
        match self {
            Col::Name => "name",
            Col::Cpu => "cpu",
            Col::CpuTime => "cpu-time",
            Col::Threads => "threads",
            Col::Memory => "memory",
            Col::CompressedMemory => "compressed-memory",
            Col::BytesWritten => "bytes-written",
            Col::BytesRead => "bytes-read",
            Col::WriteRate => "write-rate",
            Col::ReadRate => "read-rate",
            Col::SentBytes => "sent-bytes",
            Col::ReceivedBytes => "received-bytes",
            Col::SentRate => "sent-rate",
            Col::ReceivedRate => "received-rate",
            Col::Power => "power",
            Col::PreventingSleep => "preventing-sleep",
            Col::Gpu => "gpu",
            Col::GpuTime => "gpu-time",
            Col::Count => "count",
            Col::Pid => "pid",
        }
    }

    pub fn identifier(self) -> &'static NSString {
        match self {
            Col::Name => ns_string!("name"),
            Col::Cpu => ns_string!("cpu"),
            Col::CpuTime => ns_string!("cpu-time"),
            Col::Threads => ns_string!("threads"),
            Col::Memory => ns_string!("memory"),
            Col::CompressedMemory => ns_string!("compressed-memory"),
            Col::BytesWritten => ns_string!("bytes-written"),
            Col::BytesRead => ns_string!("bytes-read"),
            Col::WriteRate => ns_string!("write-rate"),
            Col::ReadRate => ns_string!("read-rate"),
            Col::SentBytes => ns_string!("sent-bytes"),
            Col::ReceivedBytes => ns_string!("received-bytes"),
            Col::SentRate => ns_string!("sent-rate"),
            Col::ReceivedRate => ns_string!("received-rate"),
            Col::Power => ns_string!("power"),
            Col::PreventingSleep => ns_string!("preventing-sleep"),
            Col::Gpu => ns_string!("gpu"),
            Col::GpuTime => ns_string!("gpu-time"),
            Col::Count => ns_string!("count"),
            Col::Pid => ns_string!("pid"),
        }
    }

    pub fn from_identifier(identifier: &NSString) -> Option<Col> {
        let id = identifier.to_string();
        Col::from_id(&id)
    }

    pub fn from_id(id: &str) -> Option<Col> {
        [
            Col::Name,
            Col::Cpu,
            Col::CpuTime,
            Col::Threads,
            Col::Memory,
            Col::CompressedMemory,
            Col::BytesWritten,
            Col::BytesRead,
            Col::WriteRate,
            Col::ReadRate,
            Col::SentBytes,
            Col::ReceivedBytes,
            Col::SentRate,
            Col::ReceivedRate,
            Col::Power,
            Col::PreventingSleep,
            Col::Gpu,
            Col::GpuTime,
            Col::Count,
            Col::Pid,
        ]
        .into_iter()
        .find(|col| col.id() == id)
    }

    pub fn for_column(column: Column) -> Col {
        match column {
            Column::Name => Col::Name,
            Column::Cpu => Col::Cpu,
            Column::CpuTime => Col::CpuTime,
            Column::Threads => Col::Threads,
            Column::Memory => Col::Memory,
            Column::CompressedMemory => Col::CompressedMemory,
            Column::BytesWritten => Col::BytesWritten,
            Column::BytesRead => Col::BytesRead,
            Column::WriteRate => Col::WriteRate,
            Column::ReadRate => Col::ReadRate,
            Column::SentBytes => Col::SentBytes,
            Column::ReceivedBytes => Col::ReceivedBytes,
            Column::SentRate => Col::SentRate,
            Column::ReceivedRate => Col::ReceivedRate,
            Column::Power => Col::Power,
            Column::PreventingSleep => Col::PreventingSleep,
            Column::Gpu => Col::Gpu,
            Column::GpuTime => Col::GpuTime,
            Column::Processes => Col::Count,
            Column::Pid => Col::Pid,
        }
    }

    fn title(self) -> Text {
        match self {
            Col::Name => texts::NAME,
            Col::Cpu => texts::CPU_PERCENT,
            Col::CpuTime => texts::CPU_TIME,
            Col::Threads => texts::THREADS,
            Col::Memory => texts::MEMORY,
            Col::CompressedMemory => texts::COMPRESSED_MEMORY,
            Col::BytesWritten => texts::BYTES_WRITTEN,
            Col::BytesRead => texts::BYTES_READ,
            Col::WriteRate => texts::WRITE_RATE,
            Col::ReadRate => texts::READ_RATE,
            Col::SentBytes => texts::SENT_BYTES,
            Col::ReceivedBytes => texts::RECEIVED_BYTES,
            Col::SentRate => texts::SENT_RATE,
            Col::ReceivedRate => texts::RECEIVED_RATE,
            Col::Power => texts::POWER,
            Col::PreventingSleep => texts::PREVENTING_SLEEP,
            Col::Gpu => texts::GPU_PERCENT,
            Col::GpuTime => texts::GPU_TIME,
            Col::Count => texts::PROCESSES,
            Col::Pid => texts::PID,
        }
    }

    /// Default width in points, enough for the title and the sort arrow.
    pub fn width(self) -> f64 {
        self.width_in(lang::current())
    }

    /// Whether `width` is the default in some language, so nobody chose it.
    pub fn is_default_width(self, width: f64) -> bool {
        Lang::ALL.iter().any(|&lang| self.width_in(lang) == width)
    }

    fn width_in(self, lang: Lang) -> f64 {
        if lang == Lang::Es {
            // Only where the Spanish title needs more.
            match self {
                Col::CpuTime | Col::GpuTime => return 104.0,
                Col::Threads => return 92.0,
                Col::SentBytes => return 98.0,
                Col::ReceivedRate => return 84.0,
                Col::PreventingSleep => return 160.0,
                _ => {}
            }
        }
        match self {
            Col::Name => 280.0,
            Col::Cpu | Col::Gpu => 64.0,
            Col::CpuTime | Col::GpuTime => 88.0,
            Col::Threads => 64.0,
            Col::Memory => 84.0,
            Col::CompressedMemory => 132.0,
            Col::BytesWritten => 100.0,
            Col::BytesRead => 100.0,
            Col::WriteRate => 84.0,
            Col::ReadRate => 84.0,
            Col::SentBytes => 88.0,
            Col::ReceivedBytes => 110.0,
            Col::SentRate => 72.0,
            Col::ReceivedRate => 80.0,
            Col::Power => 80.0,
            Col::PreventingSleep => 120.0,
            Col::Count => 72.0,
            Col::Pid => 64.0,
        }
    }

    pub fn min_width(self) -> f64 {
        if self == Col::Name { 120.0 } else { 40.0 }
    }

    pub fn sort_column(self) -> Column {
        match self {
            Col::Name => Column::Name,
            Col::Cpu => Column::Cpu,
            Col::CpuTime => Column::CpuTime,
            Col::Threads => Column::Threads,
            Col::Memory => Column::Memory,
            Col::CompressedMemory => Column::CompressedMemory,
            Col::BytesWritten => Column::BytesWritten,
            Col::BytesRead => Column::BytesRead,
            Col::WriteRate => Column::WriteRate,
            Col::ReadRate => Column::ReadRate,
            Col::SentBytes => Column::SentBytes,
            Col::ReceivedBytes => Column::ReceivedBytes,
            Col::SentRate => Column::SentRate,
            Col::ReceivedRate => Column::ReceivedRate,
            Col::Power => Column::Power,
            Col::PreventingSleep => Column::PreventingSleep,
            Col::Gpu => Column::Gpu,
            Col::GpuTime => Column::GpuTime,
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
        column.setTitle(&ns(self.title()));
        column.setWidth(self.width());
        column.setMinWidth(self.min_width());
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
        text.setLineBreakMode(if self == Col::Name {
            // The end tells helpers apart, and holds the branch or the mark of
            // an abandoned process.
            NSLineBreakMode::ByTruncatingMiddle
        } else {
            NSLineBreakMode::ByTruncatingTail
        });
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

#[cfg(test)]
mod tests {
    use super::super::lang::text_width;
    use super::super::window::DEFAULT_WIDTH;
    use super::*;

    const COLUMNS: [Col; 20] = [
        Col::Name,
        Col::Cpu,
        Col::CpuTime,
        Col::Threads,
        Col::Memory,
        Col::CompressedMemory,
        Col::BytesWritten,
        Col::BytesRead,
        Col::WriteRate,
        Col::ReadRate,
        Col::SentBytes,
        Col::ReceivedBytes,
        Col::SentRate,
        Col::ReceivedRate,
        Col::Power,
        Col::PreventingSleep,
        Col::Gpu,
        Col::GpuTime,
        Col::Count,
        Col::Pid,
    ];

    #[test]
    fn default_widths_fit_the_titles() {
        // Header cell padding and the sort arrow.
        const EXTRA: f64 = 18.0;
        for lang in Lang::ALL {
            for col in COLUMNS {
                let title = lang::with(lang, || col.title().get());
                let width = text_width(title, NSFont::smallSystemFontSize());
                assert!(width + EXTRA <= col.width_in(lang), "{title}: {width}");
            }
        }
    }

    #[test]
    fn spanish_tables_fit_where_the_english_ones_do() {
        const SPACING: f64 = 17.0;
        for view in monirust::views::VIEWS {
            let total = |lang| -> f64 {
                let cols = view.columns.iter().map(|&column| Col::for_column(column));
                cols.map(|col| col.width_in(lang) + SPACING).sum()
            };
            let limit = total(Lang::En).max(DEFAULT_WIDTH);
            assert!(total(Lang::Es) <= limit, "{}", view.key);
        }
    }

    #[test]
    fn columns_round_trip_through_identifiers() {
        for col in COLUMNS {
            assert_eq!(Col::from_id(col.id()), Some(col));
            assert_eq!(Col::for_column(col.sort_column()), col);
        }
        let mut ids: Vec<_> = COLUMNS.iter().map(|col| col.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COLUMNS.len());
    }
}
