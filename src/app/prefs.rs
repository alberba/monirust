//! What the window remembers between launches: the selected view, each
//! view's sort, and its column widths and order.
//!
//! Stored in `NSUserDefaults` under a key per view, so a new view is just
//! another row in [`views::VIEWS`].

use monirust::monitor::Sort;
use monirust::views::{self, View};
use objc2::runtime::AnyObject;
use objc2_foundation::{NSString, NSUserDefaults, ns_string};

use super::cells::Col;

/// Index of the view shown last launch; the first view if none was saved.
pub fn selected_view() -> usize {
    let defaults = NSUserDefaults::standardUserDefaults();
    let Some(key) = defaults.stringForKey(ns_string!("SelectedView")) else {
        return 0;
    };
    views::find(&key.to_string()).unwrap_or(0)
}

pub fn save_selected_view(key: &str) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let value = NSString::from_str(key);
    set(&defaults, &value, &NSString::from_str("SelectedView"));
}

pub fn load_sort(view: &View) -> Sort {
    let defaults = NSUserDefaults::standardUserDefaults();
    let column = defaults
        .stringForKey(&NSString::from_str(&sort_column_key(view.key)))
        .map(|column| column.to_string());
    let ascending = defaults.boolForKey(&NSString::from_str(&sort_ascending_key(view.key)));
    parse_sort(view, column.as_deref(), ascending)
}

pub fn save_sort(view_key: &str, sort: Sort) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let column = NSString::from_str(Col::for_column(sort.column).id());
    set(
        &defaults,
        &column,
        &NSString::from_str(&sort_column_key(view_key)),
    );
    defaults.setBool_forKey(
        sort.ascending,
        &NSString::from_str(&sort_ascending_key(view_key)),
    );
}

pub fn load_columns(view: &View) -> Vec<(Col, f64)> {
    let defaults = NSUserDefaults::standardUserDefaults();
    let saved = defaults
        .stringForKey(&NSString::from_str(&columns_key(view.key)))
        .map(|text| decode_columns(&text.to_string()))
        .unwrap_or_default();
    layout_columns(view, &saved)
}

pub fn save_columns(view_key: &str, columns: &[(Col, f64)]) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let value = NSString::from_str(&encode_columns(columns));
    set(
        &defaults,
        &value,
        &NSString::from_str(&columns_key(view_key)),
    );
}

/// Parses a saved sort, falling back to the view's default when the column
/// is missing or is not one of the view's columns.
pub fn parse_sort(view: &View, column: Option<&str>, ascending: bool) -> Sort {
    column
        .and_then(Col::from_id)
        .map(Col::sort_column)
        .filter(|column| view.columns.contains(column))
        .map(|column| Sort { column, ascending })
        .unwrap_or(view.default_sort)
}

/// Encodes columns as `id=width` entries separated by semicolons. The order
/// of the entries is the column order.
pub fn encode_columns(columns: &[(Col, f64)]) -> String {
    columns
        .iter()
        .map(|(column, width)| format!("{}={width}", column.id()))
        .collect::<Vec<_>>()
        .join(";")
}

/// Inverse of [`encode_columns`]; ignores malformed entries and duplicates.
pub fn decode_columns(text: &str) -> Vec<(Col, f64)> {
    let mut columns: Vec<(Col, f64)> = Vec::new();
    for entry in text.split(';') {
        let Some((id, width)) = entry.split_once('=') else {
            continue;
        };
        let Some(column) = Col::from_id(id) else {
            continue;
        };
        let Ok(width) = width.parse::<f64>() else {
            continue;
        };
        if !width.is_finite() || width <= 0.0 {
            continue;
        }
        if !columns.iter().any(|(seen, _)| *seen == column) {
            columns.push((column, width));
        }
    }
    columns
}

/// Keeps saved columns that belong to the view, in their saved order and
/// width, and appends any column the view has gained since.
pub fn layout_columns(view: &View, saved: &[(Col, f64)]) -> Vec<(Col, f64)> {
    let mut columns: Vec<(Col, f64)> = Vec::new();
    for &(column, width) in saved {
        let in_view = view
            .columns
            .iter()
            .any(|&view_column| Col::for_column(view_column) == column);
        if in_view && !columns.iter().any(|(seen, _)| *seen == column) {
            columns.push((column, width.max(column.min_width())));
        }
    }
    for &view_column in view.columns {
        let column = Col::for_column(view_column);
        if !columns.iter().any(|(seen, _)| *seen == column) {
            columns.push((column, column.width()));
        }
    }
    columns
}

fn sort_column_key(view_key: &str) -> String {
    format!("ViewSort.Column.{view_key}")
}

fn sort_ascending_key(view_key: &str) -> String {
    format!("ViewSort.Ascending.{view_key}")
}

fn columns_key(view_key: &str) -> String {
    format!("ViewColumns.{view_key}")
}

/// `NSUserDefaults.setObject:forKey:` wants an `AnyObject`.
fn set(defaults: &NSUserDefaults, value: &NSString, key: &NSString) {
    let object: &AnyObject = value;
    // SAFETY: the caller passes an NSString and an NSString key.
    unsafe { defaults.setObject_forKey(Some(object), key) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_encode_and_decode_in_order() {
        let columns = [
            (Col::Name, 312.5),
            (Col::Cpu, 64.0),
            (Col::CpuTime, 90.25),
            (Col::CompressedMemory, 140.0),
        ];
        let text = encode_columns(&columns);
        assert_eq!(
            text,
            "name=312.5;cpu=64;cpu-time=90.25;compressed-memory=140"
        );
        assert_eq!(decode_columns(&text), columns);
    }

    #[test]
    fn decoding_skips_malformed_and_duplicate_entries() {
        let decoded =
            decode_columns("name=200;unknown=50;cpu=abc;memory=-4;threads=NaN;cpu=99;pid=64");
        assert_eq!(
            decoded,
            [(Col::Name, 200.0), (Col::Cpu, 99.0), (Col::Pid, 64.0),]
        );
        assert!(decode_columns("").is_empty());
        assert!(decode_columns("garbage").is_empty());
    }

    #[test]
    fn layout_keeps_view_columns_and_appends_new_ones() {
        let saved = [(Col::Memory, 100.0), (Col::Name, 20.0), (Col::Pid, 80.0)];
        let columns = layout_columns(&views::MEMORY, &saved);
        assert_eq!(
            columns,
            [
                (Col::Memory, 100.0),
                (Col::Name, 120.0),
                (Col::Pid, 80.0),
                (Col::CompressedMemory, 132.0),
                (Col::Count, 72.0),
            ]
        );
        // A column from another view is ignored.
        let columns = layout_columns(&views::ALL, &[(Col::CpuTime, 99.0)]);
        assert_eq!(
            columns.iter().map(|(col, _)| *col).collect::<Vec<_>>(),
            [Col::Name, Col::Cpu, Col::Memory, Col::Count, Col::Pid,]
        );
    }

    #[test]
    fn sort_falls_back_when_column_is_unknown_or_not_in_view() {
        assert_eq!(
            parse_sort(&views::CPU, Some("cpu-time"), true),
            Sort {
                column: monirust::monitor::Column::CpuTime,
                ascending: true,
            }
        );
        assert_eq!(
            parse_sort(&views::CPU, Some("memory"), true),
            views::CPU.default_sort
        );
        assert_eq!(parse_sort(&views::CPU, None, true), views::CPU.default_sort);
        assert_eq!(
            parse_sort(&views::CPU, Some("bogus"), false),
            views::CPU.default_sort
        );
    }
}
