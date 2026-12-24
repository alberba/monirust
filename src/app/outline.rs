//! Keeps the rows of the outline view in line with the wanted ones, without
//! reloading, so the selection, the open rows and the scroll position stay.
//!
//! The table's contents come from a [`Host`]: the controller, or the test in
//! `tests/outline.rs`, which drives a real outline view through random steps.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use monirust::diff::{Differ, Op};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSOutlineView, NSTableViewAnimationOptions};
use objc2_foundation::{NSIndexSet, NSInteger, NSNotification, NSNumber, ns_string};

use super::rows::Row;

/// The rows as the outline currently shows them.
#[derive(Default)]
pub struct Tree {
    pub root: Vec<Row>,
    /// For each row whose children the outline has asked for. Only of rows in
    /// the table, which the test checks.
    pub children: HashMap<Row, Vec<Row>>,
    items: HashMap<Row, Retained<NSNumber>>,
    /// Rows the search opened, to close again when it changes.
    auto_expanded: Vec<Row>,
    /// Rows the user has closed since the search last changed.
    closed: HashSet<Row>,
    /// Rows that are open, or were when they left the table: they open again
    /// if they come back. Kept here because the outline forgets a row it
    /// removes and says that one inside a closed row is not open.
    open: HashSet<Row>,
    // Buffers reused on every refresh.
    wanted: Vec<Row>,
    ops: Vec<Op<Row>>,
    differ: Differ<Row>,
}

impl Tree {
    fn item(&mut self, row: Row) -> Retained<NSNumber> {
        self.items
            .entry(row)
            .or_insert_with(|| row.new_item())
            .clone()
    }

    /// Whether `row` is in the table, in sight or not.
    fn has(&self, row: Row) -> bool {
        self.root.contains(&row) || self.children.values().any(|rows| rows.contains(&row))
    }

    /// Whether `row`, one of the top level, is in the table and open.
    pub fn shows_open(&self, row: Row) -> bool {
        self.root.contains(&row) && self.open.contains(&row)
    }

    /// Whether the user has `row` open, also while a search hides it.
    pub fn is_open(&self, row: Row) -> bool {
        self.open.contains(&row)
    }

    /// Forgets the rows that no longer stand for anything.
    pub fn prune(&mut self, exists: impl Fn(Row) -> bool) {
        self.open.retain(|&row| exists(row));
        self.closed.retain(|&row| exists(row));
        self.items.retain(|&row, _| exists(row));
    }
}

/// Where the rows come from. No borrow of [`Host::tree`] is held while the
/// outline view works, as it calls back into its data source.
pub trait Host {
    fn outline(&self) -> &NSOutlineView;
    fn tree(&self) -> &RefCell<Tree>;
    /// Fills `out` with the rows to show under `parent`, or at the top level.
    fn wanted(&self, parent: Option<Row>, out: &mut Vec<Row>);
    /// The rows that `row`, or its process, is now inside, nearest first and
    /// without its app; none if the table does not show it.
    fn holders(&self, row: Row) -> Vec<Row>;
    /// Whether a search shows `row` only for some of what it holds.
    fn partly(&self, row: Row) -> bool;
}

/// Data source: how many rows are under `item`, or at the top level.
pub fn number_of_children(host: &impl Host, item: Option<&AnyObject>) -> usize {
    let Some(parent) = item.and_then(Row::from_item) else {
        return host.tree().borrow().root.len();
    };
    if !parent.opens() {
        return 0;
    }
    let mut tree = host.tree().borrow_mut();
    // The outline asks when it loads a row's children; from then on
    // refreshes keep this list in step with it.
    tree.children
        .entry(parent)
        .or_insert_with(|| {
            let mut rows = Vec::new();
            host.wanted(Some(parent), &mut rows);
            rows
        })
        .len()
}

/// Data source: the row at `index` under `item`, or at the top level.
pub fn child(host: &impl Host, index: usize, item: Option<&AnyObject>) -> Retained<NSNumber> {
    let mut tree = host.tree().borrow_mut();
    let rows = match item.and_then(Row::from_item) {
        None => Some(&tree.root),
        Some(parent) => tree.children.get(&parent),
    };
    let row = rows.and_then(|rows| rows.get(index)).copied();
    // Only missing if the outline and the lists disagree, which `sync`
    // prevents; a placeholder beats a crash.
    tree.item(row.unwrap_or(Row::Process(0)))
}

