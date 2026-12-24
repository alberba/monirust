//! What each process and the whole machine use of the GPU, from the I/O
//! Registry.
//!
//! No public API gives it. The driver publishes, under its `IOAccelerator`
//! entry, one client for each user of the GPU, with the pid that opened it and
//! the GPU time it has added up. None of it is documented, so every key, type
//! and range is checked: what does not look as expected is unknown, never 0.

use std::ffi::{CStr, c_void};
use std::ptr;

use libc::{c_char, c_int, pid_t};

use crate::sys::{self, CFTypeRef, Owned};

type IoObject = u32;

/// Attempts at listing the clients while the registry changes.
const ATTEMPTS: usize = 3;

/// One command queue of a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Queue {
    /// Nanoseconds since it was made.
    time: u64,
    /// When it was last given work; 0 if it never was, or does not say.
    last: u64,
}

/// What one client says of its GPU time.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Counter {
    /// The queues it has now. One that is released takes its time with it.
    Queues(Vec<Queue>),
    /// The client has no such key, as those that only hold a surface.
    Absent,
    /// The key is there, with something else in it.
    Unexpected,
}

/// One open connection of a process to a GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The number of its registry entry: always growing, never reused.
    id: u64,
    pid: pid_t,
    counter: Counter,
}

/// The clients of every GPU at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clients {
    /// Sorted by pid.
    list: Vec<Client>,
    /// Some client does not say whose it is, so nothing can be said of a
    /// process that seems to have none.
    unattributed: bool,
    pub gpus: usize,
}

impl Clients {
    fn new(mut list: Vec<Client>, unattributed: bool, gpus: usize) -> Self {
        list.sort_unstable_by_key(|client| (client.pid, client.id));
        Clients {
            list,
            unattributed,
            gpus,
        }
    }

    fn of(&self, pid: pid_t) -> &[Client] {
        let start = self.list.partition_point(|client| client.pid < pid);
        let end = self.list.partition_point(|client| client.pid <= pid);
        &self.list[start..end]
    }

    /// How many processes have a client open.
    pub fn processes(&self) -> Option<usize> {
        let count = self.list.chunk_by(|a, b| a.pid == b.pid).count();
        (!self.unattributed).then_some(count)
    }

    /// Share of the GPU used by all the clients in the `elapsed_ns` since
    /// `before`, as in [`percent`]. By the same rules as a [`Ledger`], but by
    /// client alone, so it needs no list of processes. `None` when the use of
    /// any process is unknown: the sum would leave it out.
    pub fn used_since(&self, before: &Clients, elapsed_ns: u64) -> Option<f32> {
        if self.unattributed || before.unattributed {
            return None;
        }
        let newest = before.newest();
        let mut spent = 0u64;
        for process in self.list.chunk_by(|a, b| a.pid == b.pid) {
            let mut known = false;
            for client in process {
                let last = before
                    .of(client.pid)
                    .iter()
                    .find(|last| last.id == client.id);
                let new = match (&client.counter, last.map(|last| &last.counter)) {
                    (Counter::Queues(now), Some(Counter::Queues(last))) => {
                        follow(last, now, elapsed_ns)?.spent
                    }
                    (Counter::Queues(now), None) if client.id > newest => sum(now),
                    // A surface, that never had a counter.
                    (Counter::Absent, None | Some(Counter::Absent)) => continue,
                    _ => return None,
                };
                known = true;
                spent = spent.saturating_add(new);
            }
            if !known {
                return None;
            }
        }
        percent(spent, elapsed_ns, self.gpus)
    }

    /// The highest client number: one opened later has a higher one.
    pub fn newest(&self) -> u64 {
        self.list.iter().map(|client| client.id).max().unwrap_or(0)
    }
}

fn sum(queues: &[Queue]) -> u64 {
    queues
        .iter()
        .fold(0, |sum, queue| sum.saturating_add(queue.time))
}

/// What happened to the queues of a client between two readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    /// Nanoseconds of work.
    spent: u64,
    /// Nanoseconds that the released queues had in the first reading.
    released: u64,
}

