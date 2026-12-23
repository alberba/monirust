//! OrbStack's containers, as rows inside its app.
//!
//! OrbStack runs all of them in one process, its virtual machine, so macOS
//! cannot tell them apart. [`Tracker`] keeps what the engine said last (see
//! [`Socket`]) and gives the rows: a project for each Compose project, its
//! containers, those without one, and what the virtual machine uses beyond
//! them all.
//!
//! Containers are not processes: they have no pid here and nothing signals
//! them.

mod engine;
mod json;

use std::cmp::Ordering;
use std::collections::HashMap;

use libc::pid_t;

use crate::monitor::{
    Column, Filter, GroupId, Monitor, Sort, compare_cpu, compare_names, directed, rate,
};
use crate::project::{self, Finder, Found, Repository};
use crate::sys;

pub use engine::{Compose, Outcome, Reading, Socket, Started, Target, Usage};

/// Stable while the container is in the table; never reused.
pub type ContainerId = u64;

/// Stable while the Compose project is in the table; never reused.
pub type StackId = u64;

/// Shortest time a first % CPU is measured over.
const MIN_FIRST_INTERVAL_NS: u64 = 150_000_000;
/// Shortest time for the next ones: a reading sooner keeps the last figure.
const MIN_INTERVAL_NS: u64 = 1_000_000_000;

/// The app's bundle and, inside it, the program of its virtual machine.
const APP: &str = "/OrbStack.app";
const HELPER: &str = "/Contents/Frameworks/OrbStack Helper.app/Contents/MacOS/OrbStack Helper";

/// The process that runs all the containers, and the app it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Machine {
    pub group: GroupId,
    pub pid: pid_t,
}

/// OrbStack's virtual machine, if it runs as the current user.
pub fn machine(monitor: &Monitor) -> Option<Machine> {
    let uid = sys::current_uid();
    let (group, bundle) = monitor.groups().find_map(|group| {
        let bundle = group.key.bundle()?;
        bundle.ends_with(APP).then_some((group, bundle))
    })?;
    let members = group.members.iter().filter_map(|&pid| {
        let process = monitor.process(pid)?;
        Some(Candidate {
            pid,
            path: process.path.as_deref(),
            uid: process.uid,
            order: process.identity.unique_id,
            in_project: process.project.is_some(),
        })
    });
    choose(members, bundle, uid).map(|pid| Machine {
        group: group.id,
        pid,
    })
}

/// What tells the virtual machine's process from the others of its app.
#[derive(Clone, Copy)]
struct Candidate<'a> {
    pid: pid_t,
    path: Option<&'a str>,
    uid: u32,
    /// Grows with each process that starts.
    order: u64,
    in_project: bool,
}

fn choose<'a>(
    candidates: impl Iterator<Item = Candidate<'a>>,
    bundle: &str,
    uid: u32,
) -> Option<pid_t> {
    candidates
        .filter(|process| is_helper(process.path, bundle) && process.uid == uid)
        // Any other was started later, for something brief.
        .min_by_key(|process| process.order)
        // In a project, its row is not one of those directly in the app.
        .filter(|process| !process.in_project)
        .map(|process| process.pid)
}

fn is_helper(path: Option<&str>, bundle: &str) -> bool {
    path.and_then(|path| path.strip_prefix(bundle)) == Some(HELPER)
}

pub struct Container {
    pub id: ContainerId,
    pub stack: Option<StackId>,
    /// The service, or the container's own name.
    pub name: String,
    /// % CPU over the last interval, where 100 is one full core.
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    /// What the engine said last.
    pub reading: Reading,
    /// The usage [`Self::cpu`] is measured from next.
    before: Option<Usage>,
}

/// The containers of a Compose project.
pub struct Stack {
    pub id: StackId,
    /// The repository of its folder and the branch there, or its own name.
    pub name: String,
    pub compose: Compose,
}

/// A row directly under OrbStack's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Stack(StackId),
    Container(ContainerId),
}

/// Figures of a row; `None` for those not known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Figures {
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    /// Containers in the row.
    pub count: usize,
}

#[derive(Default)]
pub struct Tracker {
    containers: HashMap<ContainerId, Container>,
    stacks: HashMap<StackId, Stack>,
    last_id: u64,
    /// Whether the last reading worked and found any.
    live: bool,
    /// An answer to show later.
    kept: Option<Option<Vec<Reading>>>,
    finder: Finder,
    readings: u64,
}

impl Tracker {
    /// `home` is the folder in the user record.
    pub fn new(home: Option<String>) -> Self {
        Tracker {
            finder: Finder::new(home),
            ..Tracker::default()
        }
    }

