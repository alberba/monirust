//! Thin safe wrappers over the macOS process and host APIs (libproc, mach,
//! sysctl).
//!
//! Everything here works without root. For processes owned by another user
//! the kernel refuses [`usage`], so callers must treat it as optional.

use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use libc::{c_int, pid_t};

use crate::abandoned::{Descriptor, DescriptorKind};

unsafe extern "C" {
    /// Code signing status of a running process, as `codesign` reads it.
    fn csops(pid: pid_t, ops: u32, useraddr: *mut c_void, usersize: usize) -> c_int;
    /// Private libSystem call: the process macOS holds responsible for `pid`
    /// (e.g. the app that owns an XPC service spawned by launchd).
    fn responsibility_get_pid_responsible_for_pid(pid: pid_t) -> pid_t;

    // Declared here because `libc` deprecates its mach bindings.
    fn mach_absolute_time() -> u64;
    fn mach_continuous_time() -> u64;
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
    fn host_statistics64(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
    fn processor_set_default(host: u32, default_set: *mut u32) -> c_int;
    fn processor_set_statistics(
        processor_set: u32,
        flavor: c_int,
        info: *mut c_int,
        count: *mut u32,
    ) -> c_int;
    fn task_name_for_pid(target_task: u32, pid: c_int, task: *mut u32) -> c_int;
    fn task_info(target_task: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
    fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    static mach_task_self_: u32;
}

/// `PROCESSOR_SET_LOAD_INFO` from `<mach/processor_info.h>`.
const PROCESSOR_SET_LOAD_INFO: c_int = 4;
/// `TASK_VM_INFO` from `<mach/task_info.h>`.
const TASK_VM_INFO: c_int = 22;

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

/// `PROC_PIDUNIQIDENTIFIERINFO`, from xnu's private `proc_info_private.h`.
const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;

/// `struct if_data64` from `<net/if_var.h>` (4-byte packed), through the byte
/// counters; the rest only pads to the size the kernel writes.
#[repr(C, packed(4))]
struct IfData64 {
    _head: [u8; 8],
    _mtu: u32,
    _metric: u32,
    _baudrate: u64,
    _ipackets: u64,
    _ierrors: u64,
    _opackets: u64,
    _oerrors: u64,
    _collisions: u64,
    ifi_ibytes: u64,
    ifi_obytes: u64,
    _imcasts: u64,
    _omcasts: u64,
    _iqdrops: u64,
    _noproto: u64,
    _recvtiming: u32,
    _xmittiming: u32,
    _lastchange: [u8; 8],
}

/// `struct ifmibdata` from `<net/if_mib.h>`: the generic interface data
/// returned by `net.link.generic` with 64-bit `if_data64` counters.
#[repr(C)]
struct IfMibData {
    _name: [u8; 16],
    _pcount: u32,
    flags: u32,
    _snd_len: u32,
    _snd_maxlen: u32,
    _snd_drops: u32,
    _filler: [u32; 4],
    data: IfData64,
}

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

/// `RUSAGE_INFO_V6` from `<sys/resource.h>`, which `libc` does not declare.
const RUSAGE_INFO_V6: c_int = 6;

/// `struct rusage_info_v6` from `<sys/resource.h>`: the V4 layout followed by
/// later additions, of which only the energy counter is read.
#[repr(C)]
struct RusageInfoV6 {
    v4: libc::rusage_info_v4,
    _flags: u64,
    _user_ptime: u64,
    _system_ptime: u64,
    _pinstructions: u64,
    _pcycles: u64,
    ri_energy_nj: u64,
    _rest: [u64; 15],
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

/// `struct processor_set_load_info` from `<mach/processor_info.h>`; the
/// whole-machine thread count comes from `processor_set_statistics`.
#[repr(C)]
#[derive(Default)]
struct ProcessorSetLoadInfo {
    task_count: c_int,
    thread_count: c_int,
    load_average: c_int,
    mach_factor: c_int,
}

/// The leading fields of `struct task_vm_info`, through `compressed_lifetime`
/// (`TASK_VM_INFO_REV0_COUNT`). Only `compressed` is read.
#[repr(C)]
#[derive(Default)]
struct TaskVmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    resident_size: u64,
    resident_size_peak: u64,
    device: u64,
    device_peak: u64,
    internal: u64,
    internal_peak: u64,
    external: u64,
    external_peak: u64,
    reusable: u64,
    reusable_peak: u64,
    purgeable_volatile_pmap: u64,
    purgeable_volatile_resident: u64,
    purgeable_volatile_virtual: u64,
    compressed: u64,
    compressed_peak: u64,
    compressed_lifetime: u64,
}

const HOST_CPU_LOAD_INFO: c_int = 3;
const HOST_VM_INFO64: c_int = 4;

const PROC_PIDFDVNODEPATHINFO: c_int = 2;
const PROC_PIDFDSOCKETINFO: c_int = 3;
const PROC_PIDFDPIPEINFO: c_int = 6;

// Socket state flags from `<sys/proc_info.h>`.
const SOI_S_CANTSENDMORE: i16 = 0x0010;
const SOI_S_CANTRCVMORE: i16 = 0x0020;
const SOI_S_ISDISCONNECTED: i16 = 0x2000;
const SOCKINFO_TCP: i32 = 2;

// A fixed-size prefix of `struct vinfo_stat` and the two fdinfo records
// whose fields we do not read. Sizes match `<sys/proc_info.h>`; tests below
// check them against the layouts we depend on.
#[repr(C)]
struct VinfoStat([u8; 136]);

#[repr(C)]
struct ProcFileinfo {
    openflags: u32,
    status: u32,
    offset: i64,
    fd_type: i32,
    guardflags: u32,
}

#[repr(C)]
struct PipeInfo {
    stat: VinfoStat,
    handle: u64,
    peer_handle: u64,
    status: i32,
    _reserved: i32,
}

#[repr(C)]
struct PipeFdInfo {
    _pfi: ProcFileinfo,
    info: PipeInfo,
}

#[repr(C)]
struct SockbufInfo([u8; 24]);

#[repr(C)]
struct SocketInfo {
    stat: VinfoStat,
    so: u64,
    pcb: u64,
    socket_type: i32,
    protocol: i32,
    family: i32,
    options: i16,
    linger: i16,
    state: i16,
    qlen: i16,
    incqlen: i16,
    qlimit: i16,
    timeo: i16,
    error: u16,
    oobmark: u32,
    rcv: SockbufInfo,
    snd: SockbufInfo,
    kind: i32,
    _reserved: u32,
    _rest: [u8; 528],
}

#[repr(C)]
struct SocketFdInfo {
    _pfi: ProcFileinfo,
    info: SocketInfo,
}

#[repr(C)]
struct VnodeInfoPath {
    _info: [u8; 152],
    path: [u8; 1024],
}

#[repr(C)]
struct VnodeFdInfoWithPath {
    _pfi: ProcFileinfo,
    info: VnodeInfoPath,
}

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    /// Unique for the whole boot session, so a reused pid gets a new one.
    pub unique_id: u64,
    /// Changes when the process calls `exec`, so a new program image in the
    /// same process reads as a different process.
    pub version: i32,
}

/// Cumulative block-storage counters of one process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    pub bytes_read: u64,
    pub bytes_written: u64,
}

/// Resource counters; only readable for the current user's processes.
pub struct Usage {
    /// Cumulative user + system CPU time, in nanoseconds.
    pub cpu_ns: u64,
    /// Physical footprint in bytes (Activity Monitor's "Memory" column).
    pub footprint: u64,
    /// Start time on the [`now_ns`] clock.
    pub start_ns: u64,
    /// Cumulative disk bytes, only when [`usage`] was asked for them.
    pub disk: Option<DiskUsage>,
    /// Cumulative processor energy in nanojoules, only when [`usage`] was
    /// asked for it. `None` when macOS does not count it: always on Intel
    /// Macs, whose counter stays at zero, and before macOS had the counter.
    pub energy_nj: Option<u64>,
}

/// Cumulative block-storage bytes read and written since boot, summed over
/// the machine's `IOBlockStorageDriver` services.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskStats {
    pub bytes_read: u64,
    pub bytes_written: u64,
}

/// What [`process_strings`] reads from a process's `KERN_PROCARGS2` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessStrings {
    /// What the process calls itself, which can be anything, even empty.
    /// `None` when it was started without any argument (`argc` 0).
    pub argv0: Option<String>,
    /// Command-line arguments after `argv[0]`.
    pub args: Vec<String>,
    /// The value of `__CFBundleIdentifier` in the environment, if set.
    pub bundle_id: Option<String>,
    /// Whether launchd started it, or its parent, as one of its own jobs (a
    /// launch agent, say) and not as an app that was opened. `None` when its
    /// environment does not say, as in protected processes and in some
    /// ordinary apps.
    pub launchd_job: Option<bool>,
}

