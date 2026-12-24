//! Drives a real outline view through random steps and compares it with what
//! it should show after each one: rows, open rows, selection and scroll.
//!
//! AppKit only works on the main thread, which the usual test harness does not
//! give, so this is a plain program. Its window never appears.

#[path = "../src/app/outline.rs"]
#[allow(dead_code)]
mod outline;
#[path = "../src/app/rows.rs"]
#[allow(dead_code, unused_imports)]
mod rows;

use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;

use libc::pid_t;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSControlTextEditingDelegate,
    NSOutlineView, NSOutlineViewDataSource, NSOutlineViewDelegate, NSScrollView, NSTableColumn,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSInteger, NSNotification, NSNumber, NSPoint, NSRect, NSSize, ns_string,
};

use outline::{Host, Tree};
use rows::Row;

/// The group whose processes stand for containers, as OrbStack's do.
const CONTAINERS: u64 = 3;
/// The process that runs them, which is not in the model's list.
const MACHINE: pid_t = 1;

/// A process of the model, or a container in the group [`CONTAINERS`]. Its
/// place in the list is its place in the table.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Process {
    pid: pid_t,
    group: u64,
    project: Option<u64>,
    /// Always a process of the same project that has no holder.
    holder: Option<pid_t>,
}

#[derive(Debug, Clone, Default)]
struct Model {
    processes: Vec<Process>,
    /// The groups in the row of the apps with only extensions running.
    extensions: Vec<u64>,
    /// Group left out, as by a search.
    hidden: Option<u64>,
    /// The only process a search finds.
    found: Option<pid_t>,
    /// Whether there is a group [`CONTAINERS`] at all times.
    machine: bool,
    /// Whether the containers are known; if not, only the process that runs
    /// them is shown.
    live: bool,
}

impl Model {
    fn process(&self, pid: pid_t) -> Option<&Process> {
        self.processes.iter().find(|process| process.pid == pid)
    }

    fn holds(&self, pid: pid_t) -> bool {
        self.processes.iter().any(|other| other.holder == Some(pid))
    }

    /// The row at the top level that is or has `group`.
    fn top_row(&self, group: u64) -> Row {
        if self.extensions.contains(&group) {
            Row::Extensions
        } else {
            Row::Group(group)
        }
    }

    fn row(&self, process: &Process) -> Row {
        if process.group == CONTAINERS {
            Row::Container(process.pid as u64)
        } else if self.holds(process.pid) {
            Row::Holder(process.pid)
        } else {
            Row::Process(process.pid)
        }
    }

    fn rows(&self, parent: Option<Row>) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let found = self.found.and_then(|pid| self.process(pid));
        for process in &self.processes {
            if process.group == CONTAINERS && !self.live {
                continue;
            }
            let holds = |found: &Process| {
                // A container holds no other.
                found.holder == Some(process.pid) && found.group != CONTAINERS
            };
            if found.is_some_and(|found| found != process && !holds(found)) {
                continue;
            }
            let project = project_row(process);
            let row = match parent {
                None if self.hidden != Some(process.group) => self.top_row(process.group),
                Some(Row::Extensions)
                    if self.hidden != Some(process.group)
                        && self.extensions.contains(&process.group) =>
                {
                    Row::Group(process.group)
                }
                Some(Row::Group(id)) if process.group == id => {
                    project.unwrap_or_else(|| self.row(process))
                }
                Some(Row::Project(_)) if project == parent && process.holder.is_none() => {
                    self.row(process)
                }
                Some(Row::Stack(_)) if project == parent => self.row(process),
                Some(Row::Holder(pid)) if process.holder == Some(pid) => self.row(process),
                _ => continue,
            };
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
        // Projects first, as in the table.
        rows.sort_by_key(|row| !matches!(row, Row::Project(_) | Row::Stack(_)));
        let machine = match parent {
            _ if !self.machine || found.is_some() || self.hidden == Some(CONTAINERS) => None,
            None => Some(Row::Group(CONTAINERS)),
            Some(Row::Group(CONTAINERS)) if self.live => Some(Row::Machine(CONTAINERS)),
            Some(Row::Group(CONTAINERS)) => Some(Row::Process(MACHINE)),
            _ => None,
        };
        rows.extend(machine.filter(|row| !rows.contains(row)));
        rows
    }

