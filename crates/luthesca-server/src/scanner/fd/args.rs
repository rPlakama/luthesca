//! `fd` process plumbing: argument vector, spawn + `pre_exec` throttling,
//! NUL-stream pumping and the cancellable discovery driver.
//!
//! Kept out of `fd/mod.rs` to hold the repository's <800 LOC per-file ceiling.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead as _, Read as _};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader as AsyncBufReader};
use tokio::sync::mpsc::UnboundedSender;

use crate::formats::SCAN_EXTENSIONS;
use crate::scanner::{ScanCancellation, ScanError, ScanResult, ScanWarning, ScanWarningCode};

use super::ValidatedRoot;

/// Longest `fd` stderr tail retained for diagnostics.
const MAX_STDERR_BYTES: usize = 8 * 1024;
pub const FD_BASE_ARGS: &[&str] = &[
    "--print0",
    "--type",
    "file",
    "--no-hidden",
    "--no-ignore",
    "--no-follow",
];
// ---------------------------------------------------------------------------
// fd process construction.
// ---------------------------------------------------------------------------

/// Build the exact `fd` argument vector for the validated roots.
///
/// Exposed for tests/diagnostics: the extension list is
/// [`crate::formats::SCAN_EXTENSIONS`] (single source of truth), the search
/// pattern is `.` and the roots are canonical absolute paths.
#[must_use]
pub fn build_fd_args(roots: &[ValidatedRoot]) -> Vec<OsString> {
    let mut args: Vec<OsString> = FD_BASE_ARGS.iter().map(OsString::from).collect();
    for extension in SCAN_EXTENSIONS {
        args.push(OsString::from("-e"));
        args.push(OsString::from(*extension));
    }
    args.push(OsString::from("."));
    args.extend(
        roots
            .iter()
            .map(|root| root.canonical.as_os_str().to_os_string()),
    );
    args
}

/// Build the throttled `fd` child command.
fn build_fd_command(fd_bin: &Path, roots: &[ValidatedRoot]) -> Command {
    let mut command = Command::new(fd_bin);
    command
        .args(build_fd_args(roots))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    install_child_throttle(&mut command);
    command
}

/// Install the `pre_exec` hook that demotes and sanitizes the `fd` child.
fn install_child_throttle(command: &mut Command) {
    // SAFETY: `pre_exec` runs this closure in the forked child between `fork`
    // and `execve`. The closure only calls async-signal-safe syscalls
    // (`sched_setscheduler`, `ioprio_set`, `close_range`/`close`), allocates
    // nothing, never touches the Rust runtime or locks, and always returns
    // `Ok`, which is exactly what the `pre_exec` contract requires.
    unsafe {
        command.pre_exec(|| {
            demote_child_to_idle();
            close_inherited_fds();
            Ok(())
        });
    }
}

/// Demote the forked child to `SCHED_IDLE` + `IOPRIO_CLASS_IDLE` (best effort).
///
/// Runs in the `pre_exec` window: no allocation, no Rust runtime calls.
fn demote_child_to_idle() {
    // libc does not expose SCHED_IDLE for Linux, only the scheduler constant value.
    const SCHED_IDLE: libc::c_int = 5;
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_IDLE: libc::c_int = 3;
    const IOPRIO_CLASS_SHIFT: libc::c_int = 13;

    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: pid 0 targets the calling (child) task; `param` is a fully
    // initialized `sched_param`; the kernel only reads it and reports failure
    // through the return value, which is deliberately best-effort.
    let _ = unsafe { libc::sched_setscheduler(0, SCHED_IDLE, &param) };
    // SAFETY: raw `ioprio_set(2)` with integer-only arguments (who=process,
    // pid=self, class=IOPRIO_CLASS_IDLE); the kernel validates them and the
    // best-effort failure is reported through the return value.
    let _ = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0,
            IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT,
        )
    };
}

/// Mark every inherited descriptor above stdio close-on-exec (best effort).
///
/// Runs in the `pre_exec` window; async-signal-safe and allocation-free.
fn close_inherited_fds() {
    // SAFETY: `close_range` only mutates descriptor flags in the calling child
    // process. The range starts at fd 3 so stdin/stdout/stderr (and the fd
    // child's already-wired stdout pipe, which is fd 1) are untouched. Old
    // kernels/filesystems report ENOSYS through the return value.
    let result = unsafe {
        libc::close_range(
            3,
            libc::c_uint::MAX,
            libc::CLOSE_RANGE_CLOEXEC as libc::c_int,
        )
    };
    if result != 0 {
        for fd in 3..=4096 {
            // SAFETY: `close(2)` on a descriptor >= 3 that the child never uses
            // is async-signal-safe; a failure (already closed descriptor) is
            // reported through the return value and deliberately ignored.
            let _ = unsafe { libc::close(fd) };
        }
    }
}

///
/// Works on raw bytes: paths do not need to be valid UTF-8 (they are built with
/// `OsStr::from_bytes`), may contain spaces, quotes or newlines, and the final
/// record is emitted even if the stream does not end with a trailing NUL.
pub async fn stream_nul_paths<R, F>(
    reader: R,
    cancellation: Option<&ScanCancellation>,
    mut on_path: F,
) -> ScanResult<u64>
where
    R: AsyncRead + Unpin,
    F: FnMut(PathBuf),
{
    let mut reader = AsyncBufReader::new(reader);
    let mut buffer: Vec<u8> = Vec::with_capacity(4096);
    let mut count: u64 = 0;
    loop {
        buffer.clear();
        let read = tokio::select! {
            result = reader.read_until(0, &mut buffer) => result.map_err(ScanError::FdRead)?,
            () = wait_for_cancellation(cancellation) => return Err(ScanError::Cancelled),
        };
        if read == 0 {
            break;
        }
        if buffer.last() == Some(&0) {
            buffer.pop();
        }
        if buffer.is_empty() {
            continue;
        }
        count += 1;
        on_path(PathBuf::from(OsStr::from_bytes(&buffer)));
    }
    Ok(count)
}

