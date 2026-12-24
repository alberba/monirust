//! Per-process network byte counters, read from Apple's private
//! `NetworkStatistics.framework`.
//!
//! macOS publishes no public per-process network counter. Activity Monitor
//! and `nettop` read one through `NetworkStatistics.framework`, a private
//! framework whose C API is not in any public header. We load it at runtime
//! with `dlopen`/`dlsym` instead of linking it, resolve every function and
//! key symbol defensively, and return `None` from [`NetworkStatistics::new`]
//! if the framework or any required symbol is missing. The Network view then
//! falls back to machine-wide totals from [`sys::network_totals`] and shows "—"
//! in the per-process columns instead of failing or making a partial call.
//!
//! The manager exists only while the Network view is visible; dropping
//! [`NetworkStatistics`] marks the shared state dead, destroys the manager and
//! releases its queue, so callbacks cannot touch a destroyed manager or keep
//! work running in the background.
//!
//! Without root, a manager reports only the sockets of the current user.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, Mutex, OnceLock};

use block2::RcBlock;
use libc::pid_t;

use crate::sys::{self, Identity};

const FRAMEWORK_PATH: &CStr =
    c"/System/Library/PrivateFrameworks/NetworkStatistics.framework/Versions/A/NetworkStatistics";
const FRAMEWORK_FALLBACK_PATH: &CStr =
    c"/System/Library/PrivateFrameworks/NetworkStatistics.framework/NetworkStatistics";
/// Longest a sample waits on the main thread for the framework's update
/// completion before giving up and tearing the manager down. Normal queries
/// finish in a few milliseconds; the timeout is generous for a loaded machine
/// while keeping a stalled framework from freezing the UI for seconds.
const QUERY_TIMEOUT_NS: i64 = 250_000_000;
/// `kCFNumberSInt64Type` from `<CoreFoundation/CFNumber.h>`.
const CF_NUMBER_SINT64_TYPE: isize = 4;
const DISPATCH_TIME_NOW: u64 = 0;

#[repr(C)]
struct CfAllocator(());
#[repr(C)]
struct NStatManager(());
#[repr(C)]
struct NStatSource(());

type ManagerCreate = unsafe extern "C" fn(
    allocator: *const CfAllocator,
    queue: *mut c_void,
    source_block: *mut c_void,
) -> *mut NStatManager;
type ManagerDestroy = unsafe extern "C" fn(manager: *mut NStatManager);
type ManagerAddAll = unsafe extern "C" fn(manager: *mut NStatManager);
type ManagerQueryUpdate = unsafe extern "C" fn(manager: *mut NStatManager, completion: *mut c_void);
type SourceSetBlock = unsafe extern "C" fn(source: *mut NStatSource, block: *mut c_void);
type SourceQueryDescription = unsafe extern "C" fn(source: *mut NStatSource);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(value: *const c_void) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> u8;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_sync(queue: *mut c_void, block: *mut c_void);
    fn dispatch_release(object: *mut c_void);
    fn dispatch_semaphore_create(value: isize) -> *mut c_void;
    fn dispatch_semaphore_signal(semaphore: *mut c_void) -> isize;
    fn dispatch_semaphore_wait(semaphore: *mut c_void, timeout: u64) -> isize;
    fn dispatch_time(when: u64, delta: i64) -> u64;
}

struct Api {
    _handle: *mut c_void,
    create: ManagerCreate,
    destroy: ManagerDestroy,
    add_tcp: ManagerAddAll,
    add_udp: ManagerAddAll,
    query_update: ManagerQueryUpdate,
    set_description: SourceSetBlock,
    set_counts: SourceSetBlock,
    set_removed: SourceSetBlock,
    query_description: SourceQueryDescription,
    key_pid: usize,
    key_rx: usize,
    key_tx: usize,
}

