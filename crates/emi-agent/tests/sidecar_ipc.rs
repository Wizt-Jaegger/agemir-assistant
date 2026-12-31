use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use emi_core::{
    AgentEvent, AgentRequest, AuditLog, ConfirmResponse, Language, ProviderKind, ProviderSpec,
};
use serde_json::json;

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_script(dir: &Path, name: &str, turns: &[String]) -> PathBuf {
    let path = dir.join(name);
    let encoded = serde_json::to_string_pretty(turns).expect("serialize script");
    fs::write(&path, encoded).expect("write mock script");
    path
}

fn sample_request(id: &str, transcript: &str, kind: ProviderKind) -> AgentRequest {
    AgentRequest {
        id: id.to_string(),
        transcript: transcript.to_string(),
        language: Language::En,
        prev_exchange: None,
        provider: ProviderSpec {
            kind,
            model_path: None,
            base_url: None,
            model: Some("mock-model".to_string()),
            n_ctx: 2048,
            n_gpu_layers: 0,
        },
    }
}

fn spawn_agent(
    exe: &Path,
    cfg_dir: &Path,
    home: &Path,
    script: &Path,
    extra_env: &[(&str, &str)],
) -> Child {
    let mut cmd = Command::new(exe);
    cmd.arg("--mock-script")
        .arg(script)
        .arg("--mock-platform")
        .env("AGEMIR_CONFIG_DIR", cfg_dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.spawn().expect("spawn emi-agent")
}

fn write_json_line(stdin: &mut impl Write, value: &serde_json::Value) {
    let line = serde_json::to_string(value).expect("serialize json line");
    writeln!(stdin, "{line}").expect("write json line");
    stdin.flush().expect("flush stdin");
}

fn read_event(reader: &mut BufReader<impl std::io::Read>) -> AgentEvent {
    let mut line = String::new();
    let n = reader.read_line(&mut line).expect("read stdout line");
    assert!(n > 0, "unexpected EOF waiting for AgentEvent");
    serde_json::from_str::<AgentEvent>(line.trim())
        .unwrap_or_else(|err| panic!("invalid AgentEvent JSON '{line}': {err}"))
}

fn trash_turn_script(done_say: &str) -> Vec<String> {
    vec![
        json!({
            "kind": "call",
            "tool": "move_to_trash",
            "args": { "path": "delete-me.txt" },
            "say": "",
            "memory_ops": []
        })
        .to_string(),
        json!({
            "kind": "done",
            "tool": "",
            "args": {},
            "say": done_say,
            "memory_ops": []
        })
        .to_string(),
    ]
}

#[test]
fn test_agent_sidecar_confirm_approve_deny_and_timeout() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_emi-agent"));
    let root = TempDir::new("emi-agent-confirm");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("delete-me.txt"), "temp").expect("create target file");

    // 1. Approve flow
    {
        let cfg_dir = root.path().join("cfg-approve");
        let script = write_script(
            root.path(),
            "approve.json",
            &trash_turn_script("Moved to trash."),
        );
        let mut child = spawn_agent(&exe, &cfg_dir, &home, &script, &[]);
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

        write_json_line(
            &mut stdin,
            &serde_json::to_value(sample_request(
                "req-approve",
                "trash delete-me.txt",
                ProviderKind::Llama,
            ))
            .expect("encode req"),
        );

        let call_id = loop {
            match read_event(&mut stdout) {
                AgentEvent::ConfirmRequest { call_id, tool, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    break call_id;
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("expected ConfirmRequest, got {other:?}"),
            }
        };

        write_json_line(
            &mut stdin,
            &serde_json::to_value(ConfirmResponse {
                call_id,
                approved: true,
            })
            .expect("encode confirm"),
        );
        drop(stdin);

        let mut saw_tool_ok = None;
        let saw_final = loop {
            match read_event(&mut stdout) {
                AgentEvent::ToolResult { tool, ok, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    saw_tool_ok = Some(ok);
                }
                AgentEvent::Final { ok, say, error } => {
                    break (ok, say, error);
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("unexpected event after approve: {other:?}"),
            }
        };

        let status = child.wait().expect("wait child");
        assert!(status.success(), "approve should exit 0, got {status}");
        assert_eq!(saw_tool_ok, Some(true));
        assert_eq!(saw_final, (true, "Moved to trash.".to_string(), None));

        let entries = AuditLog::new(cfg_dir.join("audit.jsonl"))
            .read_recent(10)
            .expect("read audit");
        let entry = entries
            .iter()
            .find(|e| e.tool == "move_to_trash")
            .expect("audit entry for move_to_trash");
        assert!(entry.confirmed);
        assert!(entry.ok);
    }

    // 2. Deny flow
    {
        let cfg_dir = root.path().join("cfg-deny");
        let script = write_script(root.path(), "deny.json", &trash_turn_script("Cancelled."));
        let mut child = spawn_agent(&exe, &cfg_dir, &home, &script, &[]);
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

        write_json_line(
            &mut stdin,
            &serde_json::to_value(sample_request(
                "req-deny",
                "trash delete-me.txt",
                ProviderKind::Llama,
            ))
            .expect("encode req"),
        );

        let call_id = loop {
            match read_event(&mut stdout) {
                AgentEvent::ConfirmRequest { call_id, tool, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    break call_id;
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("expected ConfirmRequest, got {other:?}"),
            }
        };

        write_json_line(
            &mut stdin,
            &serde_json::to_value(ConfirmResponse {
                call_id,
                approved: false,
            })
            .expect("encode confirm"),
        );
        drop(stdin);

        let mut saw_tool_ok = None;
        let saw_final = loop {
            match read_event(&mut stdout) {
                AgentEvent::ToolResult { tool, ok, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    saw_tool_ok = Some(ok);
                }
                AgentEvent::Final { ok, say, error } => {
                    break (ok, say, error);
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("unexpected event after deny: {other:?}"),
            }
        };

        let status = child.wait().expect("wait child");
        assert!(status.success(), "deny should exit 0, got {status}");
        assert_eq!(saw_tool_ok, Some(false));
        assert_eq!(saw_final, (true, "Cancelled.".to_string(), None));

        let entries = AuditLog::new(cfg_dir.join("audit.jsonl"))
            .read_recent(10)
            .expect("read audit");
        let entry = entries
            .iter()
            .find(|e| e.tool == "move_to_trash")
            .expect("audit entry for move_to_trash");
        assert!(!entry.confirmed);
        assert!(!entry.ok);
    }

    // 3. Timeout flow (keep stdin open with no reply; override timeout to 300ms)
    {
        let cfg_dir = root.path().join("cfg-timeout");
        let script = write_script(
            root.path(),
            "timeout.json",
            &trash_turn_script("Timed out."),
        );
        let mut child = spawn_agent(
            &exe,
            &cfg_dir,
            &home,
            &script,
            &[("AGEMIR_CONFIRM_TIMEOUT_MS", "300")],
        );
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

        write_json_line(
            &mut stdin,
            &serde_json::to_value(sample_request(
                "req-timeout",
                "trash delete-me.txt",
                ProviderKind::Llama,
            ))
            .expect("encode req"),
        );

        let started = loop {
            match read_event(&mut stdout) {
                AgentEvent::ConfirmRequest { tool, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    break Instant::now();
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("expected ConfirmRequest, got {other:?}"),
            }
        };

        let mut saw_tool_ok = None;
        let saw_final = loop {
            match read_event(&mut stdout) {
                AgentEvent::ToolResult { tool, ok, .. } => {
                    assert_eq!(tool, "move_to_trash");
                    saw_tool_ok = Some(ok);
                }
                AgentEvent::Final { ok, say, error } => {
                    break (ok, say, error);
                }
                AgentEvent::Status { .. } => continue,
                other => panic!("unexpected event after timeout: {other:?}"),
            }
        };
        let elapsed = started.elapsed();
        drop(stdin);

        let status = child.wait().expect("wait child");
        assert!(status.success(), "timeout should exit 0, got {status}");
        assert!(
            elapsed.as_millis() >= 250,
            "expected wait close to 300ms timeout, got {elapsed:?}"
        );
        assert!(
            elapsed.as_secs() < 5,
            "timeout should not hang, got {elapsed:?}"
        );
        assert_eq!(saw_tool_ok, Some(false));
        assert_eq!(saw_final, (true, "Timed out.".to_string(), None));

        let entries = AuditLog::new(cfg_dir.join("audit.jsonl"))
            .read_recent(10)
            .expect("read audit");
        let entry = entries
            .iter()
            .find(|e| e.tool == "move_to_trash")
            .expect("audit entry for move_to_trash");
        assert!(!entry.confirmed);
        assert!(!entry.ok);
    }
}

#[test]
fn test_agent_sidecar_never_writes_beside_exe() {
    let src_exe = PathBuf::from(env!("CARGO_BIN_EXE_emi-agent"));
    let root = TempDir::new("emi-agent-no-exe-write");
    let bin_dir = root.path().join("bin");
    let cfg_dir = root.path().join("config");
    let home = root.path().join("home");
    fs::create_dir_all(&bin_dir).expect("create bin_dir");
    fs::create_dir_all(&home).expect("create home");

    let exe_name = src_exe.file_name().expect("binary file name");
    let copied_exe = bin_dir.join(exe_name);
    fs::copy(&src_exe, &copied_exe).expect("copy emi-agent binary");

    let script = write_script(
        root.path(),
        "write_test.json",
        &[
            json!({
                "kind": "call",
                "tool": "list_running_apps",
                "args": {},
                "say": "",
                "memory_ops": [
                    {
                        "op": "add",
                        "file": "profile",
                        "section": "Preferences",
                        "text": "Prefers concise replies.",
                        "match": ""
                    }
                ]
            })
            .to_string(),
            json!({
                "kind": "done",
                "tool": "",
                "args": {},
                "say": "All set.",
                "memory_ops": []
            })
            .to_string(),
        ],
    );

    let mut child = spawn_agent(&copied_exe, &cfg_dir, &home, &script, &[]);
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    write_json_line(
        &mut stdin,
        &serde_json::to_value(sample_request(
            "req-paths",
            "list apps",
            ProviderKind::Llama,
        ))
        .expect("encode req"),
    );
    drop(stdin);

    loop {
        match read_event(&mut stdout) {
            AgentEvent::Final { ok, error, .. } => {
                assert!(ok, "expected ok final, got error={error:?}");
                break;
            }
            _ => continue,
        }
    }
    let status = child.wait().expect("wait child");
    assert!(status.success());

    let bin_entries: Vec<String> = fs::read_dir(&bin_dir)
        .expect("read bin_dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        bin_entries,
        vec![exe_name.to_string_lossy().into_owned()],
        "emi-agent must never write files next to executable"
    );

    assert!(cfg_dir.join("audit.jsonl").is_file());
    assert!(cfg_dir.join("memory").join("profile.md").is_file());
    assert!(cfg_dir.join("memory").join("recent.md").is_file());
}

#[test]
fn test_agent_sidecar_rejects_argv_and_redacts_fatal_secret() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_emi-agent"));
    let root = TempDir::new("emi-agent-redact");
    let cfg_dir = root.path().join("config");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");

    // Reject unknown flags / positional argv values without echoing the secret.
    let argv_secret = "sk-argv-secret-99999";
    let out = Command::new(&exe)
        .args(["--api-key", argv_secret])
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .env("HOME", &home)
        .output()
        .expect("run emi-agent with unknown flag");
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains(argv_secret));
    assert!(!stderr.contains(argv_secret));
    let event: AgentEvent = serde_json::from_str(stdout.trim()).expect("Final event on fatal");
    assert!(matches!(event, AgentEvent::Final { ok: false, .. }));

    // Resolve cloud key internally and redact it if a fatal error echoes it.
    let env_secret = "sk-env-secret-88888";
    let mut child = Command::new(&exe)
        .arg("--mock-platform")
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .env("HOME", &home)
        .env("OPENAI_API_KEY", env_secret)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn emi-agent for fatal redaction");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout_reader = BufReader::new(child.stdout.take().expect("stdout"));
    write_json_line(
        &mut stdin,
        &serde_json::to_value(AgentRequest {
            id: "req-fatal".to_string(),
            transcript: "hello".to_string(),
            language: Language::En,
            prev_exchange: None,
            provider: ProviderSpec {
                kind: ProviderKind::OpenAi,
                model_path: None,
                base_url: Some(format!("http://127.0.0.1:1/{env_secret}")),
                model: Some("gpt-test".to_string()),
                n_ctx: 2048,
                n_gpu_layers: 0,
            },
        })
        .expect("encode req"),
    );
    drop(stdin);

    let mut final_ev = None;
    let mut line = String::new();
    while stdout_reader.read_line(&mut line).expect("read line") > 0 {
        if let Ok(ev) = serde_json::from_str::<AgentEvent>(line.trim()) {
            if matches!(ev, AgentEvent::Final { .. }) {
                final_ev = Some(ev);
                break;
            }
        }
        line.clear();
    }
    let status = child.wait().expect("wait child");
    assert!(!status.success());
    let Some(AgentEvent::Final { ok, error, say }) = final_ev else {
        panic!("expected Final event on fatal provider error");
    };
    assert!(!ok);
    assert!(!say.contains(env_secret));
    assert!(
        !error.as_deref().unwrap_or("").contains(env_secret),
        "fatal error leaked API key: {error:?}"
    );
}