/// Reads a process's arguments and its `__CFBundleIdentifier` from the
/// process's original argument and environment area.
///
/// `None` when the kernel does not let us read it, or the process exited.
pub fn process_strings(pid: pid_t) -> Option<ProcessStrings> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as c_int];
    let mut size = 0usize;
    // SAFETY: a null old buffer asks only for the size of the block.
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
    if status != 0 || size < 4 {
        return None;
    }
    // A little slack in case the block grows between the two calls.
    let mut buf = vec![0u8; size + 16];
    let mut len = buf.len();
    // SAFETY: `buf` is writable for `len` bytes and the mib has three ints.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            buf.as_mut_ptr().cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    parse_filled(&buf, len)
}

/// Parses the `len` bytes the kernel wrote to `buf`.
///
/// `None` for a full buffer: the block did not fit, as when the process ran
/// `exec` after its size was read, and the kernel then drops its beginning,
/// not its end.
fn parse_filled(buf: &[u8], len: usize) -> Option<ProcessStrings> {
    if len >= buf.len() {
        return None;
    }
    parse_procargs(&buf[..len])
}

/// Parses the block `KERN_PROCARGS2` returns: a 4-byte `argc`, the
/// executable path, NUL padding, `argc` arguments and then the environment,
/// all NUL-terminated. `None` if it does not have that shape.
///
/// XNU pads the path to the size of a pointer (`exec_extract_strings`), which
/// is 8 bytes in every process macOS 11 or later runs. Any further NUL is an
/// empty argument: skipping it would move every other one a place.
fn parse_procargs(buf: &[u8]) -> Option<ProcessStrings> {
    let (argc, buf) = buf.split_first_chunk()?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc)).ok()?;
    // Each argument takes one byte or more.
    if argc > buf.len() {
        return None;
    }
    let (path, end) = next_string(buf, 0)?;
    let mut offset = end.next_multiple_of(8);
    if path.is_empty() || buf.get(end..offset)?.iter().any(|&byte| byte != 0) {
        return None;
    }
    let mut argv = Vec::with_capacity(argc);
    for _ in 0..argc {
        let (value, next) = next_string(buf, offset)?;
        argv.push(String::from_utf8_lossy(value).into_owned());
        offset = next;
    }
    let mut bundle_id = None;
    let mut launchd_job = None;
    while offset < buf.len() && buf[offset] != 0 {
        let (entry, next) = next_string(buf, offset)?;
        offset = next;
        if let Some(value) = entry
            .strip_prefix(b"__CFBundleIdentifier=")
            .filter(|value| is_bundle_id(value))
        {
            bundle_id = Some(String::from_utf8_lossy(value).into_owned());
        }
        if let Some(value) = entry.strip_prefix(b"XPC_SERVICE_NAME=") {
            // launchd names the job here: `application.…` for an opened app,
            // `0` for what belongs to none.
            launchd_job = Some(value != b"0" && !value.starts_with(b"application."));
        }
    }
    let mut argv = argv.into_iter();
    Some(ProcessStrings {
        argv0: argv.next(),
        args: argv.collect(),
        bundle_id,
        launchd_job,
    })
}

/// Whether `value` is written as a bundle identifier. The environment can
/// hold anything, and this value can be shown as the name of an app.
fn is_bundle_id(value: &[u8]) -> bool {
    let plain = |byte: &u8| byte.is_ascii_alphanumeric() || b".-_".contains(byte);
    !value.is_empty() && value.iter().all(plain)
}

fn next_string(buf: &[u8], offset: usize) -> Option<(&[u8], usize)> {
    let rest = buf.get(offset..)?;
    let end = rest.iter().position(|&byte| byte == 0)?;
    Some((&rest[..end], offset + end + 1))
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
        start_ns: start_time(pid),
        zombie: info.pbsi_status == libc::SZOMB,
    })
}

fn start_ns(sec: u64, usec: u64) -> u64 {
    sec.saturating_mul(1_000_000_000)
        .saturating_add(usec.saturating_mul(1_000))
}

/// Wall-clock start time of `pid`, in nanoseconds since the Unix epoch.
/// Readable for every process, including those owned by another user: the
/// kernel's `kinfo_proc` begins with `p_starttime`, a `timeval`.
pub fn start_time(pid: pid_t) -> Option<u64> {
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

/// Whether a running process is signed, and whether only ad hoc, as the kernel
/// checked it when it started: `None` when the kernel does not say. Nothing is
/// read from the disk.
pub fn running_signature(pid: pid_t) -> Option<(bool, bool)> {
    const CS_OPS_STATUS: u32 = 0;
    const CS_ADHOC: u32 = 0x0000_0002;
    const CS_SIGNED: u32 = 0x2000_0000;
    let mut flags = 0u32;
    // SAFETY: this operation writes the four bytes of `flags`.
    let status = unsafe {
        csops(
            pid,
            CS_OPS_STATUS,
            (&raw mut flags).cast::<c_void>(),
            size_of::<u32>(),
        )
    };
    (status == 0).then_some((flags & CS_SIGNED != 0, flags & CS_ADHOC != 0))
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

/// Mount point of the startup disk's data volume, whose folders also appear
/// directly under `/`.
pub const DATA_VOLUME: &str = "/System/Volumes/Data";

/// Working folder of `pid`, without symbolic links. `None` when the kernel
/// does not disclose it, as for another user's process.
pub fn working_folder(pid: pid_t) -> Option<String> {
    // SAFETY: `proc_vnodepathinfo` is the layout of this flavor.
    let info = unsafe { pid_info::<libc::proc_vnodepathinfo>(pid, libc::PROC_PIDVNODEPATHINFO) }?;
    let path: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .as_flattened()
        .iter()
        .map(|&byte| byte as u8)
        .take_while(|&byte| byte != 0)
        .collect();
    (!path.is_empty()).then(|| String::from_utf8_lossy(&path).into_owned())
}

/// `folder` spelled as the kernel spells it in [`working_folder`], which can
/// differ in case or Unicode form. The folder is not read, and a pipe there
/// does not block.
pub fn path_on_disk(folder: &str) -> Option<String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let folder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(folder)
        .ok()?;
    let mut path = [0u8; libc::PATH_MAX as usize];
    // SAFETY: the call writes at most `PATH_MAX` bytes, the buffer's size.
    let status = unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
    if status == -1 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&path).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// A volume as the kernel describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mount {
    /// The folder where it is.
    pub on: String,
    /// The device or, for a mirror of a folder, that folder.
    pub from: String,
    /// The kind of file system, such as `apfs`.
    pub kind: String,
    pub read_only: bool,
    /// Kept out of the Finder.
    pub hidden: bool,
}

/// Where every volume is mounted.
pub fn mount_points() -> Vec<String> {
    mounts().into_iter().map(|mount| mount.on).collect()
}