// The function pointers and CFString addresses are immutable process-lifetime
// values; the dlopen handle is never closed.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn load() -> Option<Api> {
        // SAFETY: both paths are NUL-terminated C strings and RTLD flags are
        // plain libc constants. Loading a missing framework returns null.
        #[expect(clippy::disallowed_methods, reason = "a framework of macOS")]
        let handle = unsafe {
            let first = libc::dlopen(FRAMEWORK_PATH.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if first.is_null() {
                libc::dlopen(
                    FRAMEWORK_FALLBACK_PATH.as_ptr(),
                    libc::RTLD_LAZY | libc::RTLD_LOCAL,
                )
            } else {
                first
            }
        };
        if handle.is_null() {
            return None;
        }
        // Every required function and key must resolve; a partial API is
        // treated as unavailable so no function is called without its symbols.
        Some(Api {
            _handle: handle,
            create: load_fn(handle, c"NStatManagerCreate")?,
            destroy: load_fn(handle, c"NStatManagerDestroy")?,
            add_tcp: load_fn(handle, c"NStatManagerAddAllTCP")?,
            add_udp: load_fn(handle, c"NStatManagerAddAllUDP")?,
            query_update: load_fn(handle, c"NStatManagerQueryAllSourcesUpdate")?,
            set_description: load_fn(handle, c"NStatSourceSetDescriptionBlock")?,
            set_counts: load_fn(handle, c"NStatSourceSetCountsBlock")?,
            set_removed: load_fn(handle, c"NStatSourceSetRemovedBlock")?,
            query_description: load_fn(handle, c"NStatSourceQueryDescription")?,
            key_pid: load_key(handle, c"kNStatSrcKeyPID")?,
            key_rx: load_key(handle, c"kNStatSrcKeyRxBytes")?,
            key_tx: load_key(handle, c"kNStatSrcKeyTxBytes")?,
        })
    }
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(Api::load).as_ref()
}

fn load_fn<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: `handle` is from dlopen and `name` is NUL-terminated.
    let pointer = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the symbol's type is the C function pointer the caller asks
    // for; the framework is loaded once for the process lifetime.
    Some(unsafe { std::mem::transmute_copy(&pointer) })
}

fn load_key(handle: *mut c_void, name: &CStr) -> Option<usize> {
    // SAFETY: the key symbol is exported as a CFStringRef variable; we only
    // dereference it after confirming the symbol exists.
    let slot = unsafe { libc::dlsym(handle, name.as_ptr()) }.cast::<*const c_void>();
    if slot.is_null() {
        return None;
    }
    let key = unsafe { *slot };
    (!key.is_null()).then_some(key as usize)
}

/// Cumulative traffic of one tracked process, with the identity it had when
/// the counters were read so a reused PID is never credited with another
/// process's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTraffic {
    pub pid: pid_t,
    pub identity: Identity,
    pub sent: u64,
    pub received: u64,
}

struct SourceEntry {
    pid: Option<pid_t>,
    identity: Option<Identity>,
    sent: u64,
    received: u64,
    has_counts: bool,
    active: bool,
}

#[derive(Default)]
struct Shared {
    alive: bool,
    /// Live socket sources keyed by their opaque `NStatSourceRef` address.
    sources: HashMap<usize, SourceEntry>,
    /// Traffic of sources that closed while the manager was alive, kept so a
    /// process's totals do not drop when one connection ends.
    closed: HashMap<(pid_t, Identity), (u64, u64)>,
}

fn cf_number(value: *const c_void) -> Option<u64> {
    if value.is_null() {
        return None;
    }
    // SAFETY: non-null CF object; checking its type before the cast.
    let is_number = unsafe { CFGetTypeID(value) == CFNumberGetTypeID() };
    if !is_number {
        return None;
    }
    let mut number = 0i64;
    // SAFETY: `number` is an i64 out-buffer and the value is a CFNumber.
    let ok = unsafe {
        CFNumberGetValue(
            value,
            CF_NUMBER_SINT64_TYPE,
            (&raw mut number).cast::<c_void>(),
        )
    };
    (ok != 0 && number >= 0).then_some(number as u64)
}

