//! What each outline row stands for, and the item objects that represent
//! rows to `NSOutlineView`.

use libc::pid_t;
use monirust::monitor::{GroupId, ProjectId};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSNumber;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    Group(GroupId),
    /// A repository inside an app's group.
    Project(ProjectId),
    /// A process that others of its project are folded in. It is a row apart
    /// from [`Row::Process`], so one that starts or stops holding others is
    /// replaced and the outline never has to change its mind about whether a
    /// row opens.
    Holder(pid_t),
    Process(pid_t),
}

/// Sets group codes apart from pids, which stay below 2^31.
const GROUP_TAG: i64 = 1 << 40;
/// Sets project codes apart from both.
const PROJECT_TAG: i64 = 1 << 41;
const HOLDER_TAG: i64 = 1 << 42;

impl Row {
    fn code(self) -> i64 {
        match self {
            Row::Group(id) => GROUP_TAG | id as i64,
            Row::Project(id) => PROJECT_TAG | id as i64,
            Row::Holder(pid) => HOLDER_TAG | i64::from(pid),
            Row::Process(pid) => i64::from(pid),
        }
    }

    pub fn from_item(item: &AnyObject) -> Option<Row> {
        let code = item.downcast_ref::<NSNumber>()?.as_i64();
        Some(if code & GROUP_TAG != 0 {
            Row::Group((code & !GROUP_TAG) as GroupId)
        } else if code & PROJECT_TAG != 0 {
            Row::Project((code & !PROJECT_TAG) as ProjectId)
        } else if code & HOLDER_TAG != 0 {
            Row::Holder((code & !HOLDER_TAG) as pid_t)
        } else {
            Row::Process(code as pid_t)
        })
    }

    /// The object that stands for this row. Outline views track rows by
    /// item, so callers keep one per row and hand back the same one.
    pub fn new_item(self) -> Retained<NSNumber> {
        NSNumber::new_i64(self.code())
    }

    /// Whether it has rows under it.
    pub fn opens(self) -> bool {
        !matches!(self, Row::Process(_))
    }

    /// How deep the row can be; one of a level is never inside another.
    pub fn level(self) -> usize {
        match self {
            Row::Group(_) => 0,
            Row::Project(_) => 1,
            Row::Holder(_) => 2,
            Row::Process(_) => 3,
        }
    }

    /// The process the row stands for, whatever it holds.
    pub fn pid(self) -> Option<pid_t> {
        match self {
            Row::Holder(pid) | Row::Process(pid) => Some(pid),
            Row::Group(_) | Row::Project(_) => None,
        }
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
            Row::Project(1),
            Row::Project(70_000),
            Row::Holder(1),
            Row::Holder(99_999),
            Row::Process(1),
            Row::Process(99_999),
        ] {
            assert_eq!(Row::from_item(&row.new_item()), Some(row));
        }
    }
}
