//! Thin safe wrappers over the macOS process and host APIs (libproc, mach,
//! sysctl).
//!
//! Everything here works without root. For processes owned by another user
//! the kernel refuses [`usage`], so callers must treat it as optional.

use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, size_of};

use libc::{c_int, pid_t};

unsafe extern "C" {
    /// Private libSystem call: the process macOS holds responsible for `pid`
    /// (e.g. the app that owns an XPC service spawned by launchd).
    fn responsibility_get_pid_responsible_for_pid(pid: pid_t) -> pid_t;

    // Declared here because `libc` deprecates its mach bindings.
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
    fn host_statistics64(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
}

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

/// `PROC_PIDUNIQIDENTIFIERINFO`, from xnu's private `proc_info_private.h`.
const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;

/// `struct proc_uniqidentifierinfo` from the same header.
#[repr(C)]
struct UniqIdentifierInfo {
    uuid: [u8; 16],
    unique_id: u64,
    parent_unique_id: u64,
    id_version: i32,
    reserved2: u32,
    reserved3: u64,
    reserved4: u64,
}

/// `struct vm_statistics64` from `<mach/vm_statistics.h>`.
#[repr(C)]
#[derive(Default)]
struct VmStatistics64 {
    free_count: u32,
    active_count: u32,
    inactive_count: u32,
    wire_count: u32,
    zero_fill_count: u64,
    reactivations: u64,
    pageins: u64,
    pageouts: u64,
    faults: u64,
    cow_faults: u64,
    lookups: u64,
    hits: u64,
    purges: u64,
    purgeable_count: u32,
    speculative_count: u32,
    decompressions: u64,
    compressions: u64,
    swapins: u64,
    swapouts: u64,
    compressor_page_count: u32,
    throttled_count: u32,
    external_page_count: u32,
    internal_page_count: u32,
    total_uncompressed_pages_in_compressor: u64,
}

const HOST_CPU_LOAD_INFO: c_int = 3;
const HOST_VM_INFO64: c_int = 4;

/// Identity fields readable for every process, whoever owns it.
pub struct ShortInfo {
    pub ppid: pid_t,
    pub uid: u32,
    /// Kernel process name, cut at 15 bytes.
    pub name: String,
    /// Wall-clock start time, in nanoseconds since the Unix epoch, when the
    /// kernel discloses it.
    pub start_ns: Option<u64>,
    /// Exited but not yet reaped by its parent.
    pub zombie: bool,
}

/// Tells one process apart from any other, for every process, whoever owns
/// it. Cheap enough to read on every sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Unique for the whole boot session, so a reused pid gets a new one.
    pub unique_id: u64,
    /// Changes when the process calls `exec`, so a new program image in the
    /// same process reads as a different process.
    pub version: i32,
}

/// Resource counters; only readable for the current user's processes.
pub struct Usage {
    /// Cumulative user + system CPU time, in nanoseconds.
    pub cpu_ns: u64,
    /// Physical footprint in bytes (Activity Monitor's "Memory" column).
    pub footprint: u64,
    /// Start time on the [`now_ns`] clock.
    pub start_ns: u64,
}

/// Fills `buf` with the pids of all running processes.
pub fn list_pids(buf: &mut Vec<pid_t>) {
    // SAFETY: a null buffer asks only for the current process count.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // Headroom for processes spawned between the two calls.
    let capacity = usize::try_from(count).unwrap_or(0) + 64;
    buf.clear();
    buf.resize(capacity, 0);
    let bytes = c_int::try_from(capacity * size_of::<pid_t>()).unwrap_or(c_int::MAX);
    // SAFETY: `buf` owns `bytes` writable bytes.
    let written = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast::<c_void>(), bytes) };
    buf.truncate(usize::try_from(written).unwrap_or(0).min(capacity));
}