fn cf_pid(value: *const c_void) -> Option<pid_t> {
    let pid = cf_number(value)?;
    pid_t::try_from(pid).ok().filter(|&pid| pid >= 0)
}

unsafe fn dictionary_value(dictionary: *const c_void, key: usize) -> *const c_void {
    if dictionary.is_null() || key == 0 {
        return std::ptr::null();
    }
    // SAFETY: both are CFDictionaryRef/CFStringRef owned by the framework for
    // the duration of the callback.
    unsafe { CFDictionaryGetValue(dictionary, key as *const c_void) }
}

struct Semaphore(*mut c_void);

impl Semaphore {
    fn new() -> Option<Arc<Self>> {
        // SAFETY: plain libdispatch allocation.
        let semaphore = unsafe { dispatch_semaphore_create(0) };
        (!semaphore.is_null()).then(|| Arc::new(Semaphore(semaphore)))
    }
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        // SAFETY: this is the last reference; dispatch objects use release.
        unsafe { dispatch_release(self.0) };
    }
}

// The pointer is an opaque dispatch object that is safe to signal and wait
// from any thread.
unsafe impl Send for Semaphore {}
unsafe impl Sync for Semaphore {}

/// A live NetworkStatistics manager, created only while the Network view is
/// visible.
pub struct NetworkStatistics {
    api: &'static Api,
    manager: *mut NStatManager,
    queue: *mut c_void,
    shared: Arc<Mutex<Shared>>,
    _source_block: RcBlock<dyn Fn(*mut c_void)>,
    /// Completion blocks of timed-out queries, kept alive until teardown so a
    /// late framework invocation never touches a freed block or semaphore.
    pending: Vec<RcBlock<dyn Fn()>>,
    broken: bool,
    timeout_ns: i64,
}

impl NetworkStatistics {
    /// Loads the framework and starts watching TCP and UDP sources. Returns
    /// `None`, without calling into the framework, when any symbol is missing
    /// or the manager cannot be created.
    pub fn new() -> Option<Self> {
        Self::start(api()?, QUERY_TIMEOUT_NS)
    }

    fn start(api: &'static Api, timeout_ns: i64) -> Option<Self> {
        // SAFETY: plain libdispatch serial queue creation.
        let queue =
            unsafe { dispatch_queue_create(c"monirust.network".as_ptr(), std::ptr::null()) };
        if queue.is_null() {
            return None;
        }
        let shared = Arc::new(Mutex::new(Shared {
            alive: true,
            ..Shared::default()
        }));
        let source_shared = Arc::clone(&shared);
        let source_block = RcBlock::new(move |source: *mut c_void| {
            RegisterSource::source_added(api, &source_shared, source);
        });
        // SAFETY: the queue and heap block pointers are valid and the block
        // has the one-argument signature the framework expects.
        let manager = unsafe {
            (api.create)(
                std::ptr::null(),
                queue,
                RcBlock::as_ptr(&source_block).cast::<c_void>(),
            )
        };
        if manager.is_null() {
            // SAFETY: the queue was created above and the manager was not.
            unsafe { dispatch_release(queue) };
            return None;
        }
        // SAFETY: plain C calls on the new manager.
        unsafe {
            (api.add_tcp)(manager);
            (api.add_udp)(manager);
        }
        Some(NetworkStatistics {
            api,
            manager,
            queue,
            shared,
            _source_block: source_block,
            pending: Vec::new(),
            broken: false,
            timeout_ns,
        })
    }