    /// Whether there are containers to show.
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// Leaves what [`Self::update`] takes for [`Self::show_kept`], unless
    /// there is a pause before.
    pub fn keep(&mut self, readings: Option<Vec<Reading>>) {
        self.kept = Some(readings);
    }

    pub fn show_kept(&mut self) {
        if let Some(readings) = self.kept.take() {
            self.update(readings);
        }
    }

    /// Takes in what the engine says, or `None` if it did not answer well:
    /// then there is nothing to show until it does.
    pub fn update(&mut self, readings: Option<Vec<Reading>>) {
        let Some(readings) = readings else {
            self.close();
            return;
        };
        self.kept = None;
        self.readings += 1;
        let mut before: HashMap<String, Container> = std::mem::take(&mut self.containers)
            .into_values()
            .map(|container| (container.reading.id.clone(), container))
            .collect();
        let stacks = std::mem::take(&mut self.stacks);
        for reading in readings {
            let before = before.remove(&reading.id);
            let stack = reading.compose.as_ref().map(|compose| {
                let mut known = self.stacks.values().chain(stacks.values());
                let known = known.find(|stack| stack.compose == *compose);
                let id = known.map(|stack| stack.id).unwrap_or_else(|| {
                    self.last_id += 1;
                    self.last_id
                });
                self.stacks.entry(id).or_insert_with(|| Stack {
                    id,
                    name: String::new(),
                    compose: compose.clone(),
                });
                id
            });
            let id = before.as_ref().map(|container| container.id);
            let id = id.unwrap_or_else(|| {
                self.last_id += 1;
                self.last_id
            });
            let (cpu, base) = measure(before.as_ref(), &reading);
            self.containers.insert(
                id,
                Container {
                    id,
                    stack,
                    name: String::new(),
                    cpu,
                    memory: reading.usage.map(|usage| usage.memory),
                    before: base,
                    reading,
                },
            );
        }
        self.live = !self.containers.is_empty();
        self.name_containers();
        self.name_stacks();
        self.finder.forget_old(self.readings);
    }

    /// Declares that reading stops for a while: what was read gets old, and
    /// the next % CPU is not to be measured over the pause.
    pub fn pause(&mut self) {
        self.kept = None;
        for container in self.containers.values_mut() {
            container.cpu = None;
            container.memory = None;
            container.before = None;
        }
    }

    /// Declares that nothing is shown any more: no container is found until
    /// the next reading. They keep their ids for then.
    pub fn close(&mut self) {
        self.live = false;
        self.pause();
    }

    /// Whether another reading completes what is shown: the first one of a
    /// container has no % CPU, and one of the list alone has no figures.
    pub fn is_incomplete(&self) -> bool {
        let mut containers = self.containers.values();
        containers
            .clone()
            .all(|container| container.memory.is_none())
            || containers.any(|container| container.cpu.is_none() && container.before.is_some())
    }

    fn name_containers(&mut self) {
        let mut services: HashMap<(StackId, &str), usize> = HashMap::new();
        for container in self.containers.values() {
            if let Some(key) = container.stack.zip(container.reading.service.as_deref()) {
                *services.entry(key).or_default() += 1;
            }
        }
        let names: Vec<(ContainerId, String)> = self
            .containers
            .values()
            .map(|container| {
                let reading = &container.reading;
                let own = |service: &&str| {
                    // Several copies of a service would look the same.
                    container
                        .stack
                        .is_some_and(|stack| services[&(stack, *service)] == 1)
                };
                let name = reading.service.as_deref().filter(own);
                (container.id, name.unwrap_or(&reading.name).to_owned())
            })
            .collect();
        for (id, name) in names {
            if let Some(container) = self.containers.get_mut(&id) {
                container.name = name;
            }
        }
    }

    /// Names each Compose project like a project elsewhere in the app, with
    /// its branch: the same repository often runs in several worktrees.
    fn name_stacks(&mut self) {
        let mut places = HashMap::new();
        for stack in self.stacks.values() {
            let folder = stack.compose.folder.as_deref();
            if let Some(folder) = folder
                && let Found::Repository(repository, worktree) =
                    self.finder.find_written(folder, self.readings)
            {
                let branch = self.finder.branch_or_folder(&worktree, self.readings);
                places.insert(stack.id, (repository, branch));
            }
        }
        let mut repositories: Vec<&Repository> = places.values().map(|(r, _)| &**r).collect();
        repositories.sort_by(|a, b| a.key.cmp(&b.key));
        repositories.dedup_by(|a, b| a.key == b.key);
        let labels = project::labels(&repositories);
        let name = |stack: &Stack| {
            let Some((repository, branch)) = places.get(&stack.id) else {
                return stack.compose.project.clone();
            };
            let label = repositories
                .iter()
                .position(|other| other.key == repository.key)
                .map_or(&repository.name, |index| &labels[index]);
            format!("{label} — {branch}")
        };
        let names: Vec<(StackId, String)> = self
            .stacks
            .values()
            .map(|stack| (stack.id, name(stack)))
            .collect();
        for (id, name) in &names {
            let twins: Vec<&Compose> = names
                .iter()
                .filter(|(_, other)| other == name)
                .map(|(id, _)| &self.stacks[id].compose)
                .collect();
            let mark = tell_apart(&self.stacks[id].compose, &twins);
            if let Some(stack) = self.stacks.get_mut(id) {
                stack.name = match mark {
                    Some(mark) => format!("{name} ({mark})"),
                    None => name.clone(),
                };
            }
        }
    }