    /// The rows in sight when those of `open` are open.
    fn in_sight(&self, open: &HashSet<Row>) -> Vec<Row> {
        fn add(model: &Model, open: &HashSet<Row>, parent: Option<Row>, out: &mut Vec<Row>) {
            for row in model.rows(parent) {
                out.push(row);
                if open.contains(&row) {
                    add(model, open, Some(row), out);
                }
            }
        }
        let mut rows = Vec::new();
        add(self, open, None, &mut rows);
        rows
    }

    fn exists(&self, row: Row) -> bool {
        let always = [
            Row::Extensions,
            Row::Group(CONTAINERS),
            Row::Machine(CONTAINERS),
            Row::Process(MACHINE),
        ];
        always.contains(&row)
            || self.processes.iter().any(|process| match row {
                Row::Group(id) => process.group == id,
                Row::Project(_) | Row::Stack(_) => project_row(process) == Some(row),
                Row::Holder(pid) | Row::Process(pid) => process.pid == pid,
                Row::Container(_) => self.row(process) == row,
                Row::Extensions | Row::Machine(_) => false,
            })
    }

    fn place(&self, row: Row) -> Vec<Row> {
        match row {
            Row::Process(MACHINE) if self.live => return vec![Row::Machine(CONTAINERS)],
            Row::Machine(_) if !self.live => return vec![Row::Process(MACHINE)],
            _ => {}
        }
        if let Row::Group(_) | Row::Project(_) = row {
            let mut processes = self.processes.iter();
            let inside = processes.find(|process| {
                Row::Group(process.group) == row || project_row(process) == Some(row)
            });
            return inside.map_or_else(Vec::new, |process| self.extensions_of(process));
        }
        let process = match row {
            Row::Container(id) if self.live => self.process(id as pid_t),
            _ => row.pid().and_then(|pid| self.process(pid)),
        };
        process
            .filter(|process| self.hidden != Some(process.group))
            .map_or_else(Vec::new, |process| {
                let holder = process.holder.map(Row::Holder);
                let holder = holder.filter(|_| process.group != CONTAINERS);
                let place = holder.into_iter().chain(project_row(process));
                place.chain(self.extensions_of(process)).collect()
            })
    }

    /// The row of the apps with only extensions, if `process` is shown in it.
    fn extensions_of(&self, process: &Process) -> Vec<Row> {
        let inside = self.hidden != Some(process.group) && self.extensions.contains(&process.group);
        inside.then_some(Row::Extensions).into_iter().collect()
    }
}

fn project_row(process: &Process) -> Option<Row> {
    process.project.map(if process.group == CONTAINERS {
        Row::Stack
    } else {
        Row::Project
    })
}

struct Ivars {
    model: RefCell<Model>,
    tree: RefCell<Tree>,
    outline: OnceCell<Retained<NSOutlineView>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `Source` does not
    // implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSOutlineViewDataSource for Source {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(&self, _: &NSOutlineView, item: Option<&AnyObject>) -> NSInteger {
            outline::number_of_children(self, item) as NSInteger
        }

        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            _: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<NSNumber> {
            outline::child(self, index as usize, item)
        }

        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_expandable(&self, _: &NSOutlineView, item: &AnyObject) -> bool {
            Row::from_item(item).is_some_and(Row::opens)
        }
    }

    unsafe impl NSControlTextEditingDelegate for Source {}

    unsafe impl NSOutlineViewDelegate for Source {
        #[unsafe(method(outlineViewItemDidExpand:))]
        fn did_expand(&self, notification: &NSNotification) {
            outline::did_expand(self, outline::row_of(notification).unwrap());
        }

        #[unsafe(method(outlineViewItemDidCollapse:))]
        fn did_collapse(&self, notification: &NSNotification) {
            outline::did_collapse(self, outline::row_of(notification).unwrap());
        }
    }
);

