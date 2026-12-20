//! Linux-only OS-level performance and process-lifecycle primitives (T0.3).
//!
//! Everything in this module is advisory. A refused syscall (missing
//! permission, old kernel, container seccomp policy) must never affect
//! correctness, so callers treat every helper as a best-effort hint and keep
//! the buffered read / normal-priority path as the fallback.
//!
//! The server crate itself is Linux-only (`compile_error!` in `lib.rs`); the
//! non-Linux arms below are explicit no-ops so this module can still be read
//! and ported without implying cross-platform support.

#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::path::Path;

// ---------------------------------------------------------------- allocator

/// glibc allocator policy for a long-lived daemon.
///
/// `M_ARENA_MAX=1` prevents every `tokio` and `sqlx` worker from growing its
/// own malloc arena (the multi-arena RSS-fragmentation failure mode). The
/// thresholds route large one-shot allocations (EPUB HTML buffers, cover
/// decode RGBA slabs, archive entry reads) through `mmap` so that peak bursts
/// return physical pages to the kernel when freed instead of permanently
/// raising the heap high-water mark.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn tune_allocator() {
    // SAFETY: `mallopt` only reads integer arguments and reports failure
    // through its return value; no pointer crosses this boundary.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
    // SAFETY: as above; integer-only allocator tuning.
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
    // SAFETY: as above; integer-only allocator tuning.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 512 * 1024);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn tune_allocator() {}