    /// The name of a container to act on: with the engine's own, which no
    /// other has, if another one shown would read the same.
    pub fn exact_name(&self, container: &Container) -> String {
        let project = |container: &Container| {
            let stack = container.stack.and_then(|id| self.stacks.get(&id));
            stack.map(|stack| stack.name.as_str())
        };
        let mut others = self
            .containers
            .values()
            .filter(|other| other.id != container.id);
        let reads_the_same = |other: &Container| {
            other.name == container.name && project(other) == project(container)
        };
        if !others.clone().any(reads_the_same) {
            return container.name.clone();
        }
        let own = &container.reading.name;
        // Cleaned and cut, two of them can end up alike.
        if others.any(|other| other.reading.name == *own) {
            format!("{} ({})", container.name, &container.reading.id[..12])
        } else {
            format!("{} ({own})", container.name)
        }
    }

    pub fn container(&self, id: ContainerId) -> Option<&Container> {
        self.containers.get(&id)
    }

    pub fn stack(&self, id: StackId) -> Option<&Stack> {
        self.stacks.get(&id)
    }

    /// The containers of `stack`, by name.
    pub fn members(&self, stack: StackId) -> Vec<&Container> {
        let mut members: Vec<&Container> = self.in_stack(Some(stack)).collect();
        members.sort_by(|a, b| compare_names(&a.name, &b.name).then(a.id.cmp(&b.id)));
        members
    }

    fn in_stack(&self, stack: Option<StackId>) -> impl Iterator<Item = &Container> {
        self.containers
            .values()
            .filter(move |container| container.stack == stack)
    }

    /// Whether `filter` finds a container by its name or its project's.
    pub fn container_matches(&self, container: &Container, filter: &Filter) -> bool {
        filter.matches(&container.name)
            || filter.matches(&container.reading.name)
            || container
                .stack
                .is_some_and(|stack| self.stack_matches(stack, filter))
    }

    /// Whether `filter` finds a project by its own name.
    pub fn stack_matches(&self, stack: StackId, filter: &Filter) -> bool {
        self.stacks
            .get(&stack)
            .is_some_and(|stack| filter.matches(&stack.name))
    }

    /// Whether there is a row to show for `filter`.
    pub fn any_matches(&self, filter: &Filter) -> bool {
        self.live
            && self
                .containers
                .values()
                .any(|container| self.container_matches(container, filter))
    }

    /// The rows directly under OrbStack's: its projects, then the containers
    /// without one, each block in `sort` order.
    pub fn entries(&self, sort: Sort, filter: &Filter) -> Vec<Entry> {
        let mut stacks: Vec<&Stack> = self
            .stacks
            .values()
            .filter(|stack| {
                self.in_stack(Some(stack.id))
                    .any(|container| self.container_matches(container, filter))
            })
            .collect();
        stacks.sort_by(|a, b| {
            let figures = |stack: &Stack| self.stack_figures(stack.id);
            compare(
                (&a.name, figures(a), a.id),
                (&b.name, figures(b), b.id),
                sort,
            )
        });
        let stacks = stacks.into_iter().map(|stack| Entry::Stack(stack.id));
        let loose = self.sorted(None, sort, filter);
        stacks
            .chain(loose.into_iter().map(Entry::Container))
            .collect()
    }

    /// The rows under `stack`.
    pub fn stack_entries(&self, stack: StackId, sort: Sort, filter: &Filter) -> Vec<ContainerId> {
        self.sorted(Some(stack), sort, filter)
    }

    fn sorted(&self, stack: Option<StackId>, sort: Sort, filter: &Filter) -> Vec<ContainerId> {
        let mut containers: Vec<&Container> = self
            .in_stack(stack)
            .filter(|container| self.container_matches(container, filter))
            .collect();
        containers.sort_by(|a, b| {
            compare(
                (&a.name, container_figures(a), a.id),
                (&b.name, container_figures(b), b.id),
                sort,
            )
        });
        containers.iter().map(|container| container.id).collect()
    }