/// Every volume, from what the kernel already knows: none is asked, so a
/// network one that does not answer cannot block.
pub fn mounts() -> Vec<Mount> {
    // SAFETY: a null buffer asks only for the number of mounts.
    let count = unsafe { libc::getfsstat(ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    // Headroom for volumes mounted between the two calls.
    let capacity = usize::try_from(count).unwrap_or(0) + 8;
    let mut mounts: Vec<libc::statfs> = Vec::with_capacity(capacity);
    let bytes = c_int::try_from(capacity * size_of::<libc::statfs>()).unwrap_or(0);
    // SAFETY: the buffer has room for `bytes` bytes.
    let written = unsafe { libc::getfsstat(mounts.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    // SAFETY: the kernel filled `written` entries, never more than fit.
    unsafe { mounts.set_len(usize::try_from(written).unwrap_or(0).min(capacity)) };
    mounts
        .iter()
        .map(|mount| {
            let text = |field: &[libc::c_char]| {
                // SAFETY: each name is a NUL-terminated C string in the entry.
                let name = unsafe { CStr::from_ptr(field.as_ptr()) };
                name.to_string_lossy().into_owned()
            };
            let has = |flag: c_int| mount.f_flags & flag as u32 != 0;
            Mount {
                on: text(&mount.f_mntonname),
                from: text(&mount.f_mntfromname),
                kind: text(&mount.f_fstypename),
                read_only: has(libc::MNT_RDONLY),
                hidden: has(libc::MNT_DONTBROWSE),
            }
        })
        .collect()
}

/// Reads the resource counters of `pid`. The disk and energy counters are
/// read only when `disk` and `energy` are true.
pub fn usage(pid: pid_t, disk: bool, energy: bool) -> Option<Usage> {
    /// Set once this macOS turns the energy flavor down, so later reads do
    /// not try it again for every process.
    static REJECTED: AtomicBool = AtomicBool::new(false);
    usage_with(pid, disk, energy.then_some(RUSAGE_INFO_V6), &REJECTED)
}

/// [`usage`] with the flavor that carries the energy counter, if wanted. A
/// macOS that does not know that flavor sets `rejected` and the other
/// counters are read through V4 as usual.
fn usage_with(
    pid: pid_t,
    disk: bool,
    energy_flavor: Option<c_int>,
    rejected: &AtomicBool,
) -> Option<Usage> {
    if let Some(flavor) = energy_flavor.filter(|_| !rejected.load(Ordering::Relaxed)) {
        // SAFETY: `RusageInfoV6` is the layout of the V6 flavor, the only one
        // passed that the kernel accepts.
        match unsafe { rusage::<RusageInfoV6>(pid, flavor) } {
            Ok(info) => {
                return Some(Usage {
                    energy_nj: disclosed_energy(info.ri_energy_nj),
                    ..usage_from(&info.v4, disk)
                });
            }
            Err(libc::EINVAL) => rejected.store(true, Ordering::Relaxed),
            Err(_) => return None,
        }
    }
    // SAFETY: `rusage_info_v4` is the layout of the V4 flavor.
    let info = unsafe { rusage::<libc::rusage_info_v4>(pid, libc::RUSAGE_INFO_V4) }.ok()?;
    Some(usage_from(&info, disk))
}

/// The energy counter as a figure. A process that has run has used energy, so
/// zero means the machine does not count it, not that it drew nothing.
fn disclosed_energy(energy_nj: u64) -> Option<u64> {
    (energy_nj > 0).then_some(energy_nj)
}

fn usage_from(info: &libc::rusage_info_v4, disk: bool) -> Usage {
    Usage {
        cpu_ns: ticks_to_ns(info.ri_user_time.saturating_add(info.ri_system_time)),
        footprint: info.ri_phys_footprint,
        start_ns: ticks_to_ns(info.ri_proc_start_abstime),
        disk: disk.then_some(DiskUsage {
            bytes_read: info.ri_diskio_bytesread,
            bytes_written: info.ri_diskio_byteswritten,
        }),
        energy_nj: None,
    }
}

/// Reads one `proc_pid_rusage` flavor into `T`, or returns `errno`.
///
/// # Safety
///
/// `T` must be plain data at least as large as what the kernel writes for
/// `flavor`, with the same layout.
unsafe fn rusage<T>(pid: pid_t, flavor: c_int) -> Result<T, c_int> {
    let mut info = MaybeUninit::<T>::zeroed();
    // SAFETY: the caller vouches that the buffer fits the flavor.
    let status = unsafe {
        libc::proc_pid_rusage(pid, flavor, info.as_mut_ptr().cast::<libc::rusage_info_t>())
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    // SAFETY: the buffer started zeroed and holds plain data.
    Ok(unsafe { info.assume_init() })
}

/// Number of threads in `pid`, when the kernel lets monirust read its usage.
pub fn threads(pid: pid_t) -> Option<u32> {
    // SAFETY: `proc_taskinfo` is the layout of `PROC_PIDTASKINFO`.
    let info = unsafe { pid_info::<libc::proc_taskinfo>(pid, libc::PROC_PIDTASKINFO)? };
    u32::try_from(info.pti_threadnum)
        .ok()
        .filter(|&count| count > 0)
}

/// Compressed memory of `pid` in bytes. macOS lets a process read this for
/// other processes of the same user through a task name port; root's
/// processes and anything that refuses the port stay `None`.
pub fn compressed(pid: pid_t) -> Option<u64> {
    let mut task = 0u32;
    // SAFETY: `task` is a valid out-pointer and `pid` is a process id.
    if unsafe { task_name_for_pid(task_self(), pid, &mut task) } != 0 {
        return None;
    }
    let mut info = TaskVmInfo::default();
    let mut count = (size_of::<TaskVmInfo>() / size_of::<u32>()) as u32;
    // SAFETY: `info` is `count` writable 32-bit integers, matching the
    // leading fields of `task_vm_info` the kernel writes for this flavor.
    let status = unsafe {
        task_info(
            task,
            TASK_VM_INFO,
            (&raw mut info).cast::<c_int>(),
            &mut count,
        )
    };
    // SAFETY: the name came from `task_name_for_pid` and is no longer used.
    unsafe { mach_port_deallocate(task_self(), task) };
    (status == 0).then_some(info.compressed)
}

/// The current process's task port name.
fn task_self() -> u32 {
    use std::sync::OnceLock;
    // The kernel initialises it once; reading the static is all `mach_task_self`
    // does in C.
    static TASK: OnceLock<u32> = OnceLock::new();
    // SAFETY: the symbol is provided by libSystem and never changes.
    *TASK.get_or_init(|| unsafe { mach_task_self_ })
}

/// Threads running on the whole machine, from the default processor set.
pub fn thread_count() -> Option<u64> {
    use std::sync::OnceLock;
    static SET: OnceLock<Option<u32>> = OnceLock::new();
    let set = (*SET.get_or_init(|| {
        let mut set = 0u32;
        // SAFETY: `set` is writable and `host()` is the host port.
        (unsafe { processor_set_default(host(), &mut set) } == 0).then_some(set)
    }))?;
    let mut info = ProcessorSetLoadInfo::default();
    let mut count = (size_of::<ProcessorSetLoadInfo>() / size_of::<u32>()) as u32;
    // SAFETY: `info` is `count` 32-bit integers, the layout of
    // `processor_set_load_info`.
    let status = unsafe {
        processor_set_statistics(
            set,
            PROCESSOR_SET_LOAD_INFO,
            (&raw mut info).cast::<c_int>(),
            &mut count,
        )
    };
    (status == 0 && info.thread_count > 0).then_some(info.thread_count as u64)
}

/// The process macOS holds responsible for `pid`, when it is another process.
pub fn responsible_pid(pid: pid_t) -> Option<pid_t> {
    responsibility(pid).filter(|&responsible| responsible != pid)
}

/// The process macOS holds responsible for `pid`, which can be `pid` itself.
pub fn responsibility(pid: pid_t) -> Option<pid_t> {
    // SAFETY: takes a pid by value and returns a pid or a negative error.
    let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid) };
    (responsible > 0).then_some(responsible)
}

/// Wall-clock time now, in nanoseconds since the Unix epoch.
pub fn now_unix_ns() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok())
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

/// Whether a process other than `pid` is responsible for it and still
/// running (unlike [`responsible_alive`], a process responsible for itself
/// counts as abandoned by its app). Once the app that started a process exits, macOS makes the
/// process responsible for itself, so this turns `false`.
pub fn responsible_app_alive(pid: pid_t) -> bool {
    // SAFETY: takes a pid by value and returns a pid or a negative error.
    let responsible = unsafe { responsibility_get_pid_responsible_for_pid(pid) };
    if responsible <= 0 {
        // Unknown: do not take an error as evidence the app is gone.
        return true;
    }
    if responsible == pid {
        return false;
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

/// State of a process's standard input, output and error.
///
/// Reads only the descriptors 0, 1 and 2. Anything the kernel refuses to
/// describe comes back as [`DescriptorKind::Other`], which never marks a
/// process abandoned.
pub fn standard_descriptors(pid: pid_t) -> [Descriptor; 3] {
    let unknown = Descriptor {
        kind: DescriptorKind::Other,
        peer_closed: false,
    };
    let mut out = [Descriptor {
        kind: DescriptorKind::Missing,
        peer_closed: false,
    }; 3];
    let Some(fds) = list_fds(pid) else {
        return [unknown; 3];
    };
    for fd in fds {
        let index = match fd.proc_fd {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => continue,
        };
        out[index] = match fd.proc_fdtype {
            // SAFETY: the type constants are from <sys/proc_info.h>.
            value if value == libc::PROX_FDTYPE_PIPE as u32 => pipe_descriptor(pid, fd.proc_fd),
            value if value == libc::PROX_FDTYPE_SOCKET as u32 => socket_descriptor(pid, fd.proc_fd),
            value if value == libc::PROX_FDTYPE_VNODE as u32 => vnode_descriptor(pid, fd.proc_fd),
            _ => unknown,
        };
    }
    out
}

fn list_fds(pid: pid_t) -> Option<Vec<libc::proc_fdinfo>> {
    // SAFETY: a null buffer asks only for the number of bytes needed.
    let needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return None;
    }
    let size = size_of::<libc::proc_fdinfo>();
    let capacity = needed as usize / size + 16;
    let mut fds = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        capacity
    ];
    let bytes = c_int::try_from(capacity * size).unwrap_or(c_int::MAX);
    // SAFETY: `fds` is writable for `bytes` bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast::<c_void>(),
            bytes,
        )
    };
    let written = usize::try_from(written).ok()?;
    if written == 0 {
        return Some(Vec::new());
    }
    fds.truncate(written / size);
    Some(fds)
}