/// Brings the outline in line with the wanted rows; returns how many steps it
/// took.
///
/// Each step is applied to our copy of the row lists right before the outline
/// view applies it, so whenever the outline calls back into the data source
/// the two agree.
pub fn sync(host: &impl Host) -> usize {
    let outline = host.outline();
    let selected = selected_row(outline).map(|row| (row, parents(host, row)));
    let clip = outline
        .enclosingScrollView()
        .map(|scroll| scroll.contentView());
    let scrolled = clip.as_ref().map(|clip| clip.bounds());
    let mut steps = Steps::default();

    // Nothing is ever in two places at once: AppKit does not promise that an
    // item may have two parents, even for a moment. So an app that opens leaves
    // the row of extensions before it goes to the top level.
    let extensions = Row::Extensions;
    if host.tree().borrow().children.contains_key(&extensions) {
        sync_children(host, Some(extensions), true, &mut steps);
    }
    sync_children(host, None, false, &mut steps);

    // Children the outline has loaded, in two passes: all removals first, for
    // a process that moves to another parent (a reused pid, an `exec`, a
    // change of folder, a parent that exits).
    // The outermost rows go first: removing a row unloads what is inside.
    let mut loaded: Vec<Row> = host.tree().borrow().children.keys().copied().collect();
    loaded.sort_by_key(|row| row.level());
    for removals_only in [true, false] {
        for &parent in &loaded {
            if host.tree().borrow().children.contains_key(&parent) {
                sync_children(host, Some(parent), removals_only, &mut steps);
            }
        }
    }
    if steps.taken > 0 {
        outline.endUpdates();
    }
    steps.reopen.sort_by_key(|row| row.level());
    for row in steps.reopen {
        set_open(host, row, true);
    }
    // An app that closes during a search can bring the row of extensions: what
    // the search finds stays in sight.
    if steps.extensions {
        expand_match(host, Row::Extensions);
    }
    if let Some((row, before)) = selected
        && selected_row(outline).is_none()
    {
        reselect(host, row, &before);
    }
    // An open row that is replaced is closed for a moment. Near the bottom,
    // that leaves the table too short to stay where it was.
    if let Some((clip, before)) = clip.zip(scrolled)
        && clip.bounds().origin != before.origin
    {
        clip.scrollToPoint(clip.constrainBoundsRect(before).origin);
        if let Some(scroll) = outline.enclosingScrollView() {
            scroll.reflectScrolledClipView(&clip);
        }
    }
    steps.taken
}

#[derive(Default)]
struct Steps {
    taken: usize,
    /// Rows that came back and were open when they left.
    reopen: Vec<Row>,
    /// Whether [`Row::Extensions`] has come.
    extensions: bool,
}

/// Turns the rows shown under `parent`, or at the top level, into the wanted
/// ones, or only removes those not wanted.
fn sync_children(host: &impl Host, parent: Option<Row>, removals_only: bool, steps: &mut Steps) {
    let outline = host.outline();
    let (count, parent_item) = {
        let mut guard = host.tree().borrow_mut();
        let tree = &mut *guard;
        host.wanted(parent, &mut tree.wanted);
        let shown = match parent {
            None => &tree.root,
            Some(parent) => &tree.children[&parent],
        };
        tree.differ.diff(shown, &tree.wanted, &mut tree.ops);
        if removals_only {
            tree.ops.retain(|op| matches!(op, Op::Remove(_)));
        }
        (tree.ops.len(), parent.map(|parent| tree.item(parent)))
    };
    for index in 0..count {
        let op = host.tree().borrow().ops[index];
        if let Op::Remove(at) = op {
            let row = {
                let tree = host.tree().borrow();
                parent.map_or(&tree.root, |parent| &tree.children[&parent])[at]
            };
            forget_children(host, row);
        }
        {
            let mut guard = host.tree().borrow_mut();
            let tree = &mut *guard;
            if let Op::Insert(_, row) = op {
                debug_assert!(!tree.has(row), "{row:?}");
                steps.extensions |= row == Row::Extensions;
                if tree.open.contains(&row) {
                    steps.reopen.push(row);
                }
            }
            match parent {
                None => op.apply(&mut tree.root),
                Some(parent) => {
                    if let Some(shown) = tree.children.get_mut(&parent) {
                        op.apply(shown);
                    }
                }
            }
        }
        if steps.taken == 0 {
            outline.beginUpdates();
        }
        let parent_item = parent_item.as_ref().map(|item| {
            let item: &AnyObject = item;
            item
        });
        apply(outline, op, parent_item);
        steps.taken += 1;
    }
}