impl Host for Source {
    fn outline(&self) -> &NSOutlineView {
        self.ivars().outline.get().unwrap()
    }

    fn tree(&self) -> &RefCell<Tree> {
        &self.ivars().tree
    }

    fn wanted(&self, parent: Option<Row>, out: &mut Vec<Row>) {
        *out = self.ivars().model.borrow().rows(parent);
    }

    fn partly(&self, row: Row) -> bool {
        let found = self.ivars().model.borrow().found;
        found.is_some_and(|pid| row.pid() != Some(pid) && row != Row::Container(pid as u64))
    }

    fn holders(&self, row: Row) -> Vec<Row> {
        self.ivars().model.borrow().place(row)
    }
}

struct Random(u32);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % limit
    }
}

/// Changes the model as one refresh of a busy Mac could.
fn disturb(model: &mut Model, next_id: &mut pid_t, random: &mut Random) {
    for _ in 0..=random.below(3) {
        let count = model.processes.len();
        let at = random.below(count.max(1));
        match if count > 60 { 2 } else { random.below(10) } {
            // One starts, on its own or from another.
            0 | 1 => {
                *next_id += 1;
                let group = 1 + random.below(3) as u64;
                let mut process = Process {
                    pid: *next_id,
                    group,
                    // A project is of one group.
                    project: (random.below(4) > 0)
                        .then(|| a_project(&model.processes, group, next_id, random)),
                    holder: None,
                };
                if let Some(parent) = model.processes.get(at).copied()
                    && parent.project.is_some()
                    && random.below(2) == 0
                {
                    process = Process {
                        pid: *next_id,
                        holder: parent.holder.or(Some(parent.pid)),
                        ..parent
                    };
                }
                model.processes.insert(random.below(count + 1), process);
            }
            // One exits, and what it held stays without a holder.
            2 if count > 12 => {
                let gone = model.processes.remove(at).pid;
                release(model, gone);
            }
            // One is folded in another, with all it held.
            3 if count > 0 => {
                let (process, into) = (model.processes[at], random.below(count));
                let holder = model.processes[into];
                if process.project.is_some()
                    && holder.project == process.project
                    && holder.holder.is_none()
                    && holder.pid != process.pid
                {
                    for other in &mut model.processes {
                        if other.pid == process.pid || other.holder == Some(process.pid) {
                            other.holder = Some(holder.pid);
                        }
                    }
                }
            }
            // One goes on its own again, or stops holding.
            4 if count > 0 => {
                model.processes[at].holder = None;
                let pid = model.processes[at].pid;
                if random.below(2) == 0 {
                    release(model, pid);
                }
            }
            // One changes project or leaves it, with or without what it held.
            5 if count > 0 => {
                let Process { pid, group, .. } = model.processes[at];
                let project = (random.below(3) > 0)
                    .then(|| a_project(&model.processes, group, next_id, random));
                if project.is_none() || random.below(2) == 0 {
                    release(model, pid);
                }
                model.processes[at].holder = None;
                for other in &mut model.processes {
                    if other.pid == pid || other.holder == Some(pid) {
                        other.project = project;
                    }
                }
            }
            // The figures change the order.
            6 if count > 0 => {
                for _ in 0..random.below(6) {
                    model
                        .processes
                        .swap(random.below(count), random.below(count));
                }
            }
            // An app opens, or closes and leaves its extensions.
            9 => {
                let group = 1 + random.below(2) as u64;
                match model.extensions.iter().position(|&other| other == group) {
                    Some(index) => {
                        model.extensions.remove(index);
                    }
                    None => model.extensions.push(group),
                }
            }
            // The engine answers, or stops answering.
            8 => model.live = random.below(3) > 0,
            7 => model.hidden = (random.below(3) == 0).then(|| 1 + random.below(3) as u64),
            _ => {}
        }
    }
}