/// Reads a fixed-size `proc_pidinfo` flavor into `T`.
///
/// # Safety
///
/// `T` must match the layout the kernel writes for `flavor`.
unsafe fn pid_info<T>(pid: pid_t, flavor: c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let size = size_of::<T>() as c_int;
    // SAFETY: the buffer is exactly `size` bytes of writable memory.
    let written =
        unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast::<c_void>(), size) };
    // SAFETY: the kernel filled the whole struct, which the caller vouches
    // is valid for any bit pattern it writes.
    (written == size).then(|| unsafe { info.assume_init() })
}

pub fn short_info(pid: pid_t) -> Option<ShortInfo> {
    // `PROC_PIDTBSDINFO` carries the start time but the kernel only discloses
    // it for the current user's processes; `PROC_PIDT_SHORTBSDINFO` works for
    // every process, and sysctl supplies the start time as a fallback.
    if let Some(info) = unsafe { pid_info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO) } {
        // SAFETY: `pbi_comm` is a NUL-terminated C string inside the struct.
        let name = unsafe { CStr::from_ptr(info.pbi_comm.as_ptr()) };
        return Some(ShortInfo {
            ppid: info.pbi_ppid as pid_t,
            uid: info.pbi_uid,
            name: name.to_string_lossy().into_owned(),
            start_ns: Some(start_ns(info.pbi_start_tvsec, info.pbi_start_tvusec)),
            zombie: info.pbi_status == libc::SZOMB,
        });
    }
    // SAFETY: `proc_bsdshortinfo` is the layout of this flavor.
    let info = unsafe { pid_info::<libc::proc_bsdshortinfo>(pid, libc::PROC_PIDT_SHORTBSDINFO)? };
    // SAFETY: `pbsi_comm` is a NUL-terminated C string inside the struct.
    let name = unsafe { CStr::from_ptr(info.pbsi_comm.as_ptr()) };
    Some(ShortInfo {
        ppid: info.pbsi_ppid as pid_t,
        uid: info.pbsi_uid,
        name: name.to_string_lossy().into_owned(),
        start_ns: sysctl_start_ns(pid),
        zombie: info.pbsi_status == libc::SZOMB,
    })
}

fn start_ns(sec: u64, usec: u64) -> u64 {
    sec.saturating_mul(1_000_000_000)
        .saturating_add(usec.saturating_mul(1_000))
}

/// Start time of `pid` from `KERN_PROC_PID`, readable for every process.
/// The kernel's `kinfo_proc` begins with `p_starttime`, a `timeval`.
fn sysctl_start_ns(pid: pid_t) -> Option<u64> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = [0u8; 1024];
    let mut len = buf.len();
    // SAFETY: `mib` is four ints and `buf` is `len` writable bytes.
    let status = unsafe {
        libc::sysctl(
            mib.as_ptr().cast_mut(),
            mib.len() as u32,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || len < size_of::<libc::timeval>() {
        return None;
    }
    // SAFETY: `kinfo_proc` starts with `p_starttime`, and the kernel wrote at
    // least one timeval into `buf`.
    let start = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<libc::timeval>()) };
    let sec = u64::try_from(start.tv_sec).ok()?;
    let usec = u64::try_from(start.tv_usec).ok()?;
    Some(start_ns(sec, usec))
}

/// `None` once the process has exited.
pub fn identity(pid: pid_t) -> Option<Identity> {
    // SAFETY: `UniqIdentifierInfo` is the layout of this flavor.
    let info = unsafe { pid_info::<UniqIdentifierInfo>(pid, PROC_PIDUNIQIDENTIFIERINFO)? };
    Some(Identity {
        unique_id: info.unique_id,
        version: info.id_version,
    })
}