    /// Queries all sources and returns cumulative per-process traffic.
    /// `None` means the manager failed or timed out; the caller should drop it
    /// and fall back to "—" until a later retry.
    pub fn sample(&mut self) -> Option<Vec<ProcessTraffic>> {
        if self.broken {
            return None;
        }
        let semaphore = Semaphore::new()?;
        let signal = Arc::clone(&semaphore);
        let completion = RcBlock::new(move || {
            // SAFETY: `signal` keeps the dispatch semaphore alive.
            unsafe { dispatch_semaphore_signal(signal.0) };
        });
        // SAFETY: the manager and completion block are valid for the call.
        unsafe {
            (self.api.query_update)(self.manager, RcBlock::as_ptr(&completion).cast::<c_void>());
            let timeout = dispatch_time(DISPATCH_TIME_NOW, self.timeout_ns);
            if dispatch_semaphore_wait(semaphore.0, timeout) != 0 {
                self.pending.push(completion);
                self.broken = true;
                return None;
            }
        }
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !shared.alive {
            return None;
        }
        // Drop traffic recorded for processes that have exited or whose PID
        // was reused.
        prune_closed(&mut shared.closed, |pid, identity| {
            sys::identity(pid) == Some(identity)
        });
        let mut traffic = aggregate(&shared);
        traffic.sort_by_key(|entry| (entry.pid, entry.identity.unique_id));
        Some(traffic)
    }
}

impl Drop for NetworkStatistics {
    fn drop(&mut self) {
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            shared.alive = false;
            shared.sources.clear();
            shared.closed.clear();
        }
        // Wait for the serial queue to drain any callback already running or
        // queued; callbacks that arrive later see `alive == false` and return
        // without touching the manager. Only then is it safe to destroy it.
        let empty = RcBlock::new(|| {});
        // SAFETY: the queue is still alive and the block is valid for the
        // synchronous call.
        unsafe { dispatch_sync(self.queue, RcBlock::as_ptr(&empty).cast::<c_void>()) };
        // SAFETY: the manager and queue are still owned by this value, and no
        // callback block dereferences either of them (blocks only hold the
        // shared state and check `alive`).
        unsafe {
            (self.api.destroy)(self.manager);
            dispatch_release(self.queue);
        }
    }
}

struct RegisterSource;

impl RegisterSource {
    fn source_added(api: &'static Api, shared: &Arc<Mutex<Shared>>, source: *mut c_void) {
        if source.is_null() {
            return;
        }
        let source_ptr = source.cast::<NStatSource>();
        let key = source as usize;
        {
            let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
            if !state.alive {
                return;
            }
            state.sources.insert(
                key,
                SourceEntry {
                    pid: None,
                    identity: None,
                    sent: 0,
                    received: 0,
                    has_counts: false,
                    active: true,
                },
            );
        }
        let description = {
            let shared = Arc::clone(shared);
            RcBlock::new(move |dictionary: *mut c_void| {
                let pid = cf_pid(unsafe { dictionary_value(dictionary, api.key_pid) });
                let Some(pid) = pid else {
                    return;
                };
                let identity = sys::identity(pid);
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !state.alive {
                    return;
                }
                let entry = state.sources.entry(key).or_insert(SourceEntry {
                    pid: None,
                    identity: None,
                    sent: 0,
                    received: 0,
                    has_counts: false,
                    active: true,
                });
                if entry.pid != Some(pid) || entry.identity.is_none() {
                    entry.pid = Some(pid);
                    entry.identity = identity;
                }
            })
        };
        let counts = {
            let shared = Arc::clone(shared);
            RcBlock::new(move |dictionary: *mut c_void| {
                let sent = cf_number(unsafe { dictionary_value(dictionary, api.key_tx) });
                let received = cf_number(unsafe { dictionary_value(dictionary, api.key_rx) });
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !state.alive {
                    return;
                }
                let entry = state.sources.entry(key).or_insert(SourceEntry {
                    pid: None,
                    identity: None,
                    sent: 0,
                    received: 0,
                    has_counts: false,
                    active: true,
                });
                if let Some(sent) = sent {
                    entry.sent = sent;
                }
                if let Some(received) = received {
                    entry.received = received;
                }
                entry.has_counts = sent.is_some() || received.is_some();
            })
        };
        let removed = {
            let shared = Arc::clone(shared);
            RcBlock::new(move |_: *mut c_void| {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !state.alive {
                    return;
                }
                if let Some(entry) = state.sources.remove(&key)
                    && let (Some(pid), Some(identity)) = (entry.pid, entry.identity)
                    && entry.has_counts
                {
                    let total = state.closed.entry((pid, identity)).or_insert((0, 0));
                    total.0 = total.0.saturating_add(entry.sent);
                    total.1 = total.1.saturating_add(entry.received);
                }
            })
        };
        // SAFETY: the source is live during the callback, and each heap block
        // is copied by the framework for the source's lifetime.
        unsafe {
            (api.set_description)(source_ptr, RcBlock::as_ptr(&description).cast::<c_void>());
            (api.set_counts)(source_ptr, RcBlock::as_ptr(&counts).cast::<c_void>());
            (api.set_removed)(source_ptr, RcBlock::as_ptr(&removed).cast::<c_void>());
            (api.query_description)(source_ptr);
        }
    }
}