/// A project of `group`, now and then a new one. As in the monitor, the id of
/// one that is gone is never used again.
fn a_project(processes: &[Process], group: u64, next_id: &mut pid_t, random: &mut Random) -> u64 {
    let of_group = processes.iter().filter(|process| process.group == group);
    let projects: Vec<u64> = of_group.filter_map(|process| process.project).collect();
    if projects.is_empty() || random.below(10) == 0 {
        *next_id += 1;
        *next_id as u64
    } else {
        projects[random.below(projects.len())]
    }
}

fn release(model: &mut Model, holder: pid_t) {
    for process in &mut model.processes {
        if process.holder == Some(holder) {
            process.holder = None;
        }
    }
}

const ROW_HEIGHT: f64 = 20.0;
/// Of each walk; about a second.
const STEPS: usize = 500;

fn walk(source: &Source, scroll: &NSScrollView, seed: u32, steps: usize) {
    let view = source.outline();
    let mut random = Random(seed);
    source.ivars().model.borrow_mut().machine = true;
    outline::sync(source);
    let mut next_id = 100;
    // What the user has open, whether or not it is in the table now.
    let mut open: HashSet<Row> = HashSet::new();
    for step in 0..steps {
        let context = format!("seed {seed:#x}, step {step}");
        // The user opens or closes a row, selects one and scrolls.
        let shown = source.ivars().model.borrow().in_sight(&open);
        let item = |index: usize| view.itemAtRow(index as NSInteger).unwrap();
        let at = random.below(shown.len().max(1));
        if let Some(&row) = shown.get(at)
            && row.opens()
        {
            // SAFETY: the item is a row of this outline.
            unsafe {
                if !open.insert(row) && random.below(3) == 0 {
                    open.remove(&row);
                    view.collapseItem(Some(&item(at)));
                } else {
                    view.expandItem(Some(&item(at)));
                }
            }
        }
        let shown = source.ivars().model.borrow().in_sight(&open);
        assert_eq!(rows_of(view), shown, "{context}: after opening or closing");
        let selected = (!shown.is_empty()).then(|| {
            let index = random.below(shown.len());
            view.selectRowIndexes_byExtendingSelection(
                &objc2_foundation::NSIndexSet::indexSetWithIndex(index),
                false,
            );
            shown[index]
        });
        let clip = scroll.contentView();
        let bottom = || (view.frame().size.height - clip.bounds().size.height).max(0.0);
        clip.scrollToPoint(NSPoint::new(
            0.0,
            (random.below(20) as f64 * 7.0).min(bottom()),
        ));
        scroll.reflectScrolledClipView(&clip);
        let scrolled = clip.bounds().origin.y;
        let before = selected.map(|row| source.holders(row));

        disturb(
            &mut source.ivars().model.borrow_mut(),
            &mut next_id,
            &mut random,
        );
        outline::sync(source);
        let model = source.ivars().model.borrow().clone();
        source.tree().borrow_mut().prune(|row| model.exists(row));
        open.retain(|&row| model.exists(row));

        let shown = model.in_sight(&open);
        assert_eq!(rows_of(view), shown, "{context}: {model:?}, open {open:?}");
        for (index, row) in shown.iter().enumerate() {
            // SAFETY: the item is a row of this outline.
            unsafe {
                assert_eq!(
                    view.isExpandable(Some(&item(index))),
                    row.opens(),
                    "{context}"
                );
                assert_eq!(
                    view.isItemExpanded(Some(&item(index))),
                    open.contains(row),
                    "{context}: {row:?}"
                );
            }
        }

        // The selected process stays selected, or the row it moved into.
        let wanted = selected.and_then(|row| {
            let same = |shown: &&Row| match row.pid() {
                Some(pid) => shown.pid() == Some(pid),
                None => **shown == row,
            };
            let now = model.place(row);
            let into = || {
                (Some(&now) != before.as_ref())
                    .then(|| now.iter().find(|row| shown.contains(row)))
                    .flatten()
            };
            shown.iter().find(same).or_else(into).copied()
        });
        assert_eq!(
            outline::selected_row(view),
            wanted,
            "{context}: {selected:?} was selected, {model:?}"
        );
        check_loaded(source, &context);
        let scrolled = scrolled.min(bottom());
        assert_eq!(clip.bounds().origin.y, scrolled, "{context}: scroll");

        if step % 10 == 0 && !model.processes.is_empty() {
            let found = model.processes[random.below(model.processes.len())];
            if found.group == CONTAINERS && !model.live {
                continue;
            }
            search(source, &found, &shown, &context);
        }
    }
}