fn fd_info<T>(pid: pid_t, fd: c_int, flavor: c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let size = size_of::<T>() as c_int;
    // SAFETY: `info` owns `size` writable bytes and the flavor's layout is T.
    let written =
        unsafe { libc::proc_pidfdinfo(pid, fd, flavor, info.as_mut_ptr().cast::<c_void>(), size) };
    (written == size).then(|| unsafe { info.assume_init() })
}

fn pipe_descriptor(pid: pid_t, fd: c_int) -> Descriptor {
    match fd_info::<PipeFdInfo>(pid, fd, PROC_PIDFDPIPEINFO) {
        Some(info) => Descriptor {
            kind: DescriptorKind::Pipe,
            // The kernel drops the peer handle once the other end is closed.
            peer_closed: info.info.peer_handle == 0,
        },
        None => Descriptor {
            kind: DescriptorKind::Other,
            peer_closed: false,
        },
    }
}

fn socket_descriptor(pid: pid_t, fd: c_int) -> Descriptor {
    match fd_info::<SocketFdInfo>(pid, fd, PROC_PIDFDSOCKETINFO) {
        Some(info) => {
            let state = info.info.state;
            // A closed peer disconnects a Unix socket; both half-close flags
            // also mean neither direction can reach a peer any more. A TCP
            // peer close arrives as EOF on receive.
            let closed = state & SOI_S_ISDISCONNECTED != 0
                || (state & SOI_S_CANTRCVMORE != 0
                    && (state & SOI_S_CANTSENDMORE != 0 || info.info.kind == SOCKINFO_TCP));
            Descriptor {
                kind: DescriptorKind::Socket,
                peer_closed: closed,
            }
        }
        None => Descriptor {
            kind: DescriptorKind::Other,
            peer_closed: false,
        },
    }
}

fn vnode_descriptor(pid: pid_t, fd: c_int) -> Descriptor {
    let kind = match fd_info::<VnodeFdInfoWithPath>(pid, fd, PROC_PIDFDVNODEPATHINFO) {
        Some(info) => {
            let bytes = &info.info.path;
            let end = bytes
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(bytes.len());
            let path = &bytes[..end];
            if path == b"/dev/null" {
                DescriptorKind::Null
            } else if path.starts_with(b"/dev/tty")
                || path.starts_with(b"/dev/pty")
                || path.starts_with(b"/dev/ptmx")
            {
                DescriptorKind::Terminal
            } else {
                DescriptorKind::File
            }
        }
        None => DescriptorKind::Other,
    };
    Descriptor {
        kind,
        peer_closed: false,
    }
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

/// Command line of `pid` with its `argv[0]`, empty when it was started without
/// arguments, or `None` when the kernel refuses it.
pub fn arguments(pid: pid_t) -> Option<Vec<String>> {
    let strings = process_strings(pid)?;
    Some(strings.argv0.into_iter().chain(strings.args).collect())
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

/// Nanoseconds since boot on two clocks: [`now_ns`], which stops while the
/// Mac sleeps, and one that keeps going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    pub awake_ns: u64,
    pub total_ns: u64,
}

pub fn clock() -> Clock {
    Clock {
        awake_ns: now_ns(),
        // SAFETY: no arguments, cannot fail.
        total_ns: ticks_to_ns(unsafe { mach_continuous_time() }),
    }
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

/// Cumulative bytes sent and received on the machine's interfaces, excluding
/// loopback, since boot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetworkTotals {
    pub sent: u64,
    pub received: u64,
}

const NETLINK_GENERIC: c_int = 0;
const IFMIB_IFALLDATA: c_int = 3;
const IFDATA_GENERAL: c_int = 1;

/// Sums the 64-bit byte counters of every non-loopback interface from the
/// public `net.link.generic` MIB (`ifmibdata`). The 32-bit `if_data` that
/// `getifaddrs` exposes wraps every 4 GB; this is the same source netstat and
/// Activity Monitor read.
pub fn network_totals() -> Option<NetworkTotals> {
    let mut mib = [
        libc::CTL_NET,
        libc::PF_LINK,
        NETLINK_GENERIC,
        IFMIB_IFALLDATA,
        0,
        IFDATA_GENERAL,
    ];
    for _ in 0..3 {
        let mut len = 0usize;
        // SAFETY: a null buffer asks only for the size of the interface table.
        let status = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 || len == 0 {
            return None;
        }
        // Headroom for interfaces added between the two calls.
        let mut buf = vec![0u8; len + 180 * 4];
        let mut written = buf.len();
        // SAFETY: `buf` owns `written` writable bytes and `mib` is six ints.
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
        if status == 0 {
            buf.truncate(written.min(buf.len()));
            return Some(parse_ifmibdata(&buf));
        }
    }
    None
}

fn parse_ifmibdata(buf: &[u8]) -> NetworkTotals {
    let mut totals = NetworkTotals::default();
    for chunk in buf.as_chunks::<{ size_of::<IfMibData>() }>().0 {
        // SAFETY: each chunk is a whole `struct ifmibdata` written by the
        // kernel.
        let row = unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast::<IfMibData>()) };
        if row.flags & libc::IFF_LOOPBACK as u32 == 0 {
            totals.received = totals.received.saturating_add(row.data.ifi_ibytes);
            totals.sent = totals.sent.saturating_add(row.data.ifi_obytes);
        }
    }
    totals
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

/// The system's memory pressure level, as `memory_pressure` and Activity
/// Monitor report it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MemoryPressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

impl MemoryPressure {
    /// Maps `kern.memorystatus_vm_pressure_level` to the three public levels.
    /// The kernel reports a bit mask: 1 normal, 2 warning, 4 critical.
    pub fn from_level(level: i32) -> Self {
        if level & 4 != 0 {
            MemoryPressure::Critical
        } else if level & 2 != 0 {
            MemoryPressure::Warning
        } else {
            MemoryPressure::Normal
        }
    }

    /// Palette index for graphs: 0 normal, 1 warning, 2 critical.
    pub fn index(self) -> u8 {
        match self {
            MemoryPressure::Normal => 0,
            MemoryPressure::Warning => 1,
            MemoryPressure::Critical => 2,
        }
    }
}

/// Current memory pressure level, from the kernel's sysctl. Falls back to
/// normal if the sysctl is unavailable.
pub fn memory_pressure() -> MemoryPressure {
    sysctl_value::<i32>(c"kern.memorystatus_vm_pressure_level")
        .map_or(MemoryPressure::Normal, MemoryPressure::from_level)
}