fn prune_closed(
    closed: &mut HashMap<(pid_t, Identity), (u64, u64)>,
    is_alive: impl Fn(pid_t, Identity) -> bool,
) {
    closed.retain(|&(pid, identity), _| is_alive(pid, identity));
}

fn aggregate(shared: &Shared) -> Vec<ProcessTraffic> {
    let mut totals: HashMap<(pid_t, Identity), (u64, u64)> = HashMap::new();
    for entry in shared.sources.values() {
        if !entry.active || !entry.has_counts {
            continue;
        }
        let (Some(pid), Some(identity)) = (entry.pid, entry.identity) else {
            continue;
        };
        let total = totals.entry((pid, identity)).or_insert((0, 0));
        total.0 = total.0.saturating_add(entry.sent);
        total.1 = total.1.saturating_add(entry.received);
    }
    for (&(pid, identity), &(sent, received)) in &shared.closed {
        let total = totals.entry((pid, identity)).or_insert((0, 0));
        total.0 = total.0.saturating_add(sent);
        total.1 = total.1.saturating_add(received);
    }
    totals
        .into_iter()
        .map(|((pid, identity), (sent, received))| ProcessTraffic {
            pid,
            identity,
            sent,
            received,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: pid_t, id: u64, sent: u64, received: u64, active: bool) -> SourceEntry {
        SourceEntry {
            pid: Some(pid),
            identity: Some(Identity {
                unique_id: id,
                version: 1,
            }),
            sent,
            received,
            has_counts: true,
            active,
        }
    }

    #[test]
    fn sums_sources_per_pid_identity_and_keeps_closed_traffic() {
        let mut shared = Shared {
            alive: true,
            ..Shared::default()
        };
        shared.sources.insert(1, entry(10, 100, 5, 7, true));
        shared.sources.insert(2, entry(10, 100, 3, 4, true));
        shared.sources.insert(3, entry(10, 200, 50, 60, true));
        shared.sources.insert(4, entry(10, 200, 99, 99, false));
        shared.sources.insert(
            5,
            SourceEntry {
                pid: Some(11),
                identity: None,
                sent: 1,
                received: 2,
                has_counts: true,
                active: true,
            },
        );
        shared.closed.insert(
            (
                10,
                Identity {
                    unique_id: 100,
                    version: 1,
                },
            ),
            (2, 3),
        );
        let mut traffic = aggregate(&shared);
        traffic.sort_by_key(|t| (t.pid, t.identity.unique_id));
        assert_eq!(
            traffic,
            [
                ProcessTraffic {
                    pid: 10,
                    identity: Identity {
                        unique_id: 100,
                        version: 1
                    },
                    sent: 10,
                    received: 14,
                },
                ProcessTraffic {
                    pid: 10,
                    identity: Identity {
                        unique_id: 200,
                        version: 1
                    },
                    sent: 50,
                    received: 60,
                },
            ]
        );
    }

    #[test]
    fn missing_symbols_are_not_loaded() {
        // SAFETY: `dlopen` with a null path returns the handle of the running
        // executable, which never defines these private symbols.
        let handle = unsafe { libc::dlopen(std::ptr::null(), libc::RTLD_LAZY) };
        assert!(!handle.is_null());
        assert!(load_key(handle, c"__monirust_missing_key__").is_none());
        type Fn = unsafe extern "C" fn();
        assert!(load_fn::<Fn>(handle, c"__monirust_missing_fn__").is_none());
    }

    #[test]
    fn prunes_closed_traffic_when_a_pid_exits_or_is_reused() {
        let mut closed = HashMap::new();
        let pid = std::process::id() as pid_t;
        let live = sys::identity(pid).expect("own identity");
        closed.insert((pid, live), (10, 20));
        closed.insert(
            (
                pid,
                Identity {
                    unique_id: live.unique_id + 1,
                    ..live
                },
            ),
            (30, 40),
        );
        closed.insert(
            (
                999_999,
                Identity {
                    unique_id: 1,
                    version: 1,
                },
            ),
            (50, 60),
        );
        prune_closed(&mut closed, |pid, identity| {
            sys::identity(pid) == Some(identity)
        });
        assert_eq!(closed.len(), 1);
        assert_eq!(closed.get(&(pid, live)), Some(&(10, 20)));
    }

    #[test]
    fn timeout_returns_none_quickly_and_teardown_destroys_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static QUERIES: AtomicUsize = AtomicUsize::new(0);
        static DESTROYS: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C" fn create(
            _: *const CfAllocator,
            _: *mut c_void,
            _: *mut c_void,
        ) -> *mut NStatManager {
            Box::into_raw(Box::new(0u8)).cast::<NStatManager>()
        }
        unsafe extern "C" fn destroy(manager: *mut NStatManager) {
            DESTROYS.fetch_add(1, Ordering::SeqCst);
            // SAFETY: `manager` came from `create` above.
            drop(unsafe { Box::from_raw(manager.cast::<u8>()) });
        }
        unsafe extern "C" fn add(_: *mut NStatManager) {}
        unsafe extern "C" fn query_update(_: *mut NStatManager, _: *mut c_void) {
            QUERIES.fetch_add(1, Ordering::SeqCst);
            // Intentionally never call the completion: simulates a stalled
            // framework query.
        }
        unsafe extern "C" fn set_block(_: *mut NStatSource, _: *mut c_void) {}
        unsafe extern "C" fn query_description(_: *mut NStatSource) {}

        let api: &'static Api = Box::leak(Box::new(Api {
            _handle: std::ptr::null_mut(),
            create,
            destroy,
            add_tcp: add,
            add_udp: add,
            query_update,
            set_description: set_block,
            set_counts: set_block,
            set_removed: set_block,
            query_description,
            key_pid: 0,
            key_rx: 0,
            key_tx: 0,
        }));
        let started = std::time::Instant::now();
        let mut stats = NetworkStatistics::start(api, 5_000_000).expect("fake manager");
        assert!(stats.sample().is_none(), "timeout returns no snapshot");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(QUERIES.load(Ordering::SeqCst), 1);
        // A timed-out manager stays broken until the caller drops it.
        assert!(stats.sample().is_none());
        assert_eq!(QUERIES.load(Ordering::SeqCst), 1);
        drop(stats);
        assert_eq!(DESTROYS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn loads_defensively_and_degrades_without_the_framework() {
        // On a macOS without the framework or any required symbol, `new`
        // returns None cleanly. When it exists, creating and sampling works
        // and dropping releases the manager.
        if let Some(mut stats) = NetworkStatistics::new() {
            let traffic = stats.sample().expect("sample from loaded framework");
            for entry in traffic {
                assert!(entry.pid >= 0);
            }
            // Give source descriptions a moment to arrive, then sample again.
            std::thread::sleep(std::time::Duration::from_millis(50));
            let second = stats.sample().expect("second sample from loaded framework");
            for entry in second {
                assert!(entry.pid >= 0);
            }
        }
    }
}