/// Searches for a process, which opens all that holds it, and clears the
/// search, which leaves the table as it was.
fn search(source: &Source, found: &Process, before: &[Row], context: &str) {
    let view = source.outline();
    let set = |hidden, only| {
        let mut model = source.ivars().model.borrow_mut();
        model.found = only;
        std::mem::replace(&mut model.hidden, hidden)
    };
    let hidden = set(None, Some(found.pid));
    outline::sync(source);
    let itself = |row: Row| row.pid() == Some(found.pid) || row == Row::Container(found.pid as u64);
    outline::expand_matches(source);
    let mut wanted = vec![source.ivars().model.borrow().top_row(found.group)];
    if wanted[0] == Row::Extensions {
        wanted.push(Row::Group(found.group));
    }
    wanted.extend(project_row(found));
    wanted.extend(
        found
            .holder
            .filter(|_| found.group != CONTAINERS)
            .map(Row::Holder),
    );
    let rows = rows_of(view);
    assert_eq!(rows[..rows.len() - 1], wanted, "{context}: search");
    assert!(itself(rows[rows.len() - 1]), "{context}: search");
    // What is selected in the results stays so, or the row that closes over it.
    let index = objc2_foundation::NSIndexSet::indexSetWithIndex(rows.len() - 1);
    view.selectRowIndexes_byExtendingSelection(&index, false);
    set(hidden, None);
    outline::sync(source);
    outline::expand_matches(source);
    assert_eq!(rows_of(view), before, "{context}: after the search");
    let mut nearest = rows.iter().rev().copied();
    assert_eq!(
        outline::selected_row(view),
        // One that is hidden again did not go into a row.
        nearest.find(|row| before.contains(row) && hidden != Some(found.group)),
        "{context}: selected after the search"
    );
}

fn rows_of(view: &NSOutlineView) -> Vec<Row> {
    (0..view.numberOfRows())
        .map(|row| Row::from_item(&view.itemAtRow(row).unwrap()).unwrap())
        .collect()
}

/// An empty table in a window that never appears.
fn new_table(
    mtm: MainThreadMarker,
) -> (Retained<Source>, Retained<NSScrollView>, Retained<NSWindow>) {
    let source = Source::alloc(mtm).set_ivars(Ivars {
        model: RefCell::default(),
        tree: RefCell::default(),
        outline: OnceCell::new(),
    });
    // SAFETY: NSObject's `init` has this signature.
    let source: Retained<Source> = unsafe { msg_send![super(source), init] };
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(300.0, 130.0));
    // SAFETY: it is not released when closed, as it is never closed.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            true,
        )
    };
    // SAFETY: `window` keeps it alive.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = NSOutlineView::initWithFrame(NSOutlineView::alloc(mtm), frame);
    let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("name"));
    view.addTableColumn(&column);
    view.setHeaderView(None);
    view.setRowHeight(ROW_HEIGHT);
    view.setIntercellSpacing(NSSize::new(0.0, 0.0));
    // SAFETY: the column belongs to this outline, and `source`
    // outlives its use.
    unsafe {
        view.setOutlineTableColumn(Some(&column));
        view.setDataSource(Some(ProtocolObject::from_ref(&*source)));
        view.setDelegate(Some(ProtocolObject::from_ref(&*source)));
    }
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    scroll.setDocumentView(Some(&view));
    window.setContentView(Some(&scroll));
    source.ivars().outline.set(view).unwrap();
    (source, scroll, window)
}