/// Tells which queues of `now` were already there `before`. `None` if a counter
/// went back.
///
/// The driver gives a queue no name. One with no work since the first reading
/// has the same `last`, and is told for sure. The others can go on from any
/// with no more time, or be new: a new one takes the place that another left.
/// Of all the ways to pair them, this takes the one with the least work. The
/// true one is among them, so it never counts too much; it counts too little
/// when a new queue has passed the time of a released one.
fn follow(before: &[Queue], now: &[Queue], elapsed_ns: u64) -> Option<Step> {
    // For each queue of `now`, the one of `before` that it goes on from.
    let mut from: Vec<Option<usize>> = vec![None; now.len()];
    let mut open = Vec::new();
    for (index, old) in before.iter().enumerate() {
        let same = (0..now.len())
            .find(|&at| old.last != 0 && now[at].last == old.last && from[at].is_none());
        match same {
            Some(at) if now[at].time < old.time => return None,
            Some(at) => from[at] = Some(index),
            None => open.push(index),
        }
    }
    // Those with the most time first: any queue that can go on from one can go
    // on from the next, so whichever each one takes, the least is left out.
    open.sort_unstable_by_key(|&index| std::cmp::Reverse(before[index].time));
    for index in open {
        let next =
            (0..now.len()).find(|&at| from[at].is_none() && now[at].time >= before[index].time);
        if let Some(at) = next {
            from[at] = Some(index);
        }
    }
    let kept = from
        .iter()
        .flatten()
        .fold(0u64, |sum, &index| sum.saturating_add(before[index].time));
    // A queue made since cannot have worked for longer than that, or twice
    // as long if two stages of it overlap: it is an old one that went back.
    let too_long = |(queue, from): (&Queue, &Option<usize>)| {
        from.is_none() && queue.time > elapsed_ns.saturating_mul(2)
    };
    if now.iter().zip(&from).any(too_long) {
        return None;
    }
    Some(Step {
        spent: sum(now).saturating_sub(kept),
        released: sum(before).saturating_sub(kept),
    })
}

/// The last reading of one client.
#[derive(Debug, Clone)]
struct Known {
    id: u64,
    queues: Vec<Queue>,
    at_ns: u64,
    /// The latest reading of it failed: this one is older than that.
    stale: bool,
}

/// GPU time of one process: `None` for what is not known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    /// Nanoseconds in all.
    pub total: Option<u64>,
    /// Nanoseconds since the reading before.
    pub since_last: Option<u64>,
}

/// Follows the clients of one process from one reading to the next, so that
/// its total keeps the time of those that closed and of released queues.
#[derive(Debug, Clone, Default)]
pub struct Ledger {
    open: Vec<Known>,
    closed: u64,
}

impl Ledger {
    /// Takes in what `clients`, read at `now_ns`, has of process `pid`. `newest` is the
    /// [`Clients::newest`] of the reading just before; without one, nothing
    /// is said of the time since.
    pub fn update(
        &mut self,
        clients: &Clients,
        pid: pid_t,
        newest: Option<u64>,
        now_ns: u64,
    ) -> Spent {
        let now = clients.of(pid);
        let mut spent = newest.map(|_| 0u64);
        // A process without clients has used nothing; one whose only clients
        // give no figure is unknown.
        let mut known = if now.is_empty() {
            !clients.unattributed
        } else {
            self.closed > 0
        };
        let mut failed = false;
        let before = std::mem::take(&mut self.open);
        for client in now {
            let last = before.iter().find(|last| last.id == client.id);
            match &client.counter {
                Counter::Queues(queues) => {
                    known = true;
                    let new = match last {
                        Some(last) => {
                            let elapsed = now_ns.saturating_sub(last.at_ns);
                            // A counter that goes back starts again from there.
                            let step = follow(&last.queues, queues, elapsed);
                            let released = step.map_or(0, |step| step.released);
                            self.closed = self.closed.saturating_add(released);
                            step.filter(|_| !last.stale).map(|step| step.spent)
                        }
                        // All of its time is from this interval only if it
                        // was opened in it.
                        None => newest
                            .filter(|&newest| client.id > newest)
                            .map(|_| sum(queues)),
                    };
                    spent = spent.zip(new).map(|(spent, new)| spent.saturating_add(new));
                    self.open.push(Known {
                        id: client.id,
                        queues: queues.clone(),
                        at_ns: now_ns,
                        stale: false,
                    });
                }
                Counter::Absent | Counter::Unexpected => {
                    failed |= last.is_some() || client.counter == Counter::Unexpected;
                    self.open.extend(last.map(|last| Known {
                        stale: true,
                        ..last.clone()
                    }));
                }
            }
        }
        for last in &before {
            if !now.iter().any(|client| client.id == last.id) {
                self.closed = self.closed.saturating_add(sum(&last.queues));
            }
        }
        if failed || !known {
            return Spent::default();
        }
        let total = self.open.iter().fold(self.closed, |total, client| {
            total.saturating_add(sum(&client.queues))
        });
        Spent {
            total: Some(total),
            since_last: spent,
        }
    }
}

