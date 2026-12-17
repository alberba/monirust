//! What each outline row stands for, and the item objects that represent
//! rows to `NSOutlineView`.

use libc::pid_t;
use monirust::monitor::GroupId;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSNumber;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    Group(GroupId),
    Process(pid_t),
}

/// Sets group codes apart from pids, which stay below 2^31.
const GROUP_TAG: i64 = 1 << 40;

impl Row {
    fn code(self) -> i64 {
        match self {
            Row::Group(id) => GROUP_TAG | id as i64,
            Row::Process(pid) => i64::from(pid),
        }
    }

    pub fn from_item(item: &AnyObject) -> Option<Row> {
        let code = item.downcast_ref::<NSNumber>()?.as_i64();
        Some(if code & GROUP_TAG != 0 {
            Row::Group((code & !GROUP_TAG) as GroupId)
        } else {
            Row::Process(code as pid_t)
        })
    }

    /// The object that stands for this row. Outline views track rows by
    /// item, so callers keep one per row and hand back the same one.
    pub fn new_item(self) -> Retained<NSNumber> {
        NSNumber::new_i64(self.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_survive_the_round_trip() {
        for row in [
            Row::Group(1),
            Row::Group(70_000),
            Row::Process(1),
            Row::Process(99_999),
        ] {
            assert_eq!(Row::from_item(&row.new_item()), Some(row));
        }
    }
}