/// Selects `row`, applies `change` as a refresh would and checks what is in
/// sight, open and selected.
fn refresh(source: &Source, row: Row, change: impl Fn(&mut Model), wanted: &[Row], selected: Row) {
    let view = source.outline();
    let index = rows_of(view)
        .iter()
        .position(|&shown| shown == row)
        .unwrap();
    let index = objc2_foundation::NSIndexSet::indexSetWithIndex(index);
    view.selectRowIndexes_byExtendingSelection(&index, false);
    change(&mut source.ivars().model.borrow_mut());
    outline::sync(source);
    assert_eq!(rows_of(view), wanted);
    assert_eq!(outline::selected_row(view), Some(selected));
    check_loaded(source, "a move");
}

fn set_open(source: &Source, row: Row, open: bool) {
    let view = source.outline();
    let index = rows_of(view)
        .iter()
        .position(|&shown| shown == row)
        .unwrap();
    let item = view.itemAtRow(index as NSInteger);
    // SAFETY: the item is a row of this outline.
    unsafe {
        if open {
            view.expandItem(item.as_deref());
        } else {
            view.collapseItem(item.as_deref());
        }
    }
}

/// Nothing is kept of the rows inside one that is gone.
fn check_loaded(source: &Source, context: &str) {
    let tree = source.tree().borrow();
    for row in tree.children.keys() {
        let mut shown = tree.root.iter().chain(tree.children.values().flatten());
        assert!(
            shown.any(|other| other == row),
            "{context}: {row:?} is gone"
        );
    }
}

fn process(pid: pid_t, project: u64, holder: Option<pid_t>) -> Process {
    Process {
        pid,
        group: 1,
        project: Some(project),
        holder,
    }
}

/// A selected process that moves into a closed row leaves that one selected,
/// still closed.
fn moves_into_closed_rows(mtm: MainThreadMarker) {
    let (source, _scroll, _window) = new_table(mtm);
    source.ivars().model.borrow_mut().processes = vec![
        process(11, 1, None),
        process(12, 1, Some(11)),
        process(20, 2, None),
        process(10, 1, None),
    ];
    outline::sync(&*source);
    let (group, one, two) = (Row::Group(1), Row::Project(1), Row::Project(2));
    set_open(&source, group, true);
    set_open(&source, one, true);
    let holder = Row::Holder(11);
    let fold = |model: &mut Model| model.processes[3].holder = Some(11);
    refresh(
        &source,
        Row::Process(10),
        fold,
        &[group, one, holder, two],
        holder,
    );
    let leave = |model: &mut Model| model.processes[3] = process(10, 1, None);
    let shown = [group, one, holder, Row::Process(10), two];
    refresh(&source, holder, leave, &shown, holder);
    let change = |model: &mut Model| model.processes[3] = process(10, 2, None);
    refresh(
        &source,
        Row::Process(10),
        change,
        &[group, one, holder, two],
        two,
    );
}

/// An app closes and leaves its extensions, and opens again: its row goes into
/// the row of such apps and back, with what is open in it.
fn apps_move_with_their_extensions(mtm: MainThreadMarker) {
    let (source, _scroll, _window) = new_table(mtm);
    let of = |pid, group| Process {
        pid,
        group,
        project: None,
        holder: None,
    };
    {
        let mut model = source.ivars().model.borrow_mut();
        model.processes = vec![of(10, 1), of(20, 2)];
        model.extensions = vec![2];
    }
    outline::sync(&*source);
    let (all, app, other) = (Row::Extensions, Row::Group(1), Row::Group(2));
    let (process, inside) = (Row::Process(10), Row::Process(20));
    let view = source.outline();
    assert_eq!(rows_of(view), [app, all], "it starts closed");
    set_open(&source, app, true);
    let close = |model: &mut Model| model.extensions = vec![1, 2];
    let open = |model: &mut Model| model.extensions = vec![2];

    // Into the closed row, which stands for the app and for what is in it.
    refresh(&source, app, close, &[all], all);
    refresh(&source, all, open, &[app, process, all], all);
    refresh(&source, process, close, &[all], all);

    // Into the open one and back.
    set_open(&source, all, true);
    assert_eq!(rows_of(view), [all, app, process, other]);
    let home = [app, process, all, other];
    refresh(&source, app, open, &home, app);
    refresh(&source, app, close, &[all, app, process, other], app);
    refresh(&source, process, open, &home, process);
    refresh(
        &source,
        process,
        close,
        &[all, app, process, other],
        process,
    );

    // With none left the row goes, and comes back as it was.
    let none = |model: &mut Model| model.extensions.clear();
    refresh(&source, app, none, &[app, process, other], app);
    refresh(&source, app, close, &[all, app, process, other], app);

    // An app that is picked elsewhere is found in the closed row.
    set_open(&source, all, false);
    assert!(outline::reveal(&*source, other));
    assert_eq!(outline::selected_row(view), Some(other));
    assert_eq!(rows_of(view), [all, app, process, other]);
    // One that a search leaves out opens nothing.
    set_open(&source, all, false);
    source.ivars().model.borrow_mut().hidden = Some(2);
    outline::sync(&*source);
    assert!(!outline::reveal(&*source, other));
    assert_eq!(rows_of(view), [all]);
    assert!(!outline::reveal(&*source, inside));
}