/// Share of the GPU used over an interval, where 100 is all of it, or all of
/// them together when there are several. A piece of work counts whole when it
/// ends, however long it took: the limit keeps one longer than the interval
/// from reading as more than there is.
pub fn percent(spent_ns: u64, elapsed_ns: u64, gpus: usize) -> Option<f32> {
    let share = spent_ns as f64 / elapsed_ns as f64 / gpus as f64 * 100.0;
    (elapsed_ns > 0 && gpus > 0).then(|| share.min(100.0) as f32)
}

/// Lists the clients of every GPU, or `None` when there is no GPU to ask or
/// the list could not be read whole.
pub fn clients() -> Option<Clients> {
    let mut list = Vec::new();
    let mut unattributed = false;
    let gpus = for_each_gpu(|gpu| {
        let mut iterator = 0;
        // SAFETY: `gpu` is a registry entry, the plane is NUL-terminated and
        // `iterator` is a valid out-pointer.
        let status =
            unsafe { IORegistryEntryGetChildIterator(gpu.0, SERVICE.as_ptr(), &mut iterator) };
        if status != 0 {
            return None;
        }
        let from = list.len();
        for_each(Entry(iterator), |entry| match entry {
            None => {
                list.truncate(from);
                Some(())
            }
            Some(entry) => {
                match read_client(&entry) {
                    Some(client) => list.push(client),
                    None if entry.is_attached() => unattributed = true,
                    None => {}
                }
                Some(())
            }
        })
    })?;
    Some(Clients::new(list, unattributed, gpus))
}

fn read_client(entry: &Entry) -> Option<Client> {
    let mut id = 0;
    // SAFETY: `entry` is a registry entry and `id` a valid out-pointer.
    if unsafe { IORegistryEntryGetRegistryEntryID(entry.0, &mut id) } != 0 {
        return None;
    }
    let creator = entry.property(c"IOUserClientCreator");
    let pid = parse_creator(&sys::cf_text(raw(&creator))?)?;
    let usage = entry.property(c"AppUsage");
    let counter = parse_app_usage(raw(&usage));
    // One that closes while it is read has nothing more to say.
    if !matches!(counter, Counter::Queues(_)) && !entry.is_attached() {
        return None;
    }
    Some(Client { id, pid, counter })
}

/// The pid in `pid 123, name`.
fn parse_creator(text: &str) -> Option<pid_t> {
    let (pid, _name) = text.strip_prefix("pid ")?.split_once(',')?;
    pid.parse().ok().filter(|&pid| pid >= 0)
}

/// Reads an `AppUsage`, which has one entry for each command queue that the
/// client has now; none if it has no queue.
fn parse_app_usage(value: CFTypeRef) -> Counter {
    if value.is_null() {
        return Counter::Absent;
    }
    let queues = sys::cf_array(value).and_then(|entries| {
        let queue = |entry| {
            Some(Queue {
                time: dictionary_u64(entry, "accumulatedGPUTime")?,
                // Only tells queues apart: without it, fewer are.
                last: dictionary_u64(entry, "lastSubmittedTime").unwrap_or(0),
            })
        };
        entries.into_iter().map(queue).collect()
    });
    queues.map_or(Counter::Unexpected, Counter::Queues)
}

