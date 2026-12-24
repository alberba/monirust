//! What the window remembers between launches: the selected view, each
//! view's sort, and its column widths and order.
//!
//! Stored in `NSUserDefaults` under a key per view, so a new view is just
//! another row in [`views::VIEWS`]. Widths from the old single-view `Processes`
//! table autosave are imported into the All view once on first launch.

use monirust::monitor::Sort;
use monirust::views::{self, View};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSKeyedUnarchiver, NSNumber, NSString, NSUserDefaults, ns_string,
};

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

/// Whether the user turned the menu bar item on. It is off until then.
pub fn shows_menu_bar(defaults: &NSUserDefaults) -> bool {
    defaults.boolForKey(ns_string!("ShowInMenuBar"))
}

pub fn save_shows_menu_bar(defaults: &NSUserDefaults, on: bool) {
    defaults.setBool_forKey(on, ns_string!("ShowInMenuBar"));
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

/// AppKit's old single-view autosave keys for the table's `Processes`
/// autosave name; newer macOS versions add a format version.
const LEGACY_COLUMN_KEYS: [&str; 3] = [
    "NSTableView Columns v3 Processes",
    "NSTableView Columns v2 Processes",
    "NSTableView Columns Processes",
];

/// Moves the column widths AppKit saved for the old single-view table into
/// the All view's `ViewColumns.all`, once, then removes the old keys. Widths
/// already saved by this build are kept.
pub fn migrate_legacy_columns() {
    let defaults = NSUserDefaults::standardUserDefaults();
    let mut found = false;
    let mut imported = Vec::new();
    for key in LEGACY_COLUMN_KEYS {
        let key = NSString::from_str(key);
        let Some(data) = defaults.dataForKey(&key) else {
            continue;
        };
        found = true;
        if imported.is_empty() {
            imported = decode_legacy_columns(&data);
        }
    }
    if !found {
        return;
    }
    let all_key = NSString::from_str(&columns_key(views::ALL.key));
    if !imported.is_empty() && defaults.stringForKey(&all_key).is_none() {
        let columns = layout_columns(&views::ALL, &imported);
        save_columns(views::ALL.key, &columns);
    }
    for key in LEGACY_COLUMN_KEYS {
        defaults.removeObjectForKey(&NSString::from_str(key));
    }
}

/// Reads AppKit's old table autosave archive: an `Array` of dictionaries
/// with `Identifier` and `Width`. Unknown identifiers, invalid widths and
/// duplicates are skipped; the archived order is kept.
fn decode_legacy_columns(data: &NSData) -> Vec<(Col, f64)> {
    let Some(entries) = unarchive_legacy_array(data) else {
        return Vec::new();
    };
    let mut columns: Vec<(Col, f64)> = Vec::new();
    for entry in entries.iter() {
        let Some(entry) = entry.downcast_ref::<NSDictionary>() else {
            continue;
        };
        // SAFETY: AppKit's column autosave has an NSString for every key.
        let entry = unsafe { entry.cast_unchecked::<NSString, AnyObject>() };
        let Some(identifier) = entry
            .objectForKey(ns_string!("Identifier"))
            .and_then(|value| value.downcast::<NSString>().ok())
        else {
            continue;
        };
        let Some(width) = entry
            .objectForKey(ns_string!("Width"))
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .map(|number| number.doubleValue())
        else {
            continue;
        };
        let Some(column) = Col::from_id(&identifier.to_string()) else {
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

fn unarchive_legacy_array(data: &NSData) -> Option<Retained<NSArray>> {
    // SAFETY: `NSKeyedUnarchiver` only reads `data`. AppKit's old table
    // autosave archive holds Foundation collections, strings and numbers,
    // and uses the top-level key `Array` instead of `root`, so secure coding
    // is turned off and that key is decoded directly.
    let unarchiver = unsafe {
        NSKeyedUnarchiver::initForReadingFromData_error(NSKeyedUnarchiver::alloc(), data)
    }
    .ok()?;
    unsafe { unarchiver.setRequiresSecureCoding(false) };
    let array = unsafe { unarchiver.decodeObjectForKey(ns_string!("Array")) }?;
    array.downcast::<NSArray>().ok()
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
///
/// A default width of another language can only have been chosen: it is saved
/// half a point wider, so [`layout_columns`] does not take it for a default.
pub fn encode_columns(columns: &[(Col, f64)]) -> String {
    columns
        .iter()
        .map(|&(column, width)| {
            let chosen = column.is_default_width(width) && width != column.width();
            let width = if chosen { width + 0.5 } else { width };
            format!("{}={width}", column.id())
        })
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
            // A width nobody chose follows the title when the language changes.
            let width = if column.is_default_width(width) {
                column.width()
            } else {
                width.max(column.min_width())
            };
            columns.push((column, width));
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

/// Defaults for a test, in a file of its own that goes with them. macOS keeps
/// a file in the Preferences folder for any other name, also once it is empty.
#[cfg(test)]
pub struct TestDefaults {
    pub defaults: Retained<NSUserDefaults>,
    pub name: Retained<NSString>,
    _folder: crate::test_folder::TestFolder,
}

#[cfg(test)]
impl TestDefaults {
    pub fn new() -> Self {
        let folder = crate::test_folder::TestFolder::new();
        let name = NSString::from_str(folder.join("test-defaults").to_str().unwrap());
        TestDefaults {
            defaults: Self::open(&name),
            name,
            _folder: folder,
        }
    }

    pub fn open(name: &NSString) -> Retained<NSUserDefaults> {
        NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(name)).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSKeyedArchiver;

    #[test]
    fn the_menu_bar_item_is_off_until_it_is_turned_on() {
        let own = TestDefaults::new();
        let defaults = &own.defaults;
        let first = shows_menu_bar(defaults);
        let saved = [true, false].map(|on| {
            save_shows_menu_bar(defaults, on);
            shows_menu_bar(defaults)
        });
        assert!(!first);
        assert_eq!(saved, [true, false]);
    }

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
    fn default_widths_follow_the_language_and_chosen_ones_stay() {
        use monirust::lang::{Lang, with};
        let english = with(Lang::En, || layout_columns(&views::ENERGY, &[]));
        let spanish = with(Lang::Es, || layout_columns(&views::ENERGY, &[]));
        assert_ne!(english, spanish);
        with(Lang::Es, || {
            assert_eq!(layout_columns(&views::ENERGY, &english), spanish);
            let chosen = [(Col::PreventingSleep, 90.0)];
            assert_eq!(layout_columns(&views::ENERGY, &chosen)[0], chosen[0]);
        });
        assert_eq!(layout_columns(&views::ENERGY, &spanish), english);
    }

    #[test]
    fn a_chosen_width_equal_to_another_language_default_stays() {
        use monirust::lang::{Lang, with};
        let width = |lang| with(lang, || Col::CpuTime.width());
        for (lang, other) in [(Lang::En, Lang::Es), (Lang::Es, Lang::En)] {
            let saved = with(lang, || encode_columns(&[(Col::CpuTime, width(other))]));
            for next in Lang::ALL {
                let columns = with(next, || {
                    layout_columns(&views::CPU, &decode_columns(&saved))
                });
                assert_eq!(columns[0], (Col::CpuTime, width(other) + 0.5));
            }
            // The default of the language on screen is still a default.
            let saved = with(lang, || encode_columns(&[(Col::CpuTime, width(lang))]));
            let columns = with(other, || {
                layout_columns(&views::CPU, &decode_columns(&saved))
            });
            assert_eq!(columns[0], (Col::CpuTime, width(other)));
        }
    }

    #[test]
    fn legacy_autosave_columns_are_decoded_in_order() {
        let data = legacy_archive(&[
            ("name", 312.5),
            ("cpu", 64.0),
            ("unknown", 50.0),
            ("memory", -4.0),
            ("count", 72.0),
            ("name", 99.0),
            ("pid", 64.0),
        ]);
        assert_eq!(
            decode_legacy_columns(&data),
            [
                (Col::Name, 312.5),
                (Col::Cpu, 64.0),
                (Col::Count, 72.0),
                (Col::Pid, 64.0),
            ]
        );
        assert!(decode_legacy_columns(&NSData::with_bytes(b"not an archive")).is_empty());
    }

    /// Builds the archive AppKit's old `autosaveTableColumns` wrote: an array
    /// of `{Identifier, Width, Hidden}` dictionaries under the `Array` key.
    fn legacy_archive(columns: &[(&str, f64)]) -> Retained<NSData> {
        let mut entries: Vec<Retained<NSDictionary<NSString, AnyObject>>> = Vec::new();
        for &(identifier, width) in columns {
            let identifier = NSString::from_str(identifier);
            let width = NSNumber::numberWithDouble(width);
            let hidden = NSNumber::numberWithBool(false);
            let objects: [&AnyObject; 3] = [&identifier, &width, &hidden];
            entries.push(NSDictionary::from_slices(
                &[
                    ns_string!("Identifier"),
                    ns_string!("Width"),
                    ns_string!("Hidden"),
                ],
                &objects,
            ));
        }
        let array = NSArray::from_retained_slice(&entries);
        let archiver = NSKeyedArchiver::initRequiringSecureCoding(NSKeyedArchiver::alloc(), false);
        // SAFETY: `array` is an NSArray of Foundation dictionaries, strings
        // and numbers, and `Array` is AppKit's top-level autosave key.
        unsafe { archiver.encodeObject_forKey(Some(&array), ns_string!("Array")) };
        archiver.finishEncoding();
        archiver.encodedData()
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
