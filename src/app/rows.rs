//! What each outline row stands for, and the item objects that represent
//! rows to `NSOutlineView`.

use libc::pid_t;
use monirust::containers::{ContainerId, StackId};
use monirust::monitor::{GroupId, ProjectId};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSNumber;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    /// The apps of which macOS only runs widgets or other extensions.
    Extensions,
    /// An app, macOS or a program: at the top level, or inside
    /// [`Row::Extensions`].
    Group(GroupId),
    /// A repository inside an app's group.
    Project(ProjectId),
    /// A process that others of its project are folded in. It is a row apart
    /// from [`Row::Process`], so one that starts or stops holding others is
    /// replaced and the outline never has to change its mind about whether a
    /// row opens.
    Holder(pid_t),
    Process(pid_t),
    /// A Compose project inside OrbStack's group.
    Stack(StackId),
    /// A container, inside its project or directly in OrbStack's group. It is
    /// not a process, so it has no pid.
    Container(ContainerId),
    /// What OrbStack's virtual machine uses beyond the containers, in the
    /// group given. It takes the place of the machine's process.
    Machine(GroupId),
}

/// Sets group codes apart from pids, which stay below 2^31.
const GROUP_TAG: i64 = 1 << 40;
/// Sets project codes apart from both.
const PROJECT_TAG: i64 = 1 << 41;
const HOLDER_TAG: i64 = 1 << 42;
const STACK_TAG: i64 = 1 << 43;
const CONTAINER_TAG: i64 = 1 << 44;
const MACHINE_TAG: i64 = 1 << 45;
const EXTENSIONS_CODE: i64 = 1 << 46;

impl Row {
    fn code(self) -> i64 {
        match self {
            Row::Extensions => EXTENSIONS_CODE,
            Row::Group(id) => GROUP_TAG | id as i64,
            Row::Project(id) => PROJECT_TAG | id as i64,
            Row::Holder(pid) => HOLDER_TAG | i64::from(pid),
            Row::Process(pid) => i64::from(pid),
            Row::Stack(id) => STACK_TAG | id as i64,
            Row::Container(id) => CONTAINER_TAG | id as i64,
            Row::Machine(id) => MACHINE_TAG | id as i64,
        }
    }

    pub fn from_item(item: &AnyObject) -> Option<Row> {
        let code = item.downcast_ref::<NSNumber>()?.as_i64();
        Some(if code == EXTENSIONS_CODE {
            Row::Extensions
        } else if code & GROUP_TAG != 0 {
            Row::Group((code & !GROUP_TAG) as GroupId)
        } else if code & PROJECT_TAG != 0 {
            Row::Project((code & !PROJECT_TAG) as ProjectId)
        } else if code & HOLDER_TAG != 0 {
            Row::Holder((code & !HOLDER_TAG) as pid_t)
        } else if code & STACK_TAG != 0 {
            Row::Stack((code & !STACK_TAG) as StackId)
        } else if code & CONTAINER_TAG != 0 {
            Row::Container((code & !CONTAINER_TAG) as ContainerId)
        } else if code & MACHINE_TAG != 0 {
            Row::Machine((code & !MACHINE_TAG) as GroupId)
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
        !matches!(self, Row::Process(_) | Row::Container(_) | Row::Machine(_))
    }

    /// How deep the row can be; one of a level is never inside another.
    pub fn level(self) -> usize {
        match self {
            Row::Extensions => 0,
            Row::Group(_) => 1,
            Row::Project(_) | Row::Stack(_) => 2,
            Row::Holder(_) => 3,
            Row::Process(_) | Row::Container(_) | Row::Machine(_) => 4,
        }
    }

    /// The process the row stands for, whatever it holds.
    pub fn pid(self) -> Option<pid_t> {
        match self {
            Row::Holder(pid) | Row::Process(pid) => Some(pid),
            Row::Extensions
            | Row::Group(_)
            | Row::Project(_)
            | Row::Stack(_)
            | Row::Container(_)
            | Row::Machine(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_survive_the_round_trip() {
        for row in [
            Row::Extensions,
            Row::Group(1),
            Row::Group(70_000),
            Row::Project(1),
            Row::Project(70_000),
            Row::Holder(1),
            Row::Holder(99_999),
            Row::Process(1),
            Row::Process(99_999),
            Row::Stack(1),
            Row::Stack(70_000),
            Row::Container(1),
            Row::Container(70_000),
            Row::Machine(1),
            Row::Machine(70_000),
        ] {
            assert_eq!(Row::from_item(&row.new_item()), Some(row));
        }
    }

    #[test]
    fn rows_with_the_same_number_are_told_apart() {
        let rows = [
            Row::Extensions,
            Row::Group(7),
            Row::Project(7),
            Row::Holder(7),
            Row::Process(7),
            Row::Stack(7),
            Row::Container(7),
            Row::Machine(7),
        ];
        let codes: std::collections::HashSet<i64> = rows.iter().map(|row| row.code()).collect();
        assert_eq!(codes.len(), rows.len());
    }
}