/// Future that resolves when cancellation is requested, or never when disabled.
async fn wait_for_cancellation(cancellation: Option<&ScanCancellation>) {
    match cancellation {
        Some(cancellation) => cancellation.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

/// One item streamed from the `fd` stdout pump thread to the async scan loop.
enum FdStreamItem {
    /// Raw NUL-delimited path bytes decoded to the platform `OsStr` form.
    Path(PathBuf),
    /// Fatal I/O error while reading the child's stdout.
    Failed(std::io::Error),
}

/// Blocking thread body: read NUL-separated `fd --print0` stdout records.
///
/// Runs in its own thread because `tokio::process` is not enabled for this
/// crate; the async scan loop still reacts to cancellation because killing the
/// child closes this pipe (and the receiver being dropped makes `send` fail).
fn pump_fd_stdout(stdout: std::process::ChildStdout, sender: &UnboundedSender<FdStreamItem>) {
    let mut reader = std::io::BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(0, &mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                if buffer.last() == Some(&0) {
                    buffer.pop();
                }
                if buffer.is_empty() {
                    continue;
                }
                let path = PathBuf::from(OsStr::from_bytes(&buffer));
                if sender.send(FdStreamItem::Path(path)).is_err() {
                    break;
                }
            }
            Err(error) => {
                let _ = sender.send(FdStreamItem::Failed(error));
                break;
            }
        }
    }
}

fn truncate_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = text[..end].to_owned();
    truncated.push_str(" ... (truncated)");
    truncated
}

/// Stage 1 driver: spawn the throttled `fd` child, stream NUL-separated paths and
/// collect `fd` stderr diagnostics.
///
/// Returns raw absolute paths (root attribution/sorting is done by
/// [`super::FdScanner`]). The child is killed on cancellation.
pub(crate) async fn discover_paths(
    fd_bin: &Path,
    roots: &[ValidatedRoot],
    cancellation: Option<&ScanCancellation>,
) -> ScanResult<(Vec<PathBuf>, Vec<ScanWarning>)> {
    let mut command = build_fd_command(fd_bin, roots);
    let mut child = command.spawn().map_err(|source| ScanError::FdSpawn {
        bin: fd_bin.to_path_buf(),
        source,
    })?;
    let stdout = child.stdout.take().ok_or_else(|| ScanError::FdSpawn {
        bin: fd_bin.to_path_buf(),
        source: std::io::Error::other("fd stdout pipe was not wired"),
    })?;
    let stderr_pipe = child.stderr.take();

    // `tokio::process` needs a Cargo feature this crate does not enable and
    // blocking `read_until` cannot be cancelled, so stdout/stderr are pumped by
    // dedicated threads and consumed through an unbounded channel; the async
    // side can still react to cancellation immediately by killing fd.
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let reader_thread = std::thread::Builder::new()
        .name("luthesca-fd-stdout".to_owned())
        .spawn(move || pump_fd_stdout(stdout, &sender))
        .map_err(|source| ScanError::FdThread { source })?;
    let stderr_thread = stderr_pipe.and_then(|mut pipe| {
        std::thread::Builder::new()
            .name("luthesca-fd-stderr".to_owned())
            .spawn(move || {
                let mut buffer = Vec::new();
                let _ = pipe.read_to_end(&mut buffer);
                buffer
            })
            .ok()
    });

    let mut discovered = Vec::new();
    let mut read_error = None;
    let mut cancelled = false;
    loop {
        tokio::select! {
            item = receiver.recv() => match item {
                Some(FdStreamItem::Path(path)) => discovered.push(path),
                Some(FdStreamItem::Failed(error)) => {
                    read_error = Some(error);
                    break;
                }
                None => break,
            },
            () = wait_for_cancellation(cancellation) => {
                cancelled = true;
                break;
            }
        }
    }
    // Dropping the receiver makes the next sender call fail (thread exits);
    // killing fd closes the stdout pipe so a blocked reader also reaches EOF.
    drop(receiver);
    if cancelled || read_error.is_some() {
        let _ = child.kill();
    }
    let _ = reader_thread.join();
    let wait_result = child.wait();
    let stderr_bytes = match stderr_thread {
        Some(thread) => thread.join().unwrap_or_default(),
        None => Vec::new(),
    };
    if cancelled {
        return Err(ScanError::Cancelled);
    }
    let status = wait_result.map_err(ScanError::FdRead)?;
    if let Some(error) = read_error {
        return Err(ScanError::FdRead(error));
    }
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    let stderr_snippet = truncate_text(&stderr_text, MAX_STDERR_BYTES);
    if !status.success() {
        return Err(ScanError::FdFailed {
            bin: fd_bin.to_path_buf(),
            status: status.to_string(),
            stderr: stderr_snippet,
        });
    }
    let mut warnings = Vec::new();
    if !stderr_snippet.trim().is_empty() {
        warnings.push(ScanWarning::new(ScanWarningCode::FdStderr, stderr_snippet));
    }
    Ok((discovered, warnings))
}
