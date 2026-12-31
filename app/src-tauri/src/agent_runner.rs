//! Supervised `emi-agent` sidecar runner with hard timeout and `Drop` kill/reap guard.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use emi_core::{
    AgentEvent, AgentRequest, ConfirmResponse, ProviderKind, CLOUD_AGENT_TIMEOUT_SECS,
    LOCAL_AGENT_TIMEOUT_SECS,
};

const SIDECAR_BASE_NAME: &str = "emi-agent";

/// Resolves the `emi-agent` sidecar path next to the current daemon executable.
pub fn resolve_sidecar_path() -> io::Result<PathBuf> {
    let current = std::env::current_exe()?;
    let parent = current
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "current_exe has no parent dir"))?;
    let bin_name = if cfg!(windows) {
        format!("{SIDECAR_BASE_NAME}.exe")
    } else {
        SIDECAR_BASE_NAME.to_string()
    };
    Ok(parent.join(bin_name))
}

/// Returns the hard execution timeout for `kind` (`120 s` local / `60 s` cloud).
pub fn timeout_for_provider(kind: ProviderKind) -> Duration {
    match kind {
        ProviderKind::Llama | ProviderKind::Ollama => Duration::from_secs(LOCAL_AGENT_TIMEOUT_SECS),
        ProviderKind::OpenAi | ProviderKind::Gemini | ProviderKind::Anthropic => {
            Duration::from_secs(CLOUD_AGENT_TIMEOUT_SECS)
        }
    }
}

/// Owns a single spawned `emi-agent` child process and guarantees it is killed and reaped on drop.
pub struct AgentRunner {
    child: Option<Child>,
    timeout: Duration,
    started_at: Instant,
}

impl AgentRunner {
    /// Spawns the sibling `emi-agent` sidecar next to `current_exe()` and writes `request` on stdin.
    pub fn spawn_sibling(args: &[&str], request: &AgentRequest) -> io::Result<Self> {
        let path = resolve_sidecar_path()?;
        Self::spawn_command(&path, args, request)
    }

    /// Spawns `program` with `args`, `Stdio::piped()`, and writes `request` as the first JSONL line.
    pub fn spawn_command(
        program: &Path,
        args: &[&str],
        request: &AgentRequest,
    ) -> io::Result<Self> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        let timeout = timeout_for_provider(request.provider.kind);
        let mut runner = Self::spawn_raw(cmd, timeout)?;
        if let Err(err) = runner.send_request(request) {
            runner.kill_and_reap();
            return Err(err);
        }
        Ok(runner)
    }

    /// Spawns `cmd` with piped `stdin`, `stdout`, and `stderr` under a hard `timeout`.
    pub fn spawn_raw(mut cmd: Command, timeout: Duration) -> io::Result<Self> {
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child: Some(child),
            timeout,
            started_at: Instant::now(),
        })
    }

    /// Returns the OS PID of the running child, if it has not yet been reaped.
    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Returns the configured hard timeout for this runner.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns `true` when the runner has reached or exceeded its hard timeout.
    pub fn is_expired(&self) -> bool {
        self.started_at.elapsed() >= self.timeout
    }

    /// Writes the initial [`AgentRequest`] JSON line to the child's `stdin`.
    pub fn send_request(&mut self, request: &AgentRequest) -> io::Result<()> {
        let encoded = serde_json::to_string(request)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        self.write_stdin_line(&encoded)
    }

    /// Writes a [`ConfirmResponse`] JSON line to the child's `stdin`.
    pub fn send_confirm(&mut self, response: &ConfirmResponse) -> io::Result<()> {
        let encoded = serde_json::to_string(response)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        self.write_stdin_line(&encoded)
    }

    /// Takes ownership of the child's piped `stdout` for streaming JSONL events.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.as_mut().and_then(|c| c.stdout.take())
    }

    /// Takes ownership of the child's piped `stderr`.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.as_mut().and_then(|c| c.stderr.take())
    }

    /// Streams JSONL [`AgentEvent`] lines until `Final`, EOF, or hard timeout.
    /// Always kills and reaps the child before returning.
    pub fn wait_with_timeout<F>(&mut self, mut on_event: F) -> io::Result<AgentEvent>
    where
        F: FnMut(&AgentEvent),
    {
        let stdout = self
            .take_stdout()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "stdout unavailable"))?;
        if let Some(mut stderr) = self.take_stderr() {
            thread::spawn(move || {
                let _ = io::copy(&mut stderr, &mut io::sink());
            });
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        let deadline = self.started_at + self.timeout;
        let mut final_event = None;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.kill_and_reap();
                let timeout_event = AgentEvent::Final {
                    ok: false,
                    say: String::new(),
                    error: Some(format!(
                        "emi-agent timed out after {}s",
                        self.timeout.as_secs()
                    )),
                };
                on_event(&timeout_event);
                return Ok(timeout_event);
            }

            match rx.recv_timeout(remaining) {
                Ok(Ok(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(event) = serde_json::from_str::<AgentEvent>(trimmed) {
                        let is_final = matches!(event, AgentEvent::Final { .. });
                        on_event(&event);
                        if is_final {
                            final_event = Some(event);
                            break;
                        }
                    }
                }
                Ok(Err(err)) => {
                    self.kill_and_reap();
                    return Err(err);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.kill_and_reap();
                    let timeout_event = AgentEvent::Final {
                        ok: false,
                        say: String::new(),
                        error: Some(format!(
                            "emi-agent timed out after {}s",
                            self.timeout.as_secs()
                        )),
                    };
                    on_event(&timeout_event);
                    return Ok(timeout_event);
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }

        self.kill_and_reap();
        Ok(final_event.unwrap_or(AgentEvent::Final {
            ok: false,
            say: String::new(),
            error: Some("emi-agent exited without emitting a final event".to_string()),
        }))
    }

    /// Idempotently kills and reaps the child process so no zombie or orphan survives.
    pub fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn write_stdin_line(&mut self, line: &str) -> io::Result<()> {
        let stdin = self
            .child
            .as_mut()
            .and_then(|c| c.stdin.as_mut())
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "stdin unavailable"))?;
        writeln!(stdin, "{line}")?;
        stdin.flush()
    }
}

impl Drop for AgentRunner {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_matches_local_and_cloud_limits() {
        assert_eq!(
            timeout_for_provider(ProviderKind::Llama),
            Duration::from_secs(120)
        );
        assert_eq!(
            timeout_for_provider(ProviderKind::Ollama),
            Duration::from_secs(120)
        );
        assert_eq!(
            timeout_for_provider(ProviderKind::OpenAi),
            Duration::from_secs(60)
        );
        assert_eq!(
            timeout_for_provider(ProviderKind::Gemini),
            Duration::from_secs(60)
        );
        assert_eq!(
            timeout_for_provider(ProviderKind::Anthropic),
            Duration::from_secs(60)
        );
    }

    #[cfg(unix)]
    #[test]
    fn wait_with_timeout_drains_large_stderr_without_deadlock() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(
            "dd if=/dev/zero bs=1024 count=192 2>/dev/null >&2; printf '{\"type\":\"final\",\"ok\":true,\"say\":\"done\",\"error\":null}\\n'",
        );
        let mut runner = AgentRunner::spawn_raw(cmd, Duration::from_secs(5)).expect("spawn sh");
        let final_event = runner.wait_with_timeout(|_| {}).expect("wait_with_timeout");
        assert_eq!(
            final_event,
            AgentEvent::Final {
                ok: true,
                say: "done".to_string(),
                error: None,
            }
        );
    }
}