/// Memory free percentage from `kern.memorystatus_level`, the figure
/// `memory_pressure` reports. `None` when the kernel does not provide it.
pub fn memory_pressure_free_percent() -> Option<f32> {
    sysctl_value::<i32>(c"kern.memorystatus_level").map(|level| level.clamp(0, 100) as f32)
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

/// Cumulative bytes read and written by the machine's block-storage drivers
/// since boot, from IOKit's `IOBlockStorageDriver` statistics. `None` when
/// IOKit exposes no statistics.
pub fn disk_stats() -> Option<DiskStats> {
    // SAFETY: the C string is NUL-terminated; `IOServiceMatching` returns a
    // matching dictionary owned by the caller.
    let matching = unsafe { IOServiceMatching(c"IOBlockStorageDriver".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator = 0u32;
    // SAFETY: `matching` is a matching dictionary (consumed by the call) and
    // `iterator` is a valid out-pointer.
    let status = unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) };
    if status != 0 {
        return None;
    }
    let mut stats = DiskStats::default();
    let mut found = false;
    loop {
        // SAFETY: `iterator` is a valid IOKit iterator; it returns 0 at the end.
        let entry = unsafe { IOIteratorNext(iterator) };
        if entry == 0 {
            break;
        }
        if let Some((bytes_read, bytes_written)) = storage_statistics(entry) {
            stats.bytes_read = stats.bytes_read.saturating_add(bytes_read);
            stats.bytes_written = stats.bytes_written.saturating_add(bytes_written);
            found = true;
        }
        // SAFETY: `entry` came from `IOIteratorNext` and is not used afterwards.
        unsafe { IOObjectRelease(entry) };
    }
    // SAFETY: `iterator` came from `IOServiceGetMatchingServices`.
    unsafe { IOObjectRelease(iterator) };
    found.then_some(stats)
}

/// Reads the cumulative read and written bytes of one `IOBlockStorageDriver`
/// entry from its `Statistics` dictionary.
fn storage_statistics(entry: u32) -> Option<(u64, u64)> {
    let key = cf_string("Statistics")?;
    // SAFETY: `entry` is a registry entry, `key` is a CFString and a null
    // allocator asks for the default one; the returned property is +1.
    let raw = unsafe { IORegistryEntryCreateCFProperty(entry, key.0, ptr::null(), 0) };
    if raw.is_null() {
        return None;
    }
    let property = Owned(raw);
    // SAFETY: both are plain CoreFoundation type IDs.
    if unsafe { CFGetTypeID(property.0) } != unsafe { CFDictionaryGetTypeID() } {
        return None;
    }
    let bytes_read = dictionary_u64(property.0, "Bytes (Read)")?;
    let bytes_written = dictionary_u64(property.0, "Bytes (Write)")?;
    Some((bytes_read, bytes_written))
}

pub(crate) fn dictionary_u64(dictionary: CFDictionaryRef, key: &str) -> Option<u64> {
    let key = cf_string(key)?;
    // SAFETY: `dictionary` is a CFDictionary and `key.0` is a CFString.
    let value = unsafe { CFDictionaryGetValue(dictionary, key.0) };
    u64::try_from(cf_i64(value)?).ok()
}

/// Assertion types that keep the system from sleeping, as `pmset -g
/// assertions` names them. The display ones count too: "while the display is
/// prevented from dimming, the system cannot go into idle sleep"
/// (`<IOKit/pwr_mgt/IOPMLib.h>`). `NoIdleSleepAssertion` and
/// `NoDisplaySleepAssertion` are the old names of the first two. The last two
/// are not in the public header, but `pmset -g` counts them as preventing
/// sleep.
const SLEEP_ASSERTIONS: [&str; 8] = [
    "PreventUserIdleSystemSleep",
    "PreventUserIdleDisplaySleep",
    "PreventSystemSleep",
    "NetworkClientActive",
    "NoIdleSleepAssertion",
    "NoDisplaySleepAssertion",
    "InternalPreventSleep",
    "DenySystemSleep",
];

/// Fills `out` with the processes that own an active power assertion
/// preventing system sleep, whoever owns the process. Returns false when
/// macOS does not answer.
pub fn processes_preventing_sleep(out: &mut HashSet<pid_t>) -> bool {
    out.clear();
    let mut raw: CFDictionaryRef = ptr::null();
    // SAFETY: `raw` is a valid out-pointer; on success it holds a +1
    // dictionary, or stays null when there are no assertions.
    if unsafe { IOPMCopyAssertionsByProcess(&mut raw) } != 0 {
        return false;
    }
    if raw.is_null() {
        return true;
    }
    let by_process = Owned(raw);
    let (Some(type_key), Some(level_key)) = (cf_string("AssertType"), cf_string("AssertLevel"))
    else {
        return false;
    };
    // SAFETY: the call returns a CFDictionary.
    let count = usize::try_from(unsafe { CFDictionaryGetCount(by_process.0) }).unwrap_or(0);
    let mut pids: Vec<CFTypeRef> = vec![ptr::null(); count];
    let mut lists: Vec<CFTypeRef> = vec![ptr::null(); count];
    // SAFETY: both buffers hold `count` pointers.
    unsafe {
        CFDictionaryGetKeysAndValues(by_process.0, pids.as_mut_ptr(), lists.as_mut_ptr());
    }
    for (pid, list) in pids.into_iter().zip(lists) {
        // SAFETY: `list` is a live CoreFoundation object of the dictionary.
        if list.is_null() || unsafe { CFGetTypeID(list) != CFArrayGetTypeID() } {
            continue;
        }
        let Some(pid) = cf_i64(pid).and_then(|pid| pid_t::try_from(pid).ok()) else {
            continue;
        };
        // SAFETY: `list` is a CFArray and the indices are within its count.
        let prevents = (0..unsafe { CFArrayGetCount(list) }).any(|index| {
            let assertion = unsafe { CFArrayGetValueAtIndex(list, index) };
            // SAFETY: `assertion` is a live object of the array.
            if assertion.is_null() || unsafe { CFGetTypeID(assertion) != CFDictionaryGetTypeID() } {
                return false;
            }
            // SAFETY: `assertion` is a CFDictionary and the keys CFStrings.
            let (kind, level) = unsafe {
                (
                    CFDictionaryGetValue(assertion, type_key.0),
                    CFDictionaryGetValue(assertion, level_key.0),
                )
            };
            cf_text(kind)
                .is_some_and(|kind| assertion_prevents_sleep(&kind, cf_i64(level).unwrap_or(0)))
        });
        if prevents {
            out.insert(pid);
        }
    }
    true
}

/// Whether an assertion of this type and level keeps the system awake; level
/// 0 is an assertion turned off.
fn assertion_prevents_sleep(kind: &str, level: i64) -> bool {
    level != 0 && SLEEP_ASSERTIONS.contains(&kind)
}

/// The text of a CFString, or `None` for null and other types.
pub(crate) fn cf_text(value: CFTypeRef) -> Option<String> {
    // SAFETY: a non-null `value` is a live CoreFoundation object.
    if value.is_null() || unsafe { CFGetTypeID(value) != CFStringGetTypeID() } {
        return None;
    }
    let mut buffer = [0u8; 128];
    // SAFETY: `value` is a CFString and `buffer` is writable for its length.
    let copied = unsafe {
        CFStringGetCString(
            value,
            buffer.as_mut_ptr().cast::<c_char>(),
            buffer.len() as isize,
            UTF8,
        )
    };
    let text = CStr::from_bytes_until_nul(&buffer).ok()?;
    (copied != 0).then(|| text.to_string_lossy().into_owned())
}

/// `value` if it is a CFDictionary, or `None` for null and other types.
pub(crate) fn cf_dictionary(value: CFTypeRef) -> Option<CFTypeRef> {
    // SAFETY: a non-null `value` is a live CoreFoundation object.
    let is_one = !value.is_null() && unsafe { CFGetTypeID(value) == CFDictionaryGetTypeID() };
    is_one.then_some(value)
}

/// The items of a CFArray, which live as long as it does, or `None` for null
/// and other types.
pub(crate) fn cf_array(value: CFTypeRef) -> Option<Vec<CFTypeRef>> {
    // SAFETY: a non-null `value` is a live CoreFoundation object.
    if value.is_null() || unsafe { CFGetTypeID(value) != CFArrayGetTypeID() } {
        return None;
    }
    // SAFETY: `value` is a CFArray, and each index is below its count.
    Some(unsafe {
        (0..CFArrayGetCount(value))
            .map(|index| CFArrayGetValueAtIndex(value, index))
            .collect()
    })
}

/// The value of a CFNumber, or `None` for null and other types.
fn cf_i64(value: CFTypeRef) -> Option<i64> {
    // SAFETY: a non-null `value` is a live CoreFoundation object.
    if value.is_null() || unsafe { CFGetTypeID(value) != CFNumberGetTypeID() } {
        return None;
    }
    let mut number = 0i64;
    // SAFETY: `value` is a CFNumber and `number` is writable for the 64-bit
    // signed integer type requested.
    let read = unsafe {
        CFNumberGetValue(
            value,
            K_CF_NUMBER_SINT64_TYPE,
            (&raw mut number).cast::<c_void>(),
        )
    };
    (read != 0).then_some(number)
}

/// The Mac's internal battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Charge as a percentage of its current full capacity.
    pub charge_percent: u8,
    pub state: BatteryState,
}

/// What the battery is doing. The times are macOS's estimates in minutes,
/// `None` while it is still calculating them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryState {
    /// Running the Mac.
    Discharging {
        minutes_left: Option<u32>,
    },
    Charging {
        minutes_to_full: Option<u32>,
    },
    /// Connected to power without charging, for example to hold it at 80 %.
    NotCharging,
    /// Connected to power and full.
    Charged,
}