/// Absolute path of the process executable.
pub fn path(pid: pid_t) -> Option<String> {
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` is writable for its whole length.
    let len =
        unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast::<c_void>(), buf.len() as u32) };
    let len = usize::try_from(len).ok().filter(|&len| len > 0)?;
    Some(String::from_utf8_lossy(&buf[..len]).into_owned())
}

pub fn usage(pid: pid_t) -> Option<Usage> {
    let mut info = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the buffer matches the layout the V4 flavor writes.
    let status = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    if status != 0 {
        return None;
    }
    // SAFETY: the call succeeded, so the struct is initialised.
    let info = unsafe { info.assume_init() };
    Some(Usage {
        cpu_ns: ticks_to_ns(info.ri_user_time.saturating_add(info.ri_system_time)),
        footprint: info.ri_phys_footprint,
        start_ns: ticks_to_ns(info.ri_proc_start_abstime),
    })
}

/// The process macOS holds responsible for `pid`, when it is another process.
pub fn responsible_pid(pid: pid_t) -> Option<pid_t> {
    // SAFETY: takes a pid by value and returns a pid or a negative error.
    let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid) };
    (responsible > 0 && responsible != pid).then_some(responsible)
}

/// Whether the process macOS holds responsible for `pid` still exists. A
/// process responsible for itself (an app main process, a launchd job, an
/// `ssh-agent`) counts as alive; an unreadable answer does too, so nothing is
/// mistaken for an orphan.
pub fn responsible_alive(pid: pid_t) -> bool {
    // SAFETY: takes a pid by value and returns a pid or a negative error.
    let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid) };
    if responsible <= 0 || responsible == pid {
        return true;
    }
    process_exists(responsible)
}

fn process_exists(pid: pid_t) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn current_uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

fn passwd_string(
    uid: u32,
    field: impl FnOnce(&libc::passwd) -> *const libc::c_char,
) -> Option<String> {
    let mut passwd = MaybeUninit::<libc::passwd>::zeroed();
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: `passwd` and `buf` are writable, and their sizes match.
    let status = unsafe {
        libc::getpwuid_r(
            uid as libc::uid_t,
            passwd.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return None;
    }
    // SAFETY: the call succeeded and filled `passwd`.
    let passwd = unsafe { passwd.assume_init() };
    let pointer = field(&passwd);
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the field is a NUL-terminated C string owned by the buffer.
    let value = unsafe { CStr::from_ptr(pointer) };
    Some(value.to_string_lossy().into_owned())
}

/// Login name for `uid`, if the user database knows it.
pub fn user_name(uid: u32) -> Option<String> {
    passwd_string(uid, |passwd| passwd.pw_name)
}

/// Home directory for `uid` from the user database, not from `$HOME`.
pub fn home_dir(uid: u32) -> Option<String> {
    passwd_string(uid, |passwd| passwd.pw_dir).filter(|home| !home.is_empty())
}

/// Command-line arguments of `pid`, or `None` when the kernel refuses them.
pub fn arguments(pid: pid_t) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0usize;
    // SAFETY: `mib` is an array of three ints and a null buffer asks for size.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || size <= size_of::<i32>() || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let mut written = size;
    // SAFETY: `buf` has `size` writable bytes.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut written,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    buf.truncate(written.min(buf.len()));
    parse_procargs2(&buf)
}

/// Parses a `KERN_PROCARGS2` buffer: the argument count, the executable path,
/// then that many NUL-terminated arguments.
fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let header: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let argc = usize::try_from(i32::from_ne_bytes(header)).ok()?;
    let mut pos = 4;
    while pos < buf.len() && buf[pos] != 0 {
        pos += 1;
    }
    if pos >= buf.len() {
        return None;
    }
    while pos < buf.len() && buf[pos] == 0 {
        pos += 1;
    }
    let mut args = Vec::with_capacity(argc.min(4096));
    for _ in 0..argc {
        if pos >= buf.len() {
            break;
        }
        let start = pos;
        while pos < buf.len() && buf[pos] != 0 {
            pos += 1;
        }
        args.push(String::from_utf8_lossy(&buf[start..pos]).into_owned());
        pos = (pos + 1).min(buf.len());
    }
    (args.len() == argc).then_some(args)
}

/// Why a signal was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalError {
    /// The process exited, or its pid now belongs to another process.
    Gone,
    /// It belongs to another user; only root may signal it.
    Denied,
    Other(c_int),
}

/// Sends `signal` to `pid`, but only if it is still the process `expected`
/// identifies, so a pid reused while a confirmation dialog was open is safe.
pub fn signal(pid: pid_t, expected: Identity, signal: c_int) -> Result<(), SignalError> {
    // Never kernel_task or launchd: losing either takes the system down.
    if pid <= 1 {
        return Err(SignalError::Denied);
    }
    if identity(pid) != Some(expected) {
        return Err(SignalError::Gone);
    }
    // SAFETY: plain syscall with integer arguments.
    if unsafe { libc::kill(pid, signal) } == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Err(SignalError::Gone),
        Some(libc::EPERM) => Err(SignalError::Denied),
        Some(code) => Err(SignalError::Other(code)),
        None => Err(SignalError::Other(0)),
    }
}

/// Monotonic clock in nanoseconds.
pub fn now_ns() -> u64 {
    // SAFETY: no arguments, cannot fail.
    ticks_to_ns(unsafe { mach_absolute_time() })
}

/// Converts mach ticks to nanoseconds (they differ on Apple Silicon).
fn ticks_to_ns(ticks: u64) -> u64 {
    use std::sync::OnceLock;
    static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
    let (numer, denom) = *TIMEBASE.get_or_init(|| {
        let mut info = Timebase { numer: 0, denom: 0 };
        // SAFETY: `info` is a valid out-pointer.
        unsafe { mach_timebase_info(&mut info) };
        (u64::from(info.numer.max(1)), u64::from(info.denom.max(1)))
    });
    (u128::from(ticks) * u128::from(numer) / u128::from(denom)) as u64
}

fn host() -> u32 {
    use std::sync::OnceLock;
    // Each call to mach_host_self adds a port reference, so ask once.
    static HOST: OnceLock<u32> = OnceLock::new();
    // SAFETY: no arguments, cannot fail.
    *HOST.get_or_init(|| unsafe { mach_host_self() })
}

/// Cumulative CPU ticks of the whole machine since boot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTicks {
    pub user: u32,
    pub system: u32,
    pub idle: u32,
    pub nice: u32,
}

pub fn cpu_ticks() -> Option<CpuTicks> {
    let mut ticks = [0u32; 4];
    let mut count = ticks.len() as u32;
    // SAFETY: `ticks` holds `count` 32-bit integers, the size of
    // `host_cpu_load_info`.
    let status = unsafe {
        host_statistics(
            host(),
            HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr().cast::<c_int>(),
            &mut count,
        )
    };
    (status == 0).then_some(CpuTicks {
        user: ticks[0],
        system: ticks[1],
        idle: ticks[2],
        nice: ticks[3],
    })
}

/// Machine-wide memory figures in bytes, computed the way Activity Monitor
/// does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryStats {
    pub physical: u64,
    /// App memory + wired + compressed.
    pub used: u64,
    /// File-backed and purgeable pages the system can reclaim at once.
    pub cached: u64,
    pub swap_used: u64,
}

pub fn memory_stats() -> Option<MemoryStats> {
    let mut vm = VmStatistics64::default();
    let mut count = (size_of::<VmStatistics64>() / size_of::<c_int>()) as u32;
    // SAFETY: `vm` is `count` integers long, the size of `vm_statistics64`.
    let status = unsafe {
        host_statistics64(
            host(),
            HOST_VM_INFO64,
            (&raw mut vm).cast::<c_int>(),
            &mut count,
        )
    };
    if status != 0 {
        return None;
    }
    let page = page_size();
    let pages = |count: u32| u64::from(count) * page;
    let app = pages(vm.internal_page_count.saturating_sub(vm.purgeable_count));
    Some(MemoryStats {
        physical: sysctl_value::<u64>(c"hw.memsize").unwrap_or(0),
        used: app + pages(vm.wire_count) + pages(vm.compressor_page_count),
        cached: pages(vm.external_page_count) + pages(vm.purgeable_count),
        swap_used: sysctl_value::<libc::xsw_usage>(c"vm.swapusage").map_or(0, |swap| swap.xsu_used),
    })
}

fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(size).unwrap_or(4096)
}

/// Reads a fixed-size sysctl value by name.
fn sysctl_value<T>(name: &CStr) -> Option<T> {
    let mut value = MaybeUninit::<T>::zeroed();
    let mut len = size_of::<T>();
    // SAFETY: `value` is `len` writable bytes and `name` is NUL-terminated.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    // SAFETY: the kernel wrote the whole value; only used with plain-data
    // types valid for any bit pattern.
    (status == 0 && len == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_its_own_process() {
        let pid = std::process::id() as pid_t;
        let info = short_info(pid).expect("own short info");
        assert!(info.start_ns.is_some_and(|start| start > 0));
        assert!(info.ppid > 0);
        assert!(!info.zombie);
        let identity = identity(pid).expect("own identity");
        assert!(identity.unique_id > 0);
        assert!(usage(pid).is_some_and(|usage| usage.footprint > 0));
        // launchd belongs to root: identity is readable, usage is not.
        assert!(super::identity(1).is_some());
        assert!(short_info(1).is_some_and(|info| info.start_ns.is_some_and(|s| s > 0)));
        assert!(user_name(current_uid()).is_some());
        assert!(
            home_dir(current_uid()).is_some_and(|home| home.starts_with('/') && !home.is_empty())
        );
        // Launchd jobs responsible for themselves, and live processes whose
        // responsible process still exists, count as having a living one.
        assert!(responsible_alive(pid));
        assert!(responsible_alive(1));
    }

    #[test]
    fn parses_procargs2_and_reads_own_arguments() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&3i32.to_ne_bytes());
        buf.extend_from_slice(b"/bin/echo\0\0\0echo\0hi\0there\0\0");
        assert_eq!(
            parse_procargs2(&buf),
            Some(vec!["echo".to_owned(), "hi".to_owned(), "there".to_owned()])
        );
        assert_eq!(parse_procargs2(&[]), None);
        let args = arguments(std::process::id() as pid_t).expect("own arguments");
        assert!(!args.is_empty());
    }

    #[test]
    fn host_statistics_are_readable() {
        let memory = memory_stats().expect("memory stats");
        assert!(memory.physical > 0 && memory.used > 0 && memory.used <= memory.physical);
        assert!(cpu_ticks().is_some_and(|ticks| ticks.idle > 0));
    }

    #[test]
    fn signal_checks_identity_first() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("600")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id() as pid_t;
        let identity = identity(pid).expect("child identity");
        let stale = Identity {
            unique_id: identity.unique_id + 1,
            ..identity
        };
        assert_eq!(signal(pid, stale, libc::SIGTERM), Err(SignalError::Gone));
        assert_eq!(signal(pid, identity, libc::SIGKILL), Ok(()));
        let status = child.wait().expect("wait for sleep");
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(signal(pid, identity, libc::SIGKILL), Err(SignalError::Gone));
        // launchd is refused outright.
        let launchd = super::identity(1).unwrap();
        assert_eq!(signal(1, launchd, 0), Err(SignalError::Denied));
        // Signal 0 only checks permission: root's processes are off limits.
        let mut pids = Vec::new();
        list_pids(&mut pids);
        let root = pids
            .into_iter()
            .find(|&pid| pid > 1 && short_info(pid).is_some_and(|info| info.uid == 0))
            .expect("a root process");
        let root_identity = super::identity(root).unwrap();
        assert_eq!(signal(root, root_identity, 0), Err(SignalError::Denied));
    }
}