/// An app that closes during a search brings the row of extensions open, unless
/// the user has closed it since the search changed.
fn a_match_stays_in_sight(mtm: MainThreadMarker) {
    let (source, _scroll, _window) = new_table(mtm);
    let set = |extensions: &[u64]| {
        source.ivars().model.borrow_mut().extensions = extensions.to_vec();
        outline::sync(&*source);
        rows_of(source.outline())
    };
    source.ivars().model.borrow_mut().processes = vec![Process {
        pid: 10,
        group: 1,
        project: None,
        holder: None,
    }];
    source.ivars().model.borrow_mut().found = Some(10);
    outline::sync(&*source);
    outline::expand_matches(&*source);
    let (all, app, process) = (Row::Extensions, Row::Group(1), Row::Process(10));
    assert_eq!(rows_of(source.outline()), [app, process]);
    assert_eq!(set(&[1]), [all, app, process]);
    set_open(&source, all, false);
    assert_eq!(set(&[]), [app, process]);
    assert_eq!(set(&[1]), [all], "the user closed it");
    outline::expand_matches(&*source);
    assert_eq!(rows_of(source.outline()), [all, app, process]);
}

/// The search opened an app for one of its processes, and the app closed
/// meanwhile: neither its row nor the one it moved into stays open afterwards.
fn a_search_closes_what_it_opened(mtm: MainThreadMarker) {
    let (source, _scroll, _window) = new_table(mtm);
    let of = |pid, group| Process {
        pid,
        group,
        project: None,
        holder: None,
    };
    let change = |change: &dyn Fn(&mut Model)| {
        change(&mut source.ivars().model.borrow_mut());
        outline::sync(&*source);
        rows_of(source.outline())
    };
    let (all, app, process) = (Row::Extensions, Row::Group(1), Row::Process(10));
    change(&|model| {
        model.processes = vec![of(10, 1), of(11, 1)];
        model.found = Some(10);
    });
    outline::expand_matches(&*source);
    let closes = change(&|model| model.extensions = vec![1]);
    assert_eq!(closes, [all, app, process]);
    change(&|model| model.found = None);
    outline::expand_matches(&*source);
    assert_eq!(rows_of(source.outline()), [all]);
    set_open(&source, all, true);
    assert_eq!(rows_of(source.outline()), [all, app], "the app stays open");
}

/// A row that the user closes and opens again during a search shows the
/// matches of the apps that come later.
fn a_row_opened_again_shows_new_matches(mtm: MainThreadMarker) {
    let (source, _scroll, _window) = new_table(mtm);
    let only = |pid, group| {
        {
            let mut model = source.ivars().model.borrow_mut();
            model.processes = vec![Process {
                pid,
                group,
                project: None,
                holder: None,
            }];
            model.found = Some(pid);
        }
        outline::sync(&*source);
        rows_of(source.outline())
    };
    let extensions = |groups: &[u64]| {
        source.ivars().model.borrow_mut().extensions = groups.to_vec();
        outline::sync(&*source);
    };
    let all = Row::Extensions;
    extensions(&[1, 2]);
    only(10, 1);
    outline::expand_matches(&*source);
    set_open(&source, all, false);
    set_open(&source, all, true);
    // The app opens, so the row goes, and then another has only a widget.
    extensions(&[2]);
    assert!(!rows_of(source.outline()).contains(&all));
    assert_eq!(only(20, 2), [all, Row::Group(2), Row::Process(20)]);
}