/// A number of a dictionary that is not negative; `None` for any other type of
/// either.
fn dictionary_u64(value: CFTypeRef, key: &str) -> Option<u64> {
    sys::dictionary_u64(sys::cf_dictionary(value)?, key)
}

/// A registry object, released when dropped.
struct Entry(IoObject);

impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: the object came with a reference of its own.
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Entry {
    fn property(&self, key: &CStr) -> Option<Owned> {
        let key = sys::cf_string(key.to_str().ok()?)?;
        // SAFETY: `self.0` is a registry entry, `key` is a CFString and a null
        // allocator asks for the default one; the result is null or +1.
        let value = unsafe { IORegistryEntryCreateCFProperty(self.0, key.0, ptr::null(), 0) };
        (!value.is_null()).then_some(Owned(value))
    }

    /// Whether it is still in the registry: a closed client is not.
    fn is_attached(&self) -> bool {
        // SAFETY: `self.0` is a registry entry and the plane is NUL-terminated.
        unsafe { IORegistryEntryInPlane(self.0, SERVICE.as_ptr()) != 0 }
    }
}

fn raw(value: &Option<Owned>) -> CFTypeRef {
    value.as_ref().map_or(ptr::null(), |value| value.0)
}

/// Calls `visit` for every object of `iterator`. If the registry changes
/// meanwhile, a list can end early, and what it lacks would pass for closed: it
/// starts again after a call with `None`, and gives up after a few attempts.
fn for_each(iterator: Entry, mut visit: impl FnMut(Option<Entry>) -> Option<()>) -> Option<()> {
    for _ in 0..ATTEMPTS {
        visit(None)?;
        loop {
            // SAFETY: `iterator` is a valid iterator; it gives 0 at the end.
            let next = unsafe { IOIteratorNext(iterator.0) };
            if next == 0 {
                break;
            }
            visit(Some(Entry(next)))?;
        }
        // SAFETY: as above.
        if unsafe { IOIteratorIsValid(iterator.0) } != 0 {
            return Some(());
        }
        // SAFETY: as above.
        unsafe { IOIteratorReset(iterator.0) };
    }
    None
}

/// Calls `visit` for every GPU and returns how many there are: `None` if there
/// is none, or if `visit` gives up on one.
fn for_each_gpu(mut visit: impl FnMut(&Entry) -> Option<()>) -> Option<usize> {
    // SAFETY: the name is NUL-terminated; the dictionary is +1 or null.
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator = 0;
    // SAFETY: the call consumes `matching`; `iterator` is a valid out-pointer.
    if unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) } != 0 {
        return None;
    }
    let mut gpus = Vec::new();
    for_each(Entry(iterator), |gpu| {
        match gpu {
            Some(gpu) => gpus.push(gpu),
            None => gpus.clear(),
        }
        Some(())
    })?;
    for gpu in &gpus {
        visit(gpu)?;
    }
    (!gpus.is_empty()).then_some(gpus.len())
}