fn apply(outline: &NSOutlineView, op: Op<Row>, parent: Option<&AnyObject>) {
    let none = NSTableViewAnimationOptions::EffectNone;
    // SAFETY: `parent` is a row of this outline (or nil for the root) and
    // the indexes follow the lists the data source reports.
    unsafe {
        match op {
            Op::Remove(index) => outline.removeItemsAtIndexes_inParent_withAnimation(
                &NSIndexSet::indexSetWithIndex(index),
                parent,
                none,
            ),
            Op::Insert(index, _) => outline.insertItemsAtIndexes_inParent_withAnimation(
                &NSIndexSet::indexSetWithIndex(index),
                parent,
                none,
            ),
            Op::Move { from, to } => outline.moveItemAtIndex_inParent_toIndex_inParent(
                from as NSInteger,
                parent,
                to as NSInteger,
                parent,
            ),
        }
    }
}

/// The outline unloads the children of a row it removes, and of those inside.
fn forget_children(host: &impl Host, row: Row) {
    for inside in loaded_children(host, row) {
        forget_children(host, inside);
    }
    host.tree().borrow_mut().children.remove(&row);
}

/// Rows under `parent` that open, if the outline has loaded them.
fn loaded_children(host: &impl Host, parent: Row) -> Vec<Row> {
    let tree = host.tree().borrow();
    let rows = tree.children.get(&parent).into_iter().flatten();
    rows.copied().filter(|row| row.opens()).collect()
}

/// The row an expansion notification of the outline is about.
pub fn row_of(notification: &NSNotification) -> Option<Row> {
    let item = notification
        .userInfo()?
        .objectForKey(ns_string!("NSObject"))?;
    Row::from_item(&item)
}

/// Called once the outline has opened `row`, whoever asked for it.
pub fn did_expand(host: &impl Host, row: Row) {
    {
        let mut tree = host.tree().borrow_mut();
        tree.open.insert(row);
        tree.closed.remove(&row);
    }
    // Rows inside that came back while it was closed.
    for inside in loaded_children(host, row) {
        if host.tree().borrow().open.contains(&inside) {
            set_open(host, inside, true);
        }
    }
}

/// Called once the outline has closed `row`, whoever asked for it. It says so
/// too of the rows it removes and of those inside a row that closes, which
/// are to open again with it.
pub fn did_collapse(host: &impl Host, row: Row) {
    let item = host.tree().borrow_mut().item(row);
    // SAFETY: the outline only compares the items with its own.
    let in_sight = unsafe {
        let parent = host.outline().parentForItem(Some(&item));
        parent.is_none_or(|parent| host.outline().isItemExpanded(Some(&parent)))
    };
    let mut tree = host.tree().borrow_mut();
    if in_sight && tree.has(row) {
        tree.open.remove(&row);
        tree.closed.insert(row);
        tree.auto_expanded.retain(|&other| other != row);
    }
}

/// While searching, opens the rows shown only for some of what they hold, so
/// the matches are visible; first closes those the last search opened. If that
/// leaves the selected row inside a closed one, this is selected in its place.
pub fn expand_matches(host: &impl Host) {
    let selected = selected_row(host.outline()).map(|row| (row, ancestors(host, row)));
    let mut previous = std::mem::take(&mut host.tree().borrow_mut().auto_expanded);
    // An app opened by the search may have moved into a row opened later.
    previous.sort_by_key(|row| row.level());
    for row in previous.into_iter().rev() {
        let shown = {
            let mut tree = host.tree().borrow_mut();
            tree.open.remove(&row);
            tree.has(row)
        };
        if shown {
            set_open(host, row, false);
        }
    }
    host.tree().borrow_mut().closed.clear();
    let groups = host.tree().borrow().root.clone();
    for group in groups {
        expand_match(host, group);
    }
    // The outline drops the selection with the row that closes.
    if let Some((row, ancestors)) = selected
        && selected_row(host.outline()).is_none()
    {
        let mut nearest = [row].into_iter().chain(ancestors);
        nearest.any(|row| select_row(host, row));
    }
}

/// Opens `row` if the search shows it only for some of what it holds, and
/// then the same inside it. A row the user had open stays theirs, and so does
/// one they closed.
fn expand_match(host: &impl Host, row: Row) {
    if !host.partly(row) || host.tree().borrow().closed.contains(&row) {
        return;
    }
    if !host.tree().borrow().open.contains(&row) {
        host.tree().borrow_mut().auto_expanded.push(row);
        set_open(host, row, true);
    }
    for inside in loaded_children(host, row) {
        expand_match(host, inside);
    }
}