    /// Figures of a project, over those of its containers that are known. A
    /// search does not change them.
    pub fn stack_figures(&self, stack: StackId) -> Figures {
        let mut sum = Figures::default();
        for container in self.in_stack(Some(stack)) {
            sum.count += 1;
            if let Some(cpu) = container.cpu {
                *sum.cpu.get_or_insert(0.0) += cpu;
            }
            if let Some(memory) = container.memory {
                sum.memory = Some(sum.memory.unwrap_or(0).saturating_add(memory));
            }
        }
        sum
    }

    /// What the virtual machine uses beyond its containers, given what it
    /// uses in all. Not known when that of a container is not, or when they
    /// add up to more: they are not read at the same moment.
    pub fn rest(&self, cpu: Option<f32>, memory: Option<u64>) -> Figures {
        let mut rest = Figures {
            cpu,
            memory,
            count: 0,
        };
        for container in self.containers.values() {
            rest.cpu = rest.cpu.zip(container.cpu).map(|(rest, cpu)| rest - cpu);
            rest.memory = rest
                .memory
                .zip(container.memory)
                .and_then(|(rest, memory)| rest.checked_sub(memory));
        }
        rest.cpu = rest.cpu.filter(|&cpu| cpu >= 0.0);
        rest
    }
}

/// What to add to the name of `compose` when `twins`, itself among them, have
/// the same one: the shortest thing in which they all differ.
fn tell_apart(compose: &Compose, twins: &[&Compose]) -> Option<String> {
    type Mark<'a> = &'a dyn Fn(&Compose) -> Option<String>;
    if twins.len() < 2 {
        return None;
    }
    let project = |compose: &Compose| Some(compose.project.clone());
    let last = |compose: &Compose| {
        let last = compose.folder.as_deref()?.trim_end_matches('/');
        last.rsplit('/').next().map(str::to_owned)
    };
    let folder = |compose: &Compose| compose.folder.clone();
    let differ = |mark: Mark| {
        let mut marks: Vec<_> = twins.iter().map(|twin| mark(twin)).collect();
        marks.sort();
        marks.dedup();
        marks.len() == twins.len()
    };
    let marks = [&project as Mark, &last, &folder];
    match marks.into_iter().find(|mark| differ(mark)) {
        Some(mark) => mark(compose),
        // No two have both the same.
        None => Some(match &compose.folder {
            Some(folder) => format!("{}, {folder}", compose.project),
            None => compose.project.clone(),
        }),
    }
}

pub fn container_figures(container: &Container) -> Figures {
    Figures {
        cpu: container.cpu,
        memory: container.memory,
        count: 1,
    }
}

/// % CPU of a container since `before`, and the usage to measure from next.
/// The first reading is only a baseline, and so is the first after a pause or
/// after the container has started again.
fn measure(before: Option<&Container>, now: &Reading) -> (Option<f32>, Option<Usage>) {
    let Some(usage) = now.usage else {
        return (None, None);
    };
    let same = |container: &&Container| match (container.reading.started, now.started) {
        (Some(before), Some(now)) => before.agrees(now),
        (before, now) => before == now,
    };
    let Some((shown, base)) = before
        .filter(same)
        .and_then(|container| Some((container.cpu, container.before?)))
    else {
        return (None, Some(usage));
    };
    let elapsed = usage.at_ns.saturating_sub(base.at_ns);
    let shortest = if shown.is_some() {
        MIN_INTERVAL_NS
    } else {
        MIN_FIRST_INTERVAL_NS
    };
    match usage.cpu_ns.checked_sub(base.cpu_ns) {
        // The counter went back: it is not the one it was.
        None => (None, Some(usage)),
        Some(_) if elapsed < shortest => (shown, Some(base)),
        Some(spent) => (Some(rate(spent, elapsed)), Some(usage)),
    }
}

/// Order of two rows. Those equal in the column, or of which it says nothing,
/// go by name.
fn compare(a: (&str, Figures, u64), b: (&str, Figures, u64), sort: Sort) -> Ordering {
    let order = match sort.column {
        Column::Name => compare_names(a.0, b.0),
        Column::Cpu => compare_cpu(a.1.cpu, b.1.cpu),
        Column::Memory => a.1.memory.cmp(&b.1.memory),
        Column::Processes => a.1.count.cmp(&b.1.count),
        _ => Ordering::Equal,
    };
    directed(order, sort)
        .then_with(|| compare_names(a.0, b.0))
        .then(a.2.cmp(&b.2))
}

#[cfg(test)]
mod tests;