impl BatteryState {
    fn new(
        on_battery: bool,
        charging: bool,
        charged: bool,
        to_empty: Option<i64>,
        to_full: Option<i64>,
    ) -> Self {
        // macOS reports -1 while it is still calculating.
        let minutes = |value: Option<i64>| value.and_then(|minutes| u32::try_from(minutes).ok());
        if charging {
            BatteryState::Charging {
                minutes_to_full: minutes(to_full),
            }
        } else if on_battery {
            BatteryState::Discharging {
                minutes_left: minutes(to_empty),
            }
        } else if charged {
            BatteryState::Charged
        } else {
            BatteryState::NotCharging
        }
    }
}

/// The internal battery, from the public IOPowerSources API. `None` on a Mac
/// without one; an external UPS does not count.
pub fn battery() -> Option<Battery> {
    // SAFETY: the call takes no arguments and returns a +1 object or null.
    let info = Owned(unsafe { IOPSCopyPowerSourcesInfo() });
    if info.0.is_null() {
        return None;
    }
    // SAFETY: `info` is the live snapshot; the result is a +1 array or null.
    let sources = Owned(unsafe { IOPSCopyPowerSourcesList(info.0) });
    if sources.0.is_null() {
        return None;
    }
    // SAFETY: `sources` is a CFArray and the indices are within its count.
    (0..unsafe { CFArrayGetCount(sources.0) }).find_map(|index| {
        // SAFETY: as above; the description belongs to `info`, alive here.
        let source = unsafe {
            IOPSGetPowerSourceDescription(info.0, CFArrayGetValueAtIndex(sources.0, index))
        };
        if source.is_null() {
            return None;
        }
        let value = |key: &str| {
            let key = cf_string(key)?;
            // SAFETY: `source` is a CFDictionary and `key.0` a CFString.
            Some(unsafe { CFDictionaryGetValue(source, key.0) })
        };
        let text = |key| value(key).and_then(cf_text);
        let number = |key| value(key).and_then(cf_i64);
        let flag = |key| value(key).and_then(cf_bool);
        if text("Type").as_deref() != Some("InternalBattery") || flag("Is Present") == Some(false) {
            return None;
        }
        Some(Battery {
            charge_percent: charge_percent(number("Current Capacity")?, number("Max Capacity")?)?,
            state: BatteryState::new(
                text("Power Source State").as_deref() == Some("Battery Power"),
                flag("Is Charging") == Some(true),
                flag("Is Charged") == Some(true),
                number("Time to Empty"),
                number("Time to Full Charge"),
            ),
        })
    })
}

fn charge_percent(current: i64, max: i64) -> Option<u8> {
    (max > 0).then(|| {
        (current as f64 / max as f64 * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8
    })
}

/// The value of a CFBoolean, or `None` for null and other types.
fn cf_bool(value: CFTypeRef) -> Option<bool> {
    // SAFETY: a non-null `value` is a live CoreFoundation object.
    if value.is_null() || unsafe { CFGetTypeID(value) != CFBooleanGetTypeID() } {
        return None;
    }
    // SAFETY: `value` is a CFBoolean.
    Some(unsafe { CFBooleanGetValue(value) } != 0)
}

pub(crate) type CFTypeRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringEncoding = u32;
type IOObject = u32;
const UTF8: CFStringEncoding = 0x0800_0100;
/// `kCFNumberSInt64Type` from `<CoreFoundation/CFNumber.h>`.
const K_CF_NUMBER_SINT64_TYPE: isize = 4;

pub(crate) fn cf_string(text: &str) -> Option<Owned> {
    let text = CString::new(text).ok()?;
    // SAFETY: `text` is NUL-terminated and UTF-8 is a valid encoding.
    let raw = unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), UTF8) };
    (!raw.is_null()).then_some(Owned(raw))
}