/// Return free heap pages to the kernel (glibc only; no-op elsewhere).
///
/// Called at deterministic burst boundaries only (a library scan finished, a
/// cover thumbnail batch completed, a large write batch was flushed), never on
/// a per-request path, so the daemon does not pay a trim syscall constantly.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn malloc_trim() {
    // SAFETY: `malloc_trim` has no pointer preconditions; it inspects the
    // allocator's internal free lists and releases whatever it can.
    unsafe {
        _ = libc::malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn malloc_trim() {}

// ------------------------------------------------------------------- priority

/// Demote the calling thread to `SCHED_IDLE` / `IOPRIO_CLASS_IDLE`.
///
/// Best-effort only: a permission or kernel refusal must never affect
/// correctness, so the outcome is discarded. Used by background work that must
/// yield completely to HTTP handlers and interactive page/chapter reads: the
/// startup database warmer, `fd` scanner workers, and cover thumbnail workers.
#[cfg(target_os = "linux")]
pub fn demote_current() {
    // SAFETY: `SYS_gettid` takes no pointers and returns the calling thread id.
    let tid = unsafe { libc::syscall(libc::SYS_gettid) };
    if let Ok(tid) = u32::try_from(tid) {
        set_idle_priority(tid);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn demote_current() {}

/// Demote one task: `SCHED_IDLE` for CPU and `IOPRIO_CLASS_IDLE` for block I/O.
///
/// Returns `true` only when both syscalls were accepted. Used by the
/// `scan_write` pool setup, which snapshots `/proc/self/task`, opens the
/// single-connection writer, probes `/proc/self/task/<tid>/comm` for freshly
/// spawned `sqlx-sqlite-wor*` workers, and demotes the new TIDs one by one.
#[cfg(target_os = "linux")]
pub fn set_idle_priority(tid: u32) -> bool {
    // Stable Linux ABI values: `SCHED_IDLE` is exposed by libc on some
    // targets only, and the ioprio constants are not exposed at all, so they
    // are spelled out here (matching musika/src/linux.rs).
    const SCHED_IDLE: libc::c_int = 5;
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_IDLE: libc::c_int = 3;

    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: `tid` is a task id supplied by the caller (0 means the calling
    // thread) and `param` is a fully initialised `sched_param`; the call only
    // reads those values and reports failure through its return value.
    let sched = unsafe { libc::sched_setscheduler(tid as libc::pid_t, SCHED_IDLE, &param) };
    // SAFETY: raw `ioprio_set(2)` with integer-only arguments; the kernel
    // validates the target task and class and reports errors through the
    // return value, so no memory-safety precondition can be violated.
    let io = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            tid as libc::c_int,
            IOPRIO_CLASS_IDLE << 13,
        ) as libc::c_int
    };
    sched == 0 && io == 0
}

#[cfg(not(target_os = "linux"))]
pub fn set_idle_priority(_tid: u32) -> bool {
    false
}

// ------------------------------------------------------------------ page cache

/// Warm `path` into the page cache without copying it into userspace.
///
/// Issues `readahead(2)` for the whole file plus `posix_fadvise(WILLNEED)` so
/// the kernel starts the I/O immediately; the HTTP listener never waits for
/// this. Typed failures cover validation only: [`std::io::ErrorKind::NotFound`]
/// when the path does not exist and [`std::io::ErrorKind::InvalidInput`] when
/// it is not a regular file (directories and special files are refused rather
/// than read). The advice calls themselves are advisory, so a refused hint
/// (unsupported filesystem) is deliberately ignored.
#[cfg(target_os = "linux")]
pub fn prefetch_file(path: &Path) -> std::io::Result<()> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let fd = file.as_raw_fd();
    let len = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    // SAFETY: `fd` is open for the duration of both calls; `readahead` only
    // queues kernel readahead for the open file description and reports
    // unsupported advice through its return value.
    let _ = unsafe { libc::readahead(fd, 0, len) };
    // SAFETY: `fd` is still open; `posix_fadvise` only inspects the open file
    // description and reports invalid advice through its return value.
    let _ = unsafe { libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_WILLNEED) };
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn prefetch_file(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Ask the kernel to keep `path` in the page cache for an upcoming read.
///
/// Lighter than [`prefetch_file`]: no readahead window is queued, the advice
/// only tells the kernel the pages will be needed soon. Best-effort; the
/// opened file is dropped immediately.
#[cfg(target_os = "linux")]
pub fn advise_willneed(path: &Path) -> std::io::Result<()> {
    let file = std::fs::File::open(path)?;
    // SAFETY: `file` keeps the descriptor open for the duration of the call;
    // `posix_fadvise` only inspects the open file description and reports
    // unsupported advice through its return value.
    let _ = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_WILLNEED) };
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn advise_willneed(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

// --------------------------------------------------------------- child spawn

/// Mark every inherited descriptor above stdio close-on-exec.
///
/// Installed as a `pre_exec` hook before spawning the `fd` scanner and the
/// DjVu/archive helper subprocesses: SQLite, epoll and socket descriptors must
/// never leak into a child. The call is async-signal-safe and allocates
/// nothing, which is exactly what the window between `fork` and `exec` allows.
/// A refused call (old kernel, restricted seccomp) is reported through the
/// return value; it is best-effort, so the reference hook keeps going.
#[cfg(target_os = "linux")]
pub fn close_inherited_fds() -> std::io::Result<()> {
    // SAFETY: `close_range` only marks descriptor flags in the calling
    // process; the range starts at fd 3 so stdio is untouched, and a refused
    // call is reported through the return value.
    let _ = unsafe { libc::close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int) };
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn close_inherited_fds() -> std::io::Result<()> {
    Ok(())
}

/// Install the async-signal-safe child-hardening `pre_exec` hook on `command`.
///
/// The hook marks inherited descriptors close-on-exec ([`close_inherited_fds`])
/// and demotes the child to idle CPU/IO priority ([`demote_current`]) before
/// `exec`. Both are plain syscall wrappers that allocate nothing. This is the
/// safe wrapper around [`std::os::unix::process::CommandExt::pre_exec`]; the
/// unsafe contract is satisfied by the hook body.
#[cfg(target_os = "linux")]
pub fn install_pre_exec_hook(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: the closure runs in the forked child between `fork` and `exec`
    // and only calls async-signal-safe syscall wrappers (`close_range`,
    // `getpid`, `sched_setscheduler`, `ioprio_set`) that allocate nothing and
    // touch no state shared with other threads.
    unsafe {
        command.pre_exec(|| {
            close_inherited_fds()?;
            demote_current();
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn install_pre_exec_hook(_command: &mut std::process::Command) {}

// ---------------------------------------------------------------------- RSS

/// Current process resident set size in KiB.
///
/// Reads `Rss:` from `/proc/self/smaps_rollup` and falls back to `VmRSS:` in
/// `/proc/self/status` when the rollup file is unavailable. Returns `None`
/// instead of panicking when neither file yields a value; the admin
/// diagnostics endpoint treats a missing probe as "unknown", not as an error.
#[cfg(target_os = "linux")]
pub fn rss_kib() -> Option<u64> {
    if let Ok(rollup) = std::fs::read_to_string("/proc/self/smaps_rollup")
        && let Some(kib) = parse_proc_kib(&rollup, "Rss:")
    {
        return Some(kib);
    }
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_proc_kib(&status, "VmRSS:")
}

#[cfg(target_os = "linux")]
fn parse_proc_kib(text: &str, prefix: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix(prefix)?;
        rest.split_whitespace().next()?.parse::<u64>().ok()
    })
}

#[cfg(not(target_os = "linux"))]
pub fn rss_kib() -> Option<u64> {
    None
}

// ------------------------------------------------------------------ sd_notify

/// Send one `sd_notify(3)` datagram to the socket named by `NOTIFY_SOCKET`.
///
/// `NOTIFY_SOCKET` is either an absolute filesystem path (systemd's usual
/// choice) or an `@`-prefixed abstract socket name, which is translated to the
/// Linux abstract namespace. When the variable is unset or empty this is a
/// silent no-op, so callers may invoke it unconditionally. No external systemd
/// crate is involved: one unconnected Unix datagram write.
#[cfg(target_os = "linux")]
pub fn sd_notify(message: &str) -> std::io::Result<()> {
    match notify_socket_addr()? {
        Some(addr) => send_datagram(&addr, message),
        None => Ok(()),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn sd_notify(_message: &str) -> std::io::Result<()> {
    Ok(())
}

/// Tell systemd the service finished startup and can accept work (`READY=1`).
pub fn notify_ready() {
    notify_best_effort("READY=1");
}

/// Publish the one-line human-readable service state (`STATUS=...`).
pub fn notify_status(status: &str) {
    let payload = format!("STATUS={status}");
    notify_best_effort(&payload);
}

/// Tell systemd the ordered graceful shutdown sequence started (`STOPPING=1`).
pub fn notify_stopping() {
    notify_best_effort("STOPPING=1");
}

fn notify_best_effort(message: &str) {
    if let Err(error) = sd_notify(message) {
        tracing::debug!(%error, %message, "sd_notify datagram failed");
    }
}

/// Resolve `NOTIFY_SOCKET` to a Unix datagram address, or `None` to no-op.
#[cfg(target_os = "linux")]
fn notify_socket_addr() -> std::io::Result<Option<std::os::unix::net::SocketAddr>> {
    parse_notify_socket(std::env::var_os("NOTIFY_SOCKET").as_deref())
}

/// Parse the raw `NOTIFY_SOCKET` value (separated out so it can be tested
/// without mutating the process environment).
#[cfg(target_os = "linux")]
fn parse_notify_socket(
    value: Option<&std::ffi::OsStr>,
) -> std::io::Result<Option<std::os::unix::net::SocketAddr>> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::SocketAddr;

    let Some(value) = value else {
        return Ok(None);
    };
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return Ok(None);
    }
    if let Some(name) = bytes.strip_prefix(b"@") {
        return SocketAddr::from_abstract_name(name).map(Some);
    }
    SocketAddr::from_pathname(Path::new(value)).map(Some)
}

#[cfg(target_os = "linux")]
fn send_datagram(addr: &std::os::unix::net::SocketAddr, message: &str) -> std::io::Result<()> {
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    socket.send_to_addr(message.as_bytes(), addr).map(|_| ())
}

// --------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    use std::time::Duration;

    #[test]
    fn rss_kib_reports_nonzero_on_linux() {
        let kib = rss_kib().expect("/proc/self/smaps_rollup or /proc/self/status must report RSS");
        assert!(kib > 0, "RSS probe returned {kib} KiB");
    }

    #[test]
    fn prefetch_file_rejects_missing_path_and_directories() {
        let dir = tempfile::tempdir().expect("scratch dir");
        let missing = dir.path().join("does-not-exist.epub");
        let missing_error = prefetch_file(&missing).expect_err("missing path must be refused");
        assert_eq!(missing_error.kind(), std::io::ErrorKind::NotFound);

        let directory_error = prefetch_file(dir.path()).expect_err("directory must be refused");
        assert_eq!(directory_error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn prefetch_file_accepts_a_temp_file() {
        let dir = tempfile::tempdir().expect("scratch dir");
        let path = dir.path().join("chapter.cbz");
        std::fs::write(&path, b"page-cache-warming fixture").expect("write fixture");
        prefetch_file(&path).expect("regular file must be accepted");
        advise_willneed(&path).expect("regular file advice must be accepted");
    }

    #[test]
    fn allocator_tuning_and_trim_are_callable() {
        // Both are process-wide and idempotent; exercising the syscall wrappers
        // here is what keeps the unsafe blocks covered.
        tune_allocator();
        malloc_trim();
        // A second trim must also be harmless at a deterministic boundary.
        malloc_trim();
    }

    #[test]
    fn sd_notify_socket_parsing_handles_unset_abstract_and_path_names() {
        assert!(matches!(parse_notify_socket(None), Ok(None)));
        assert!(matches!(
            parse_notify_socket(Some(std::ffi::OsStr::new(""))),
            Ok(None)
        ));

        let dir = tempfile::tempdir().expect("scratch dir");
        let path = dir.path().join("notify.sock");
        let from_path = parse_notify_socket(Some(path.as_os_str()))
            .expect("path socket")
            .expect("resolved socket");
        assert_eq!(from_path.as_pathname(), Some(path.as_path()));

        let abstract_name = b"luthesca-notify-test";
        let raw = std::ffi::OsString::from("@luthesca-notify-test");
        let from_abstract = parse_notify_socket(Some(raw.as_os_str()))
            .expect("abstract socket")
            .expect("resolved socket");
        assert_eq!(from_abstract.as_abstract_name(), Some(&abstract_name[..]));
    }

    #[test]
    fn sd_notify_datagram_reaches_a_unix_socket() {
        let dir = tempfile::tempdir().expect("scratch dir");
        let path = dir.path().join("notify.sock");
        let listener = UnixDatagram::bind(&path).expect("bind notify socket");
        listener
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        let addr = SocketAddr::from_pathname(&path).expect("socket address");

        send_datagram(&addr, "READY=1\nSTATUS=testing").expect("send datagram");

        let mut buffer = [0u8; 64];
        let len = listener.recv(&mut buffer).expect("receive datagram");
        assert_eq!(&buffer[..len], b"READY=1\nSTATUS=testing");
    }
}
