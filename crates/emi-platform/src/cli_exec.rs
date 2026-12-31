//! Direct (shell-less) CLI execution with bounded output capture and timeout enforcement.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use emi_core::{truncate_utf8, CliOutput, TOOL_OUTPUT_MAX_BYTES};

use crate::PlatformError;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const STDERR_RESERVED_BYTES: usize = 1024;
const PIPE_DRAIN_CHUNK: usize = 4096;
const POST_EXIT_RECV_TIMEOUT: Duration = Duration::from_millis(250);

/// Resolves `program` on `PATH` using `which`.
pub fn probe_path(program: &str) -> Option<PathBuf> {
    let trimmed = program.trim();
    if trimmed.is_empty() {
        return None;
    }
    which::which(trimmed).ok()
}

/// Spawns `program` directly with `args` in `cwd` (never invoking `sh` or `cmd.exe`),
/// caps captured stdout/stderr to `TOOL_OUTPUT_MAX_BYTES` combined, and kills/reaps the
/// child process if `timeout` elapses.
pub fn run_cli_direct(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<CliOutput, PlatformError> {
    run_cli_direct_capped(program, args, cwd, timeout, TOOL_OUTPUT_MAX_BYTES)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn run_cli_direct_capped(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    max_bytes: usize,
) -> Result<CliOutput, PlatformError> {
    let trimmed = program.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::new("program name must not be empty"));
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| PlatformError::new("timeout duration overflows Instant"))?;

    let mut child = Command::new(trimmed)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| PlatformError::new(format!("failed to spawn '{trimmed}': {err}")))?;

    let stdout_rx = child
        .stdout
        .take()
        .map(|r| spawn_bounded_reader(r, max_bytes));
    let stderr_rx = child
        .stderr
        .take()
        .map(|r| spawn_bounded_reader(r, max_bytes));

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(PlatformError::new(format!(
                        "command '{trimmed}' timed out after {} ms",
                        timeout.as_millis()
                    )));
                }
                let remaining = deadline.saturating_duration_since(now);
                thread::sleep(remaining.min(POLL_INTERVAL));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::new(format!(
                    "failed waiting for '{trimmed}': {err}"
                )));
            }
        }
    };

    let stdout_bytes = recv_bytes(stdout_rx);
    let stderr_bytes = recv_bytes(stderr_rx);

    let (stdout, stderr) = cap_combined_output(
        &String::from_utf8_lossy(&stdout_bytes),
        &String::from_utf8_lossy(&stderr_bytes),
        max_bytes,
    );

    Ok(CliOutput {
        exit_code: status.code(),
        stdout,
        stderr,
    })
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut captured = Vec::new();
        let mut buf = [0u8; PIPE_DRAIN_CHUNK];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if captured.len() < max_bytes {
                        let room = max_bytes - captured.len();
                        captured.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(captured);
    });
    rx
}

fn recv_bytes(rx: Option<mpsc::Receiver<Vec<u8>>>) -> Vec<u8> {
    match rx {
        Some(rx) => rx.recv_timeout(POST_EXIT_RECV_TIMEOUT).unwrap_or_default(),
        None => Vec::new(),
    }
}

fn cap_combined_output(stdout_raw: &str, stderr_raw: &str, max_bytes: usize) -> (String, String) {
    let mut stdout = truncate_utf8(stdout_raw, max_bytes);
    let mut stderr = truncate_utf8(stderr_raw, max_bytes);
    if stdout.len() + stderr.len() <= max_bytes {
        return (stdout, stderr);
    }

    let stderr_budget = stderr.len().min(STDERR_RESERVED_BYTES.min(max_bytes));
    let stdout_budget = max_bytes - stderr_budget;
    stdout = truncate_utf8(&stdout, stdout_budget);
    stderr = truncate_utf8(&stderr, max_bytes - stdout.len());
    (stdout, stderr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_combined_output_preserves_4kb_limit_and_utf8() {
        let big_out = "á".repeat(4000);
        let big_err = "é".repeat(2000);
        let (out, err) = cap_combined_output(&big_out, &big_err, TOOL_OUTPUT_MAX_BYTES);
        assert!(out.len() + err.len() <= TOOL_OUTPUT_MAX_BYTES);
        assert!(!out.is_empty());
        assert!(!err.is_empty());
    }
}