/// A +1 CoreFoundation object released on drop.
pub(crate) struct Owned(pub(crate) CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a +1 CoreFoundation object.
            unsafe { CFRelease(self.0) }
        }
    }
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFDictionaryRef;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: CFDictionaryRef,
        existing: *mut u32,
    ) -> c_int;
    fn IOIteratorNext(iterator: u32) -> IOObject;
    fn IORegistryEntryCreateCFProperty(
        entry: IOObject,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(object: IOObject) -> c_int;
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(info: CFTypeRef) -> CFTypeRef;
    fn IOPSGetPowerSourceDescription(info: CFTypeRef, source: CFTypeRef) -> CFDictionaryRef;
    fn IOPMCopyAssertionsByProcess(assertions: *mut CFDictionaryRef) -> c_int;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: CFAllocatorRef,
        c_str: *const c_char,
        encoding: CFStringEncoding,
    ) -> CFStringRef;
    fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: CFStringRef) -> CFTypeRef;
    fn CFDictionaryGetCount(dictionary: CFDictionaryRef) -> isize;
    fn CFDictionaryGetKeysAndValues(
        dictionary: CFDictionaryRef,
        keys: *mut CFTypeRef,
        values: *mut CFTypeRef,
    );
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        size: isize,
        encoding: CFStringEncoding,
    ) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, number_type: isize, value_ptr: *mut c_void) -> u8;
    fn CFRelease(cf: CFTypeRef);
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
    fn tells_what_the_kernel_says_of_a_volume() {
        let mounts = mounts();
        let find = |on: &str| mounts.iter().find(|mount| mount.on == on).unwrap();
        let system = find("/");
        assert!(system.read_only && !system.hidden && system.kind == "apfs");
        let data = find(DATA_VOLUME);
        assert!(!data.read_only && data.hidden && data.from.starts_with("/dev/"));
        assert_eq!(mount_points().len(), mounts.len());
    }

    #[test]
    fn reads_its_own_process() {
        let pid = std::process::id() as pid_t;
        let info = short_info(pid).expect("own short info");
        assert!(info.start_ns.is_some_and(|start| start > 0));
        assert!(info.ppid > 0);
        assert!(!info.zombie);
        let identity = identity(pid).expect("own identity");
        assert!(identity.unique_id > 0);
        assert!(usage(pid, false, false).is_some_and(|usage| usage.footprint > 0));
        assert!(process_strings(pid).is_some());
        // launchd belongs to root: identity is readable, usage is not.
        assert!(super::identity(1).is_some());
        assert!(short_info(1).is_some_and(|info| info.start_ns.is_some_and(|s| s > 0)));
        assert!(user_name(current_uid()).is_some());
        assert!(
            home_dir(current_uid()).is_some_and(|home| home.starts_with('/') && !home.is_empty())
        );
        assert!(responsibility(pid).is_some());
        // Launchd jobs responsible for themselves, and live processes whose
        // responsible process still exists, count as having a living one.
        assert!(responsible_alive(pid));
        assert!(responsible_alive(1));
    }

    /// A `KERN_PROCARGS2` block as the kernel lays it out.
    fn procargs(path: &str, argv: &[&str], env: &[&str]) -> Vec<u8> {
        let mut block = format!("{path}\0").into_bytes();
        block.resize(block.len().next_multiple_of(8), 0);
        for text in argv.iter().chain(env) {
            block.extend_from_slice(text.as_bytes());
            block.push(0);
        }
        [&(argv.len() as i32).to_ne_bytes()[..], &block].concat()
    }

    #[test]
    fn reads_the_working_folder_and_the_mounts() {
        let own = std::env::current_dir().unwrap().canonicalize().unwrap();
        let read = working_folder(std::process::id() as pid_t).unwrap();
        assert_eq!(std::path::Path::new(&read), own);
        assert_eq!(working_folder(1), None);
        assert!(mount_points().iter().any(|mount| mount == "/"));
    }

    #[test]
    fn parses_the_procargs_block() {
        let env = ["PATH=/bin", "__CFBundleIdentifier=com.example.acme", "A=1"];
        // Every length of padding, with an ordinary and an empty `argv[0]`.
        for length in 1..=16 {
            let path = format!("/{}", "x".repeat(length));
            for argv0 in ["node", ""] {
                let block = procargs(&path, &[argv0, "p.js", "", "hunter2"], &env);
                let parsed = parse_procargs(&block).expect("parsed");
                assert_eq!(parsed.argv0.as_deref(), Some(argv0), "{path}");
                assert_eq!(parsed.args, ["p.js", "", "hunter2"], "{path}");
                assert_eq!(parsed.bundle_id.as_deref(), Some("com.example.acme"));
            }
        }
        let parsed = parse_procargs(&procargs("/bin/sleep", &["sleep"], &["A=1"])).unwrap();
        assert!(parsed.args.is_empty());
        assert_eq!(parsed.bundle_id, None);
        // The kernel leaves out the environment of protected processes.
        let parsed = parse_procargs(&procargs("/bin/ls", &["", "-l"], &[])).unwrap();
        assert_eq!(
            (parsed.argv0.as_deref(), &*parsed.args),
            (Some(""), &["-l".to_owned()][..])
        );
        // Started without arguments: the environment follows the path.
        let parsed = parse_procargs(&procargs("/bin/ls", &[], &env)).unwrap();
        assert_eq!(parsed.argv0, None);
        assert!(parsed.args.is_empty());
        assert_eq!(parsed.bundle_id.as_deref(), Some("com.example.acme"));
    }

    #[test]
    fn tells_a_launchd_job_from_an_app_that_was_opened() {
        for (env, job) in [
            (&["XPC_SERVICE_NAME=com.example.agent"][..], Some(true)),
            (
                &["XPC_SERVICE_NAME=application.com.example.acme.1.2"],
                Some(false),
            ),
            (&["XPC_SERVICE_NAME=0"], Some(false)),
            (&["A=1"], None),
            (&[], None),
        ] {
            let parsed = parse_procargs(&procargs("/bin/ls", &["ls"], env)).unwrap();
            assert_eq!(parsed.launchd_job, job, "{env:?}");
        }
    }

    #[test]
    fn a_block_that_fills_the_buffer_gives_nothing() {
        // It parses, but its beginning may be missing.
        let mut block = procargs("/bin/bash", &["bash", "p.sh"], &[]);
        let len = block.len();
        assert!(parse_procargs(&block).is_some());
        assert_eq!(parse_filled(&block, len), None);
        block.push(0);
        assert_eq!(parse_filled(&block, len).unwrap().args, ["p.sh"]);
    }

    #[test]
    fn a_block_of_another_shape_gives_nothing() {
        let block = procargs("/bin/bash", &["bash", "p.sh"], &[]);
        for length in 0..block.len() {
            assert_eq!(parse_procargs(&block[..length]), None, "{length}");
        }
        // Something other than padding after the path.
        let mut shifted = block.clone();
        shifted[4 + "/bin/bash".len() + 1] = b'x';
        assert_eq!(parse_procargs(&shifted), None);
        let mut endless = block;
        endless[..4].copy_from_slice(&i32::MAX.to_ne_bytes());
        assert_eq!(parse_procargs(&endless), None);
        assert_eq!(parse_procargs(&procargs("", &["bash", "p.sh"], &[])), None);
    }

    #[test]
    fn only_a_bundle_identifier_is_taken_from_the_environment() {
        for text in ["", "token hunter2", "/work/hunter2", "a\u{1b}[2J"] {
            let entry = format!("__CFBundleIdentifier={text}");
            let parsed = parse_procargs(&procargs("/bin/ls", &["ls"], &[&entry])).unwrap();
            assert_eq!(parsed.bundle_id, None, "{text}");
        }
    }

    #[test]
    fn real_processes_keep_an_empty_argv0() {
        use std::os::unix::process::CommandExt;
        let folder = std::env::temp_dir().join(format!("monirust-argv-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // The block holds the path as it was given: links of every length
        // cover every padding.
        for length in 1..=8 {
            let link = folder.join("x".repeat(length));
            std::os::unix::fs::symlink("/bin/cat", &link).unwrap();
            let mut child = crate::test_support::spawn(
                std::process::Command::new(&link)
                    .arg0("")
                    .args(["-u", "-"])
                    .stdin(std::process::Stdio::piped()),
            );
            let pid = child.id() as pid_t;
            let strings = process_strings(pid);
            let all = arguments(pid);
            let _ = child.kill();
            let _ = child.wait();
            let strings = strings.expect("strings");
            assert_eq!(strings.argv0.as_deref(), Some(""), "{length}");
            assert_eq!(strings.args, ["-u", "-"], "{length}");
            assert_eq!(all.unwrap(), ["", "-u", "-"], "{length}");
        }
        let _ = std::fs::remove_dir_all(&folder);
        assert!(!arguments(std::process::id() as pid_t).unwrap().is_empty());
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "takes the lock")]
    fn a_real_process_without_arguments_has_none() {
        let _guard = crate::test_support::spawn_lock();
        let mut pid: pid_t = 0;
        let mut attributes: libc::posix_spawnattr_t = std::ptr::null_mut();
        let nothing: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
        // SAFETY: the path is a C string, both lists end in a null pointer
        // and the attributes are initialised before use. The child starts
        // suspended, so it runs nothing before it is killed and reaped.
        let strings = unsafe {
            assert_eq!(libc::posix_spawnattr_init(&mut attributes), 0);
            let flags = libc::POSIX_SPAWN_START_SUSPENDED as libc::c_short;
            assert_eq!(libc::posix_spawnattr_setflags(&mut attributes, flags), 0);
            let status = libc::posix_spawn(
                &mut pid,
                c"/bin/cat".as_ptr(),
                std::ptr::null(),
                &attributes,
                nothing.as_ptr(),
                nothing.as_ptr(),
            );
            libc::posix_spawnattr_destroy(&mut attributes);
            assert_eq!(status, 0);
            let strings = arguments(pid);
            libc::kill(pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
            strings
        };
        assert_eq!(strings, Some(Vec::new()));
    }

    #[test]
    fn fd_record_layouts_match_the_kernel_abi() {
        assert_eq!(size_of::<PipeFdInfo>(), 184);
        assert_eq!(size_of::<SocketFdInfo>(), 792);
        assert_eq!(size_of::<VnodeFdInfoWithPath>(), 1200);
    }

    #[test]
    fn ifmib_records_match_the_kernel_abi() {
        assert_eq!(size_of::<IfData64>(), 128);
        assert_eq!(size_of::<IfMibData>(), 180);
        assert_eq!(std::mem::offset_of!(IfMibData, flags), 20);
        assert_eq!(std::mem::offset_of!(IfMibData, data), 52);
        assert_eq!(std::mem::offset_of!(IfData64, ifi_ibytes), 64);
        assert_eq!(std::mem::offset_of!(IfData64, ifi_obytes), 72);
    }

    fn ifmib(flags: u32, ibytes: u64, obytes: u64) -> Vec<u8> {
        let mut buf = vec![0u8; size_of::<IfMibData>()];
        buf[20..24].copy_from_slice(&flags.to_ne_bytes());
        buf[116..124].copy_from_slice(&ibytes.to_ne_bytes());
        buf[124..132].copy_from_slice(&obytes.to_ne_bytes());
        buf
    }

    #[test]
    fn parses_ifmib_and_excludes_loopback() {
        let mut buf = Vec::new();
        buf.extend(ifmib(0, 6_000_000_000, 800_000_000));
        buf.extend(ifmib(libc::IFF_LOOPBACK as u32, 9_000_000, 8_000_000));
        buf.extend(ifmib(libc::IFF_UP as u32, 250, 50));
        assert_eq!(
            parse_ifmibdata(&buf),
            NetworkTotals {
                sent: 800_000_050,
                received: 6_000_000_250,
            }
        );
        // Trailing partial records and empty buffers are ignored.
        assert_eq!(
            parse_ifmibdata(&buf[..buf.len() - 1]),
            NetworkTotals {
                sent: 800_000_000,
                received: 6_000_000_000,
            }
        );
        assert_eq!(parse_ifmibdata(&[]), NetworkTotals::default());
    }

    #[test]
    fn reads_wall_clock_start_time() {
        let pid = std::process::id() as pid_t;
        let now = now_unix_ns().expect("wall clock");
        let started = start_time(pid).expect("own start time");
        assert!(started <= now, "start time is in the past");
        assert!(
            now - started < 60 * 1_000_000_000,
            "start time is close to now"
        );
        // launchd belongs to root, and its start time is public too.
        let root_started = start_time(1).expect("launchd start time");
        assert!(root_started <= now);
    }

    #[test]
    fn host_statistics_are_readable() {
        let memory = memory_stats().expect("memory stats");
        assert!(memory.physical > 0 && memory.used > 0 && memory.used <= memory.physical);
        assert!(cpu_ticks().is_some_and(|ticks| ticks.idle > 0));
        assert!(matches!(
            memory_pressure(),
            MemoryPressure::Normal | MemoryPressure::Warning | MemoryPressure::Critical
        ));
        assert!(memory_pressure_free_percent().is_some_and(|free| (0.0..=100.0).contains(&free)));
    }

    #[test]
    fn reads_machine_network_totals() {
        let totals = network_totals().expect("interface counters");
        assert!(totals.received > 0 || totals.sent > 0);
        let later = network_totals().expect("interface counters");
        assert!(later.received >= totals.received);
        assert!(later.sent >= totals.sent);
    }

    #[test]
    fn pressure_level_maps_the_kernel_bits() {
        assert_eq!(MemoryPressure::from_level(1), MemoryPressure::Normal);
        assert_eq!(MemoryPressure::from_level(2), MemoryPressure::Warning);
        assert_eq!(MemoryPressure::from_level(4), MemoryPressure::Critical);
        assert_eq!(MemoryPressure::from_level(3), MemoryPressure::Warning);
        assert_eq!(MemoryPressure::from_level(5), MemoryPressure::Critical);
        assert_eq!(MemoryPressure::from_level(0), MemoryPressure::Normal);
        assert_eq!(MemoryPressure::Normal.index(), 0);
        assert_eq!(MemoryPressure::Warning.index(), 1);
        assert_eq!(MemoryPressure::Critical.index(), 2);
    }

    #[test]
    fn reads_threads_and_compressed_memory_of_own_process() {
        let pid = std::process::id() as pid_t;
        assert!(threads(pid).is_some_and(|count| count >= 1));
        assert!(compressed(pid).is_some());
        assert!(thread_count().is_some_and(|count| count > 0));
        // launchd belongs to root: its task figures are not disclosed.
        assert_eq!(threads(1), None);
        assert_eq!(compressed(1), None);
    }

    #[test]
    fn reads_machine_and_process_disk_counters() {
        let stats = disk_stats().expect("IOBlockStorageDriver statistics");
        assert!(stats.bytes_read > 0 || stats.bytes_written > 0);
        let pid = std::process::id() as pid_t;
        let without = usage(pid, false, false).expect("own usage");
        assert!(
            without.disk.is_none(),
            "disk counters are read only on request"
        );
        let before = usage(pid, true, false).expect("own usage with disk");
        let before_disk = before.disk.expect("requested disk counters");
        let path = std::env::temp_dir().join(format!("monirust-test-disk-{pid}"));
        let mut file = std::fs::File::create(&path).expect("temp file");
        use std::io::Write;
        file.write_all(&[0x5a; 1024 * 1024]).expect("write");
        file.sync_all().expect("sync");
        drop(file);
        let after = usage(pid, true, false).expect("own usage with disk");
        let after_disk = after.disk.expect("requested disk counters");
        let _ = std::fs::remove_file(&path);
        assert!(after_disk.bytes_written >= before_disk.bytes_written);
        assert!(
            after_disk.bytes_written > before_disk.bytes_written,
            "writing a file counts toward the process's disk bytes"
        );
    }

    #[test]
    fn energy_is_read_only_on_request() {
        // The layout of `struct rusage_info_v6` in the macOS SDK.
        assert_eq!(size_of::<RusageInfoV6>(), 464);
        assert_eq!(std::mem::offset_of!(RusageInfoV6, ri_energy_nj), 336);

        let pid = std::process::id() as pid_t;
        assert_eq!(usage(pid, false, false).expect("usage").energy_nj, None);
        let with = usage(pid, true, true).expect("usage with energy");
        assert!(with.footprint > 0 && with.cpu_ns > 0 && with.start_ns > 0);
        assert!(with.disk.is_some());
        // Another user's counters stay closed, whatever the flavor.
        assert!(usage(1, false, true).is_none());
    }

    #[test]
    fn a_zero_energy_counter_is_not_a_figure() {
        assert_eq!(disclosed_energy(0), None);
        assert_eq!(disclosed_energy(1), Some(1));
    }

    #[test]
    fn a_denied_read_does_not_turn_energy_off() {
        let rejected = AtomicBool::new(false);
        // launchd belongs to root: EPERM, whatever the flavor.
        assert!(usage_with(1, false, Some(RUSAGE_INFO_V6), &rejected).is_none());
        assert!(
            !rejected.load(Ordering::Relaxed),
            "a denied read is not an unknown flavor"
        );
    }

    #[test]
    fn a_rejected_energy_flavor_is_not_requested_again() {
        let pid = std::process::id() as pid_t;
        let rejected = AtomicBool::new(true);
        // Tells the two apart only on a Mac that counts energy.
        let usage = usage_with(pid, true, Some(RUSAGE_INFO_V6), &rejected).expect("V4 usage");
        assert_eq!(usage.energy_nj, None);
        assert!(usage.footprint > 0 && usage.cpu_ns > 0 && usage.start_ns > 0);
        assert!(usage.disk.is_some());
    }

    #[test]
    fn a_macos_without_the_energy_flavor_still_reads_the_rest() {
        let pid = std::process::id() as pid_t;
        let rejected = AtomicBool::new(false);
        // No macOS knows flavor 99; it stands for V6 on an older one.
        for _ in 0..2 {
            let usage = usage_with(pid, true, Some(99), &rejected).expect("falls back to V4");
            assert!(usage.footprint > 0 && usage.cpu_ns > 0);
            assert!(usage.disk.is_some());
            assert_eq!(usage.energy_nj, None);
            assert!(rejected.load(Ordering::Relaxed), "not tried again");
        }
    }

    #[test]
    fn battery_state_follows_the_power_source() {
        use BatteryState::*;
        let state = BatteryState::new;
        assert_eq!(
            state(true, false, false, Some(192), Some(0)),
            Discharging {
                minutes_left: Some(192)
            }
        );
        assert_eq!(
            state(true, false, false, Some(-1), Some(-1)),
            Discharging { minutes_left: None },
            "-1 means still calculating"
        );
        assert_eq!(
            state(false, true, false, Some(0), Some(65)),
            Charging {
                minutes_to_full: Some(65)
            }
        );
        assert_eq!(
            state(false, true, false, Some(0), Some(-1)),
            Charging {
                minutes_to_full: None
            }
        );
        assert_eq!(state(false, false, false, Some(0), Some(0)), NotCharging);
        assert_eq!(state(false, false, true, Some(0), Some(0)), Charged);
        assert_eq!(charge_percent(80, 100), Some(80));
        assert_eq!(charge_percent(3450, 4363), Some(79));
        assert_eq!(charge_percent(1, 0), None);
    }

    #[test]
    fn only_active_sleep_assertions_count() {
        for kind in SLEEP_ASSERTIONS {
            assert!(assertion_prevents_sleep(kind, 255), "{kind}");
            assert!(!assertion_prevents_sleep(kind, 0), "{kind} turned off");
        }
        for kind in ["InternalPreventSleep", "DenySystemSleep"] {
            assert!(assertion_prevents_sleep(kind, 255), "{kind}");
        }
        for kind in ["UserIsActive", "BackgroundTask", "PreventDiskIdle", ""] {
            assert!(!assertion_prevents_sleep(kind, 255), "{kind}");
        }
    }

    #[test]
    fn a_process_prevents_sleep_while_it_holds_an_assertion() {
        // `caffeinate -i` takes an idle sleep assertion and `-d` a display
        // one; both end with the process, at the latest after five seconds.
        for flag in ["-i", "-d"] {
            let mut child = crate::test_support::spawn(
                std::process::Command::new("/usr/bin/caffeinate").args([flag, "-t", "5"]),
            );
            let pid = child.id() as pid_t;
            let mut pids = HashSet::new();
            let mut listed = |expected: bool| {
                (0..100).any(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    processes_preventing_sleep(&mut pids) && pids.contains(&pid) == expected
                })
            };
            let held = listed(true);
            let _ = child.kill();
            let _ = child.wait();
            assert!(held, "caffeinate {flag} is listed");
            assert!(listed(false), "caffeinate {flag} is gone");
        }
    }

    #[test]
    fn signal_checks_identity_first() {
        let mut child =
            crate::test_support::spawn(std::process::Command::new("/bin/sleep").arg("600"));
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
        // A daemon launchd started as root, not a setuid tool such as `top`
        // or `ps` that this user launched (its real uid is ours, so the
        // kernel lets us signal it).
        let mut pids = Vec::new();
        list_pids(&mut pids);
        let root = pids
            .into_iter()
            .find(|&pid| {
                pid > 1 && short_info(pid).is_some_and(|info| info.uid == 0 && info.ppid == 1)
            })
            .expect("a root process");
        let root_identity = super::identity(root).unwrap();
        assert_eq!(signal(root, root_identity, 0), Err(SignalError::Denied));
    }
}