/// An open and selected holder goes back and forth between two projects, the
/// other open or closed.
fn moves_between_projects(mtm: MainThreadMarker, other_open: bool) {
    let (source, _scroll, _window) = new_table(mtm);
    let at = |project| {
        vec![
            process(10, 1, None),
            process(20, 2, None),
            process(30, project, None),
            process(31, project, Some(30)),
        ]
    };
    source.ivars().model.borrow_mut().processes = at(1);
    outline::sync(&*source);
    let (group, one, two) = (Row::Group(1), Row::Project(1), Row::Project(2));
    let (a, b) = (Row::Process(10), Row::Process(20));
    let (holder, held) = (Row::Holder(30), Row::Process(31));
    for row in [group, one, holder] {
        set_open(&source, row, true);
    }
    // Closed again, its rows stay loaded, so they are kept up to date.
    set_open(&source, two, true);
    set_open(&source, two, other_open);
    // Projects are visited in no fixed order.
    for _ in 0..8 {
        let there = |model: &mut Model| model.processes = at(2);
        let back = |model: &mut Model| model.processes = at(1);
        let there_open: &[Row] = &[group, one, a, two, b, holder, held];
        let home: &[Row] = &[group, one, a, holder, held, two, b];
        if other_open {
            refresh(
                &source,
                holder,
                there,
                &[group, one, a, two, b, holder, held],
                holder,
            );
            refresh(&source, holder, back, home, holder);
        } else {
            refresh(&source, holder, there, &[group, one, a, two], two);
            // It is still open inside.
            set_open(&source, two, true);
            assert_eq!(rows_of(source.outline()), there_open);
            set_open(&source, two, false);
            refresh(&source, two, back, &home[..6], two);
        }
    }
}

/// A selected row that a search hides, inside one still shown, is no longer
/// selected: it did not move into that one.
fn a_search_drops_the_selection(mtm: MainThreadMarker) {
    for group in [1, CONTAINERS] {
        let (source, _scroll, _window) = new_table(mtm);
        let at = |pid| Process {
            group,
            ..process(pid, 1, None)
        };
        {
            let mut model = source.ivars().model.borrow_mut();
            model.processes = vec![at(10), at(11)];
            model.live = true;
        }
        outline::sync(&*source);
        let project = project_row(&at(10)).unwrap();
        for row in [Row::Group(group), project] {
            set_open(&source, row, true);
        }
        let view = source.outline();
        view.selectRowIndexes_byExtendingSelection(
            &objc2_foundation::NSIndexSet::indexSetWithIndex(2),
            false,
        );
        assert!(outline::selected_row(view).is_some());
        source.ivars().model.borrow_mut().found = Some(11);
        outline::sync(&*source);
        assert_eq!(rows_of(view).len(), 3);
        assert_eq!(outline::selected_row(view), None, "{project:?}");
    }
}

fn main() {
    let mtm = MainThreadMarker::new().expect("runs on the main thread");
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    objc2::rc::autoreleasepool(|_| {
        moves_into_closed_rows(mtm);
        apps_move_with_their_extensions(mtm);
        a_match_stays_in_sight(mtm);
        a_search_closes_what_it_opened(mtm);
        a_row_opened_again_shows_new_matches(mtm);
        moves_between_projects(mtm, true);
        moves_between_projects(mtm, false);
        a_search_drops_the_selection(mtm);
    });
    for seed in [0x2545_f491, 0x1234_5678, 0x0bad_cafe, 7] {
        objc2::rc::autoreleasepool(|_| {
            let (source, scroll, _window) = new_table(mtm);
            walk(&source, &scroll, seed, STEPS);
        });
    }
    println!("outline: 4 walks of {STEPS} random steps ... ok");
}