/// `kIOServicePlane` from `<IOKit/IOKitKeys.h>`.
const SERVICE: &CStr = c"IOService";

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *const c_void;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *const c_void,
        existing: *mut u32,
    ) -> c_int;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOIteratorIsValid(iterator: IoObject) -> c_int;
    fn IOIteratorReset(iterator: IoObject);
    fn IOObjectRelease(object: IoObject) -> c_int;
    fn IORegistryEntryGetChildIterator(
        entry: IoObject,
        plane: *const c_char,
        iterator: *mut IoObject,
    ) -> c_int;
    fn IORegistryEntryGetRegistryEntryID(entry: IoObject, id: *mut u64) -> c_int;
    fn IORegistryEntryInPlane(entry: IoObject, plane: *const c_char) -> c_int;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFTypeRef,
        allocator: *const c_void,
        options: u32,
    ) -> CFTypeRef;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    unsafe extern "C" {
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> CFTypeRef;
        fn CFPropertyListCreateWithData(
            allocator: *const c_void,
            data: CFTypeRef,
            options: u64,
            format: *mut u64,
            error: *mut CFTypeRef,
        ) -> CFTypeRef;
    }

    /// Clients as (id, pid, time), all of one GPU.
    pub(crate) fn reading(clients: &[(u64, pid_t, u64)]) -> Clients {
        let list = clients
            .iter()
            .map(|&(id, pid, time)| client(id, pid, self::time(time)))
            .collect();
        Clients::new(list, false, 1)
    }

    /// Queues as (nanoseconds of work, last submission).
    fn queues(queues: &[(u64, u64)]) -> Vec<Queue> {
        let queue = |&(time, last)| Queue { time, last };
        queues.iter().map(queue).collect()
    }

    /// A client with one queue, whose `last` moves on with its time.
    fn time(time: u64) -> Counter {
        Counter::Queues(queues(&[(time, time)]))
    }

    fn client(id: u64, pid: pid_t, counter: Counter) -> Client {
        Client { id, pid, counter }
    }

    fn list(clients: &[&Client]) -> Clients {
        let list = clients.iter().map(|&client| client.clone()).collect();
        Clients::new(list, false, 1)
    }

    fn spent(total: Option<u64>, since_last: Option<u64>) -> Spent {
        Spent { total, since_last }
    }

    /// The objects that a property list in XML describes.
    fn plist(body: &str) -> Owned {
        let xml = format!("<plist version=\"1.0\">{body}</plist>");
        // SAFETY: the bytes live through the call; both results are checked,
        // and `Owned` releases them.
        unsafe {
            let data = Owned(CFDataCreate(ptr::null(), xml.as_ptr(), xml.len() as isize));
            let value = CFPropertyListCreateWithData(
                ptr::null(),
                data.0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            );
            assert!(!value.is_null(), "{body}");
            Owned(value)
        }
    }

    #[test]
    fn a_creator_gives_its_pid_or_nothing() {
        assert_eq!(parse_creator("pid 415, Atlas"), Some(415));
        assert_eq!(parse_creator("pid 7, a, pid 8, b"), Some(7));
        for text in [
            "",
            "pid",
            "pid ,",
            "pid 415",
            "415, Atlas",
            "pid -4, Atlas",
            "pid 4x, Atlas",
            "pid 99999999999, Atlas",
        ] {
            assert_eq!(parse_creator(text), None, "{text}");
        }
    }

    #[test]
    fn app_usage_lists_its_queues_or_is_unexpected() {
        let entry = |value: &str| format!("<dict><key>accumulatedGPUTime</key>{value}</dict>");
        let parse = |body: &str| parse_app_usage(plist(body).0);
        let two = entry("<integer>30</integer><key>lastSubmittedTime</key><integer>7</integer>")
            + &entry("<integer>12</integer>");
        assert_eq!(
            parse(&format!("<array>{two}</array>")),
            Counter::Queues(queues(&[(30, 7), (12, 0)]))
        );
        assert_eq!(parse("<array/>"), Counter::Queues(Vec::new()), "no queue");
        assert_eq!(parse_app_usage(ptr::null()), Counter::Absent);
        for body in [
            "<string>30</string>",
            "<integer>30</integer>",
            "<dict/>",
            "<array><integer>30</integer></array>",
            "<array><dict/></array>",
            "<array><dict><key>GPUTime</key><integer>3</integer></dict></array>",
        ] {
            assert_eq!(parse(body), Counter::Unexpected, "{body}");
        }
        for value in [
            "<string>30</string>",
            "<integer>-30</integer>",
            "<real>30.5</real>",
            "<true/>",
        ] {
            let body = format!("<array>{}{}</array>", entry(value), two);
            assert_eq!(parse(&body), Counter::Unexpected, "{value}");
        }
    }

    #[test]
    fn several_clients_are_one_process() {
        let first = reading(&[(3, 20, 5), (1, 10, 100), (2, 10, 40)]);
        assert_eq!(first.processes(), Some(2));
        let mut ledger = Ledger::default();
        assert_eq!(
            ledger.update(&first, 10, None, 1_000),
            spent(Some(140), None)
        );
        let second = reading(&[(3, 20, 5), (1, 10, 110), (2, 10, 45)]);
        assert_eq!(
            ledger.update(&second, 10, Some(first.newest()), 1_000),
            spent(Some(155), Some(15))
        );
    }

    #[test]
    fn a_closed_client_leaves_its_time_and_no_spike() {
        let mut ledger = Ledger::default();
        ledger.update(&reading(&[(1, 10, 1_000), (2, 10, 50)]), 10, None, 1_000);
        assert_eq!(
            ledger.update(&reading(&[(2, 10, 60)]), 10, Some(2), 1_000),
            spent(Some(1_060), Some(10))
        );
        // And the last one too.
        assert_eq!(
            ledger.update(&reading(&[]), 10, Some(2), 1_000),
            spent(Some(1_060), Some(0))
        );
    }

    #[test]
    fn a_new_client_counts_from_when_it_opened() {
        let mut ledger = Ledger::default();
        ledger.update(&reading(&[(5, 10, 1_000)]), 10, None, 1_000);
        assert_eq!(
            ledger.update(&reading(&[(5, 10, 1_000), (9, 10, 30)]), 10, Some(5), 1_000),
            spent(Some(1_030), Some(30))
        );
        // One that was already there before belongs to no interval.
        assert_eq!(
            ledger.update(
                &reading(&[(5, 10, 1_000), (7, 10, 8_000), (9, 10, 30)]),
                10,
                Some(9),
                1_000
            ),
            spent(Some(9_030), None)
        );
    }

    /// One client with these queues, at two moments 1000 ns apart: what a
    /// ledger says at the second, which the sum of the machine must repeat.
    fn between(before: &[(u64, u64)], now: &[(u64, u64)]) -> Spent {
        let at = |list_of: &[(u64, u64)]| list(&[&client(1, 10, Counter::Queues(queues(list_of)))]);
        let (before, now) = (at(before), at(now));
        let mut ledger = Ledger::default();
        ledger.update(&before, 10, None, 5_000);
        let spent = ledger.update(&now, 10, Some(1), 6_000);
        let machine = now.used_since(&before, 1_000);
        let row = spent.since_last.and_then(|ns| percent(ns, 1_000, 1));
        assert_eq!(machine, row);
        spent
    }

    #[test]
    fn a_counter_that_goes_back_is_not_measured() {
        // The same submission with less time.
        assert_eq!(between(&[(900, 50)], &[(400, 50)]), spent(Some(400), None));
        // More than a queue made since can have.
        assert_eq!(
            between(&[(9_000, 50)], &[(8_000, 60)]),
            spent(Some(8_000), None)
        );
    }

    #[test]
    fn a_released_queue_leaves_its_time() {
        let made = [(100, 10), (300, 20)];
        // First in or last in, and the other works on or not.
        assert_eq!(between(&made, &[(300, 20)]), spent(Some(400), Some(0)));
        assert_eq!(between(&made, &[(340, 30)]), spent(Some(440), Some(40)));
        assert_eq!(between(&made, &[(100, 10)]), spent(Some(400), Some(0)));
        assert_eq!(between(&made, &[(140, 30)]), spent(Some(440), Some(40)));
        assert_eq!(between(&made, &[]), spent(Some(400), Some(0)));
    }

    #[test]
    fn a_new_queue_counts_from_zero() {
        // Beside another, and in the place of one that went.
        assert_eq!(
            between(&[(300, 20)], &[(300, 20), (70, 30)]),
            spent(Some(370), Some(70))
        );
        assert_eq!(
            between(&[(300, 20)], &[(70, 30)]),
            spent(Some(370), Some(70))
        );
        // It passed the time of the one that went, but that one's neighbour,
        // which has not worked since, cannot be the one that went.
        assert_eq!(
            between(&[(300, 20), (80, 25)], &[(90, 30), (80, 25)]),
            spent(Some(470), Some(90))
        );
    }

    #[test]
    fn queues_that_cannot_be_told_apart_count_the_least() {
        // It could be the same one or another: 40, not 340.
        assert_eq!(
            between(&[(300, 20)], &[(340, 30)]),
            spent(Some(340), Some(40))
        );
        // Only 500 can go on from 400, so 100 has to take 200.
        assert_eq!(
            between(&[(100, 10), (400, 20)], &[(500, 30), (200, 40)]),
            spent(Some(700), Some(200))
        );
    }

    #[test]
    fn queues_that_come_and_go_never_count_too_much() {
        let mut seed = 7u64;
        let mut random = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        // Queues and the time each had in the reading before.
        let mut live: Vec<(Queue, u64)> = Vec::new();
        let mut clock = 0;
        let mut told_apart = 0;
        for _ in 0..2_000 {
            let before: Vec<Queue> = live.iter().map(|&(queue, _)| queue).collect();
            live.iter_mut().for_each(|(queue, seen)| *seen = queue.time);
            for _ in 0..random(5) {
                clock += 1;
                let at = random(live.len() as u64 + 1) as usize;
                match random(3) {
                    0 => live.insert(at, (Queue { time: 0, last: 0 }, 0)),
                    1 if at < live.len() => drop(live.remove(at)),
                    _ if at < live.len() => {
                        live[at].0.time += random(100);
                        live[at].0.last = clock;
                    }
                    _ => {}
                }
            }
            let now: Vec<Queue> = live.iter().map(|&(queue, _)| queue).collect();
            let done: u64 = live.iter().map(|(queue, seen)| queue.time - seen).sum();
            let step = follow(&before, &now, 1_000).unwrap();
            assert!(step.spent <= done, "{before:?} {now:?}");
            assert_eq!(sum(&before) + step.spent, sum(&now) + step.released);
            told_apart += usize::from(step.spent == done);
        }
        assert!(told_apart > 1_500, "{told_apart}");
    }

    #[test]
    fn a_client_that_closes_leaves_the_time_of_every_queue() {
        let queues = Counter::Queues(queues(&[(100, 10), (300, 20)]));
        let mut ledger = Ledger::default();
        ledger.update(&list(&[&client(1, 10, queues)]), 10, None, 1_000);
        let none = reading(&[]);
        assert_eq!(
            ledger.update(&none, 10, Some(1), 2_000),
            spent(Some(400), Some(0))
        );
    }

    #[test]
    fn unknown_is_not_zero() {
        let update = |clients: &Clients| Ledger::default().update(clients, 10, Some(0), 1_000);
        assert_eq!(update(&reading(&[])), spent(Some(0), Some(0)));
        // Someone did not say who it is: it could be this one.
        let nameless = Clients::new(Vec::new(), true, 1);
        assert_eq!(update(&nameless), Spent::default());
        assert_eq!(nameless.processes(), None);
        // A surface has no counter; next to one that has, it takes nothing.
        let surface = client(1, 10, Counter::Absent);
        assert_eq!(update(&list(&[&surface])), Spent::default());
        let device = client(2, 10, time(7));
        assert_eq!(update(&list(&[&surface, &device])), spent(Some(7), Some(7)));
        // A counter that cannot be read leaves the sum unknown.
        let odd = client(3, 10, Counter::Unexpected);
        assert_eq!(update(&list(&[&odd, &device])), Spent::default());
    }

    #[test]
    fn a_counter_that_comes_back_makes_no_spike() {
        for lost in [Counter::Absent, Counter::Unexpected] {
            let mut ledger = Ledger::default();
            ledger.update(&reading(&[(1, 10, 100)]), 10, None, 1_000);
            let gone = list(&[&client(1, 10, lost)]);
            assert_eq!(ledger.update(&gone, 10, Some(1), 1_000), Spent::default());
            assert_eq!(
                ledger.update(&reading(&[(1, 10, 9_000)]), 10, Some(1), 1_000),
                spent(Some(9_000), None)
            );
        }
    }

    #[test]
    fn the_whole_is_the_sum_of_the_clients() {
        let used = |now: &Clients, before: &Clients| now.used_since(before, 1_000);
        // 900 and 800 before; one closes, another opens, a pid is reused.
        let before = reading(&[(1, 10, 900), (2, 20, 800), (3, 30, 5_000)]);
        let now = reading(&[(1, 10, 1_100), (4, 10, 50), (5, 30, 30)]);
        assert_eq!(used(&now, &before), Some(28.0));
        assert_eq!(used(&reading(&[]), &before), Some(0.0));
        // Work of several clients that ends at once stays at all of it.
        let much = reading(&[(1, 10, 1_800), (2, 20, 1_600), (3, 30, 5_000)]);
        assert_eq!(used(&much, &before), Some(100.0));
        // None was there without being seen.
        let seen_late = reading(&[(2, 20, 800), (3, 30, 5_000)]);
        assert_eq!(used(&before, &seen_late), None);
    }

    #[test]
    fn the_whole_is_unknown_when_a_process_is() {
        let first = client(1, 10, time(100));
        let then = client(1, 10, time(200));
        let used = |now: &[&Client], before: &[&Client]| list(now).used_since(&list(before), 1_000);
        assert_eq!(used(&[&then], &[&first]), Some(10.0));
        let nameless = Clients::new(vec![then.clone()], true, 1);
        assert_eq!(nameless.used_since(&list(&[&first]), 1_000), None);
        assert_eq!(list(&[&then]).used_since(&nameless, 1_000), None);
        for lost in [Counter::Absent, Counter::Unexpected] {
            let lost_client = client(1, 10, lost);
            assert_eq!(used(&[&lost_client], &[&first]), None);
            assert_eq!(used(&[&then], &[&lost_client]), None);
        }
        // A surface matters only if its process has nothing else.
        let surface = |pid| client(2, pid, Counter::Absent);
        assert_eq!(used(&[&then, &surface(10)], &[&first]), Some(10.0));
        assert_eq!(used(&[&then, &surface(20)], &[&first]), None);
    }

    #[test]
    fn percent_never_passes_the_whole_gpu() {
        assert_eq!(percent(500, 2_000, 1), Some(25.0));
        assert_eq!(percent(9_000, 2_000, 1), Some(100.0));
        assert_eq!(percent(3_000, 2_000, 2), Some(75.0));
        assert_eq!(percent(9_000, 2_000, 2), Some(100.0));
        assert_eq!(percent(1, 0, 1), None);
    }

    #[test]
    fn repeated_reads_release_everything() {
        let ports = || {
            let (mut names, mut types) = (ptr::null_mut(), ptr::null_mut());
            let (mut count, mut type_count) = (0u32, 0u32);
            // SAFETY: valid out-pointers; both arrays are freed below with the
            // sizes the kernel gave.
            unsafe {
                let task = mach_task_self_;
                assert_eq!(
                    mach_port_names(task, &mut names, &mut count, &mut types, &mut type_count),
                    0
                );
                vm_deallocate(task, names as usize, count as usize * 4);
                vm_deallocate(task, types as usize, type_count as usize * 4);
            }
            count
        };
        unsafe extern "C" {
            static mach_task_self_: u32;
            fn mach_port_names(
                task: u32,
                names: *mut *mut u32,
                count: *mut u32,
                types: *mut *mut u32,
                type_count: *mut u32,
            ) -> c_int;
            fn vm_deallocate(task: u32, address: usize, size: usize) -> c_int;
        }
        clients();
        let before = ports();
        for _ in 0..50 {
            clients();
        }
        // Other tests open ports of their own meanwhile, but not one for each
        // of the clients read here.
        assert!(ports() < before + 50, "registry objects are kept");
    }

    #[test]
    fn this_macs_gpu_reads_within_its_limits() {
        if let Some(clients) = clients() {
            assert!(clients.gpus > 0);
            assert!(clients.list.is_sorted_by_key(|client| client.pid));
        }
    }
}