fn is_expanded(host: &impl Host, row: Row) -> bool {
    let item = host.tree().borrow_mut().item(row);
    // SAFETY: the outline only compares the item with its own.
    unsafe { host.outline().isItemExpanded(Some(&item)) }
}

/// Opens or closes `row`, which must be in the table. The outline does
/// nothing if it is inside a closed row; [`did_expand`] does it later.
fn set_open(host: &impl Host, row: Row, open: bool) {
    let item = host.tree().borrow_mut().item(row);
    // SAFETY: the item is a row of this outline.
    unsafe {
        if open {
            host.outline().expandItem(Some(&item));
        } else {
            host.outline().collapseItem(Some(&item));
        }
    }
}

pub fn selected_row(outline: &NSOutlineView) -> Option<Row> {
    let row = outline.selectedRow();
    if row < 0 {
        return None;
    }
    Row::from_item(&*outline.itemAtRow(row)?)
}

/// Selects `row` if the outline shows it; returns whether it does.
fn select_row(host: &impl Host, row: Row) -> bool {
    let outline = host.outline();
    let item = host.tree().borrow_mut().item(row);
    // SAFETY: the outline only compares the item with its own.
    let index = unsafe { outline.rowForItem(Some(&item)) };
    if index >= 0 {
        let indexes = NSIndexSet::indexSetWithIndex(index as usize);
        outline.selectRowIndexes_byExtendingSelection(&indexes, false);
    }
    index >= 0
}

/// Selects the `row` of an app and scrolls to it, opening the row it is
/// inside, if any. Returns whether the table shows it.
pub fn reveal(host: &impl Host, row: Row) -> bool {
    for holder in host.holders(row).into_iter().rev() {
        if !is_expanded(host, holder) {
            set_open(host, holder, true);
        }
    }
    let shown = select_row(host, row);
    if shown {
        let outline = host.outline();
        outline.scrollRowToVisible(outline.selectedRow());
    }
    shown
}

/// Selects the process of `row` again: replacing a row or moving it to
/// another parent is a removal and an insertion, which drops the selection.
fn reselect(host: &impl Host, row: Row, before: &[Row]) {
    let selected = match row.pid() {
        // It may have started or stopped holding others.
        Some(pid) => select_row(host, Row::Holder(pid)) || select_row(host, Row::Process(pid)),
        None => select_row(host, row),
    };
    if selected {
        return;
    }
    // It moved into a closed row, which stands for it. That row is not
    // opened, as the user did not ask for it. One that did not move was
    // hidden by a search or an option, and is no longer selected.
    let now = host.holders(row);
    if now != before {
        now.into_iter().any(|holder| select_row(host, holder));
    }
}

/// The rows the outline shows `row` inside, nearest first, without its app.
fn parents(host: &impl Host, row: Row) -> Vec<Row> {
    let mut rows = ancestors(host, row);
    rows.retain(|row| !matches!(row, Row::Group(_)));
    rows
}

/// The rows the outline shows `row` inside, nearest first.
fn ancestors(host: &impl Host, row: Row) -> Vec<Row> {
    let mut item = host.tree().borrow_mut().item(row);
    let mut rows = Vec::new();
    // SAFETY: the item is a row of this outline.
    while let Some(parent) = unsafe { host.outline().parentForItem(Some(&item)) } {
        let Some(row) = Row::from_item(&parent) else {
            break;
        };
        rows.push(row);
        item = host.tree().borrow_mut().item(row);
    }
    rows
}

/// The selected and open rows, which must survive a view switch.
#[derive(Clone)]
pub struct Saved {
    selected: Option<Row>,
    /// In the order of the table, so a row comes before those inside it.
    expanded: Vec<Row>,
}

/// Remembers what is selected and open before the columns and order change.
pub fn capture(host: &impl Host) -> Saved {
    let outline = host.outline();
    let expanded = (0..outline.numberOfRows())
        .filter_map(|row| Row::from_item(&*outline.itemAtRow(row)?))
        .filter(|&row| row.opens() && is_expanded(host, row))
        .collect();
    Saved {
        selected: selected_row(outline),
        expanded,
    }
}

/// Puts back what [`capture`] remembered.
pub fn restore(host: &impl Host, saved: &Saved) {
    for &row in &saved.expanded {
        let item = host.tree().borrow_mut().item(row);
        // SAFETY: the outline only compares the item with its own.
        let shown = unsafe { host.outline().rowForItem(Some(&item)) } >= 0;
        if shown && !is_expanded(host, row) {
            set_open(host, row, true);
        }
    }
    if let Some(row) = saved.selected {
        select_row(host, row);
    }
}
