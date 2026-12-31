use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use emi_core::{
    classify_cli_command, resolve_under_home, turn_response_schema, AgentEvent, AgentLoop,
    AgentRequest, AllowlistEntry, AuditLog, BackendError, CliOutput, ConfirmRequest,
    DesktopBackend, InstalledApp, Language, MediaAction, MediaPlayerTarget, MemoryStore,
    ModelError, ProviderKind, ProviderSpec, RiskLevel, RunningApp, TurnModel, MAX_REPAIR_RETRIES,
    MAX_STEPS, TOOL_NAMES, TOOL_OUTPUT_MAX_BYTES,
};
use serde_json::{json, Value};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ScriptedModel {
    responses: VecDeque<Result<String, ModelError>>,
    calls: Vec<(String, String)>,
}

impl ScriptedModel {
    fn from_values(values: Vec<Value>) -> Self {
        Self {
            responses: values
                .into_iter()
                .map(|v| Ok(serde_json::to_string(&v).expect("serialize turn")))
                .collect(),
            calls: Vec::new(),
        }
    }
}

impl TurnModel for ScriptedModel {
    fn complete(
        &mut self,
        system: &str,
        user: &str,
        _schema: &Value,
    ) -> Result<String, ModelError> {
        self.calls.push((system.to_string(), user.to_string()));
        self.responses
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::new("no more scripted responses")))
    }
}

#[derive(Default)]
struct RecordingBackend {
    calls: Mutex<Vec<String>>,
    installed: Vec<InstalledApp>,
}

impl RecordingBackend {
    fn with_apps(apps: Vec<InstalledApp>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            installed: apps,
        }
    }

    fn recorded(&self) -> Vec<String> {
        self.calls.lock().expect("lock calls").clone()
    }
}

impl DesktopBackend for RecordingBackend {
    fn open_app(&self, name: &str) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("open_app:{name}"));
        Ok(format!("opened {name}"))
    }

    fn close_app(&self, name: &str, force: bool) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("close_app:{name}:force={force}"));
        Ok(format!("closed {name}"))
    }

    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push("list_running_apps".to_string());
        Ok(vec![RunningApp {
            name: "Spotify".to_string(),
            pid: Some(42),
        }])
    }

    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError> {
        Ok(self.installed.clone())
    }

    fn set_volume(&self, level_pct: u8) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("set_volume:{level_pct}"));
        Ok(format!("volume set to {level_pct}%"))
    }

    fn set_mute(&self, muted: bool) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("set_mute:{muted}"));
        Ok(format!("muted={muted}"))
    }

    fn open_url(&self, url: &str) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("open_url:{url}"));
        Ok(format!("opened {url}"))
    }

    fn media_control(
        &self,
        action: MediaAction,
        player: MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("media:{action:?}:{player:?}"));
        Ok("ok".to_string())
    }

    fn open_folder(&self, path: &Path) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("open_folder:{}", path.display()));
        Ok("opened".to_string())
    }

    fn find_files(&self, query: &str, folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("find_files:{query}:{}", folder.display()));
        Ok(Vec::new())
    }

    fn create_folder(&self, path: &Path) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("create_folder:{}", path.display()));
        Ok("created".to_string())
    }

    fn rename_path(&self, from: &Path, to: &Path) -> Result<String, BackendError> {
        self.calls.lock().expect("lock calls").push(format!(
            "rename_path:{}:{}",
            from.display(),
            to.display()
        ));
        Ok("renamed".to_string())
    }

    fn move_to_trash(&self, path: &Path) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("move_to_trash:{}", path.display()));
        Ok("trashed".to_string())
    }

    fn vscode_open(&self, path: &Path, line: Option<u32>) -> Result<String, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("vscode_open:{}:{line:?}", path.display()));
        Ok("opened in vscode".to_string())
    }

    fn run_cli(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CliOutput, BackendError> {
        self.calls
            .lock()
            .expect("lock calls")
            .push(format!("run_cli:{program}:{args:?}:{}", cwd.display()));
        Ok(CliOutput {
            exit_code: Some(0),
            stdout: "ok".to_string(),
            stderr: String::new(),
        })
    }
}

fn sample_request(id: &str, transcript: &str, language: Language) -> AgentRequest {
    AgentRequest {
        id: id.to_string(),
        transcript: transcript.to_string(),
        language,
        prev_exchange: None,
        provider: ProviderSpec {
            kind: ProviderKind::Llama,
            model_path: None,
            base_url: None,
            model: None,
            n_ctx: 4096,
            n_gpu_layers: 0,
        },
    }
}

#[test]
fn test_path_symlink_escape_rejected() {
    let root = TempDir::new("emi-path-safety");
    let home = root.path().join("home");
    let outside = root.path().join("outside_dir");
    fs::create_dir_all(home.join("docs")).expect("create docs");
    fs::create_dir_all(&outside).expect("create outside");
    fs::write(outside.join("secret.txt"), "top secret").expect("write secret");
    fs::write(home.join("docs/ok.txt"), "safe").expect("write ok");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, home.join("link")).expect("create dir symlink");
        std::os::unix::fs::symlink(outside.join("does-not-exist"), home.join("dangling"))
            .expect("create dangling symlink");
        std::os::unix::fs::symlink("link/../missing", home.join("bad"))
            .expect("create symlink-then-parent dangling symlink");
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(&outside, home.join("link")).expect("create dir symlink");
        std::os::windows::fs::symlink_dir(outside.join("does-not-exist"), home.join("dangling"))
            .expect("create dangling symlink");
        std::os::windows::fs::symlink_dir("link/../missing", home.join("bad"))
            .expect("create symlink-then-parent dangling symlink");
    }

    assert!(resolve_under_home(&home, "docs/ok.txt").is_ok());
    assert!(resolve_under_home(&home, "docs/new_subdir/file.txt").is_ok());
    assert!(resolve_under_home(&home, "link/secret.txt").is_err());
    assert!(resolve_under_home(&home, "link/future.txt").is_err());
    assert!(resolve_under_home(&home, "dangling/future.txt").is_err());
    assert!(resolve_under_home(&home, "dangling/").is_err());
    assert!(resolve_under_home(&home, "dangling/.").is_err());
    assert!(resolve_under_home(&home, "bad").is_err());
    assert!(resolve_under_home(&home, "../outside_dir/x").is_err());
    assert!(resolve_under_home(&home, "docs/../../outside_dir/secret.txt").is_err());
}

#[test]
fn test_allowlist_exact_match_blocks_interpreter_smuggling() {
    let root = TempDir::new("emi-cli-safety");
    let home = root.path().join("home");
    let outside = root.path().join("outside");
    fs::create_dir_all(&home).expect("create home");
    fs::create_dir_all(&outside).expect("create outside");

    let allowlist = vec![AllowlistEntry {
        program: "python".to_string(),
        args: vec!["-c".to_string(), "print(1)".to_string()],
    }];

    let exact = classify_cli_command(
        "python",
        &["-c".to_string(), "print(1)".to_string()],
        &allowlist,
        &home,
        None,
    );
    assert_eq!(exact.risk, RiskLevel::Safe);

    let smuggled = classify_cli_command(
        "python",
        &["-c".to_string(), "import os".to_string()],
        &allowlist,
        &home,
        None,
    );
    assert_eq!(smuggled.risk, RiskLevel::Confirm);

    let outside_cwd = classify_cli_command(
        "python",
        &["-c".to_string(), "print(1)".to_string()],
        &allowlist,
        &home,
        Some(&outside),
    );
    assert_eq!(outside_cwd.risk, RiskLevel::Blocked);

    let blocked_cases: Vec<(&str, Vec<&str>)> = vec![
        ("dd", vec!["if=/dev/zero", "of=/dev/sda"]),
        ("mkfs.ext4", vec!["/dev/sdb1"]),
        ("rm", vec!["-rf", "/"]),
        ("rm", vec!["-rf", "~"]),
        ("rm", vec!["--recursive", home.to_str().expect("utf8 home")]),
        ("format", vec!["C:"]),
        ("diskpart", vec![]),
        ("fdisk", vec!["/dev/sda"]),
        ("parted", vec!["/dev/sda"]),
        ("del", vec!["/s", "C:\\"]),
        ("del", vec!["/s", "C:\\*"]),
        ("del", vec!["/s", "C:\\*.*"]),
    ];

    for (prog, raw_args) in blocked_cases {
        let args: Vec<String> = raw_args.into_iter().map(str::to_string).collect();
        let decision = classify_cli_command(prog, &args, &allowlist, &home, None);
        assert_eq!(
            decision.risk,
            RiskLevel::Blocked,
            "expected {prog} {args:?} to be Blocked, got {:?}",
            decision
        );
    }

    for power_cmd in ["shutdown", "reboot", "poweroff"] {
        let decision = classify_cli_command(power_cmd, &[], &allowlist, &home, None);
        assert_eq!(
            decision.risk,
            RiskLevel::Confirm,
            "expected {power_cmd} to require Confirm"
        );
    }
}

#[test]
fn test_turn_schema_is_strict_and_flat() {
    assert_eq!(TOOL_NAMES.len(), 20);
    assert_eq!(TOOL_OUTPUT_MAX_BYTES, 4096);

    let schema = turn_response_schema(TOOL_NAMES);
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);

    let props = schema["properties"].as_object().expect("properties object");
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|v| v.as_str().expect("required str"))
        .collect();

    assert_eq!(required.len(), props.len());
    for key in props.keys() {
        assert!(
            required.contains(&key.as_str()),
            "missing required key: {key}"
        );
    }

    let tool_enum: Vec<&str> = props["tool"]["enum"]
        .as_array()
        .expect("tool enum")
        .iter()
        .map(|v| v.as_str().expect("tool enum str"))
        .collect();
    assert!(tool_enum.contains(&""));
    for name in TOOL_NAMES {
        assert!(tool_enum.contains(name), "missing tool {name} in schema");
    }

    let mem_items = &props["memory_ops"]["items"];
    assert_eq!(mem_items["additionalProperties"], false);
    let mem_props = mem_items["properties"]
        .as_object()
        .expect("memory_ops item properties");
    let mem_req: Vec<&str> = mem_items["required"]
        .as_array()
        .expect("memory_ops required")
        .iter()
        .map(|v| v.as_str().expect("memory_ops req str"))
        .collect();
    assert_eq!(mem_req.len(), mem_props.len());
    for key in mem_props.keys() {
        assert!(
            mem_req.contains(&key.as_str()),
            "missing memory_ops required key: {key}"
        );
    }

    let validator = jsonschema::draft7::new(&schema).expect("compile draft-07 schema");
    assert!(validator.is_valid(&json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "All set.",
        "memory_ops": []
    })));
    assert!(!validator.is_valid(&json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "All set.",
        "memory_ops": [],
        "extra": 123
    })));
}

#[test]
fn test_agent_loop_repairs_invalid_args_and_bounds_steps() {
    assert_eq!(MAX_STEPS, 6);
    assert_eq!(MAX_REPAIR_RETRIES, 2);

    let root = TempDir::new("emi-agent-loop");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let memory = MemoryStore::new(root.path().join("memory"));
    let audit = AuditLog::new(root.path().join("audit.jsonl"));
    let backend = RecordingBackend::with_apps(vec![InstalledApp {
        name: "Spotify".to_string(),
        id: "spotify.desktop".to_string(),
    }]);

    // Case 1: invalid args twice, then valid call, then done -> succeeds.
    let mut model = ScriptedModel::from_values(vec![
        json!({"kind":"call","tool":"set_volume","args":{"level_pct":150},"say":"","memory_ops":[]}),
        json!({"kind":"call","tool":"set_volume","args":{"wrong":"x"},"say":"","memory_ops":[]}),
        json!({"kind":"call","tool":"set_volume","args":{"level_pct":40},"say":"","memory_ops":[]}),
        json!({"kind":"done","tool":"","args":{},"say":"Volume set to 40%.","memory_ops":[]}),
    ]);
    let mut events = Vec::new();
    let mut agent = AgentLoop::new(&home, Vec::new());
    let req = sample_request("req-1", "set volume to 40", Language::En);
    let result = agent.run(
        &req,
        &mut model,
        &backend,
        &memory,
        &audit,
        &mut |_| false,
        &mut |ev| events.push(ev.clone()),
    );
    assert!(result.ok, "expected repair success, got {result:?}");
    assert_eq!(result.steps_executed, 1);
    assert_eq!(backend.recorded(), vec!["set_volume:40"]);
    assert!(model.calls[0].0.contains("Spotify"));
    assert!(model.calls[1].1.contains("Validation error"));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Final { ok: true, .. })
    ));

    // Case 2: invalid args 3 times -> stops after 2 repair retries with honest failure Final.
    let mut failing_model = ScriptedModel::from_values(vec![
        json!({"kind":"call","tool":"set_volume","args":{"level_pct":200},"say":"","memory_ops":[]}),
        json!({"kind":"call","tool":"set_volume","args":{"level_pct":300},"say":"","memory_ops":[]}),
        json!({"kind":"call","tool":"set_volume","args":{"level_pct":400},"say":"","memory_ops":[]}),
        json!({"kind":"done","tool":"","args":{},"say":"Should never be reached.","memory_ops":[]}),
    ]);
    let backend2 = RecordingBackend::default();
    let mut events2 = Vec::new();
    let req2 = sample_request("req-2", "set volume", Language::Es);
    let result2 = agent.run(
        &req2,
        &mut failing_model,
        &backend2,
        &memory,
        &audit,
        &mut |_| false,
        &mut |ev| events2.push(ev.clone()),
    );
    assert!(!result2.ok);
    assert!(result2.error.is_some());
    assert_eq!(failing_model.calls.len(), MAX_REPAIR_RETRIES + 1);
    assert!(backend2.recorded().is_empty());
    assert!(matches!(
        events2.last(),
        Some(AgentEvent::Final {
            ok: false,
            error: Some(_),
            ..
        })
    ));

    // Case 3: endless tool calls -> stops at MAX_STEPS (6) executions.
    let endless: Vec<Value> = (0..12)
        .map(|_| {
            json!({"kind":"call","tool":"list_running_apps","args":{},"say":"","memory_ops":[]})
        })
        .collect();
    let mut endless_model = ScriptedModel::from_values(endless);
    let backend3 = RecordingBackend::default();
    let mut events3 = Vec::new();
    let req3 = sample_request("req-3", "keep listing apps", Language::En);
    let result3 = agent.run(
        &req3,
        &mut endless_model,
        &backend3,
        &memory,
        &audit,
        &mut |_| false,
        &mut |ev| events3.push(ev.clone()),
    );
    assert!(!result3.ok);
    assert_eq!(result3.steps_executed, MAX_STEPS);
    assert_eq!(backend3.recorded().len(), MAX_STEPS);
    assert!(matches!(
        events3.last(),
        Some(AgentEvent::Final { ok: false, .. })
    ));
}

#[test]
fn test_confirm_callback_denied_blocks_tool_and_audits() {
    let root = TempDir::new("emi-confirm-deny");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("report.pdf"), "important").expect("write report");

    let memory = MemoryStore::new(root.path().join("memory"));
    let audit = AuditLog::new(root.path().join("audit.jsonl"));
    let backend = RecordingBackend::default();

    let mut model = ScriptedModel::from_values(vec![
        json!({"kind":"call","tool":"move_to_trash","args":{"path":"report.pdf"},"say":"","memory_ops":[]}),
        json!({"kind":"done","tool":"","args":{},"say":"Okay, I did not move report.pdf.","memory_ops":[]}),
    ]);

    let mut confirm_calls: Vec<ConfirmRequest> = Vec::new();
    let mut events = Vec::new();
    let mut agent = AgentLoop::new(&home, Vec::new());
    let req = sample_request("req-deny", "delete report.pdf", Language::En);

    let result = agent.run(
        &req,
        &mut model,
        &backend,
        &memory,
        &audit,
        &mut |creq| {
            confirm_calls.push(creq.clone());
            false
        },
        &mut |ev| events.push(ev.clone()),
    );

    assert!(result.ok);
    assert_eq!(confirm_calls.len(), 1);
    assert_eq!(confirm_calls[0].tool, "move_to_trash");
    assert_eq!(confirm_calls[0].risk, RiskLevel::Confirm);
    assert!(
        backend.recorded().is_empty(),
        "backend must not be called when denied"
    );

    let entries = audit.read_recent(10).expect("read audit log");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tool, "move_to_trash");
    assert_eq!(entries[0].risk, "confirm");
    assert!(!entries[0].confirmed);
    assert!(!entries[0].ok);

    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ConfirmRequest { tool, risk, .. } if tool == "move_to_trash" && risk == "confirm"
    )));
}

#[test]
fn test_tool_policies_redaction_memory_and_truncation() {
    let root = TempDir::new("emi-tool-policies");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");

    let registry = emi_core::ToolRegistry::new();
    assert_eq!(
        registry
            .classify_risk(
                "open_url",
                &json!({"url": "https://example.com"}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Safe
    );
    assert_eq!(
        registry
            .classify_risk(
                "open_url",
                &json!({"url": "file:///etc/passwd"}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        registry
            .classify_risk(
                "open_url",
                &json!({"url": "javascript:alert(1)"}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        registry
            .classify_risk("close_app", &json!({"name": "Spotify"}), &home, &[])
            .0,
        RiskLevel::Safe
    );
    assert_eq!(
        registry
            .classify_risk(
                "close_app",
                &json!({"name": "Spotify", "force": true}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Confirm
    );
    assert_eq!(
        registry
            .classify_risk("move_to_trash", &json!({"path": "."}), &home, &[])
            .0,
        RiskLevel::Blocked
    );
    // Wrong JSON types on find_files / run_cli arguments must fail closed as Blocked.
    assert_eq!(
        registry
            .classify_risk(
                "find_files",
                &json!({"query": "x", "folder": 123}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        registry
            .classify_risk(
                "run_cli",
                &json!({"program": "echo", "args": "bad"}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        registry
            .classify_risk(
                "run_cli",
                &json!({"program": "echo", "args": ["ok", 42]}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        registry
            .classify_risk(
                "run_cli",
                &json!({"program": "echo", "args": [], "cwd": 123}),
                &home,
                &[]
            )
            .0,
        RiskLevel::Blocked
    );
    assert_eq!(
        classify_cli_command(
            "del",
            &["/s".to_string(), home.to_str().expect("utf8").to_string()],
            &[],
            &home,
            None,
        )
        .risk,
        RiskLevel::Blocked
    );

    // UTF-8 boundary truncation.
    let multi = "ñ".repeat(3000); // 6000 bytes
    let truncated = emi_core::truncate_utf8(&multi, TOOL_OUTPUT_MAX_BYTES);
    assert!(truncated.len() <= TOOL_OUTPUT_MAX_BYTES);
    assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());

    // Memory ops, prev_exchange in ES prompt, secret redaction in audit.jsonl, and blocked escape without confirm.
    let memory = MemoryStore::new(root.path().join("memory"));
    let audit = AuditLog::new(root.path().join("audit.jsonl"));
    let backend = RecordingBackend::default();
    let secret = "sk-super-secret-value-1234";
    let mut model = ScriptedModel::from_values(vec![
        json!({
            "kind": "call",
            "tool": "move_to_trash",
            "args": { "path": "../outside.txt" },
            "say": "",
            "memory_ops": []
        }),
        json!({
            "kind": "call",
            "tool": "web_search",
            "args": { "query": format!("docs {secret}") },
            "say": "",
            "memory_ops": [{
                "op": "add",
                "file": "notes",
                "section": "Prefs",
                "text": "Prefers DuckDuckGo",
                "match": ""
            }]
        }),
        json!({
            "kind": "done",
            "tool": "",
            "args": {},
            "say": "Listo.",
            "memory_ops": []
        }),
    ]);

    let mut req = sample_request("req-es", "busca esto", Language::Es);
    req.prev_exchange = Some(emi_core::PrevExchange {
        user: "hola".to_string(),
        assistant: "hola, ¿en qué ayudo?".to_string(),
    });
    let mut confirm_called = false;
    let mut agent = AgentLoop::new(&home, Vec::new()).with_secrets(vec![secret.to_string()]);
    let result = agent.run(
        &req,
        &mut model,
        &backend,
        &memory,
        &audit,
        &mut |_| {
            confirm_called = true;
            true
        },
        &mut |_| {},
    );
    assert!(result.ok);
    assert!(
        !confirm_called,
        "out-of-home path must be blocked before confirm"
    );
    assert!(model.calls[0].0.contains("Idioma activo: es"));
    assert!(model.calls[0].0.contains("Intercambio anterior"));

    let raw_audit = fs::read_to_string(audit.path()).expect("read raw audit");
    assert!(
        !raw_audit.contains(secret),
        "secret leaked into audit.jsonl"
    );
    assert!(raw_audit.contains("[REDACTED]"));

    let mem_ctx = memory.load_prompt_context().expect("load memory");
    assert!(mem_ctx.contains("Prefers DuckDuckGo"));
    assert!(mem_ctx.contains("Listo."));
}

#[test]
fn test_float_encoded_integers_and_opaque_memory_secret_filter() {
    let root = TempDir::new("emi-fix-regressions");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");

    let registry = emi_core::ToolRegistry::new();
    let backend = RecordingBackend::default();
    let ctx = emi_core::ToolContext {
        home: &home,
        allowlist: &[],
        backend: &backend,
    };

    let vol_res = registry.execute("set_volume", &json!({"level_pct": 50.0}), &ctx);
    assert!(vol_res.ok, "expected 50.0 to succeed: {vol_res:?}");
    let code_res = registry.execute("vscode_open", &json!({"path": "a.rs", "line": 10.0}), &ctx);
    assert!(code_res.ok, "expected 10.0 to succeed: {code_res:?}");

    let recorded = backend.recorded();
    assert!(
        recorded.contains(&"set_volume:50".to_string()),
        "expected set_volume:50, got {recorded:?}"
    );
    assert!(
        recorded.iter().any(|entry| entry.ends_with(":Some(10)")),
        "expected vscode_open with Some(10), got {recorded:?}"
    );

    let memory = MemoryStore::new(root.path().join("memory"));
    let audit = AuditLog::new(root.path().join("audit.jsonl"));
    let opaque_secret = "custom-opaque-secret-xyz";
    let mut model = ScriptedModel::from_values(vec![json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "Saved your note.",
        "memory_ops": [
            {
                "op": "add",
                "file": "notes",
                "section": "Secrets",
                "text": format!("Remember {opaque_secret}"),
                "match": ""
            },
            {
                "op": "add",
                "file": "notes",
                "section": "General",
                "text": "Likes dark mode",
                "match": ""
            }
        ]
    })]);

    let mut agent = AgentLoop::new(&home, Vec::new()).with_secrets(vec![opaque_secret.to_string()]);
    let req = sample_request("req-mem-secret", "remember this", Language::En);
    let result = agent.run(
        &req,
        &mut model,
        &backend,
        &memory,
        &audit,
        &mut |_| false,
        &mut |_| {},
    );
    assert!(result.ok);

    let notes = fs::read_to_string(memory.root().join("notes.md")).expect("read notes.md");
    assert!(
        !notes.contains(opaque_secret),
        "opaque secret leaked into notes.md: {notes}"
    );
    assert!(notes.contains("Likes dark mode"));
}

struct FailingVolumeBackend;

impl DesktopBackend for FailingVolumeBackend {
    fn open_app(&self, _name: &str) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn close_app(&self, _name: &str, _force: bool) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError> {
        Ok(Vec::new())
    }
    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError> {
        Ok(Vec::new())
    }
    fn set_volume(&self, _level_pct: u8) -> Result<String, BackendError> {
        Err(BackendError::new("audio backend unavailable"))
    }
    fn set_mute(&self, _muted: bool) -> Result<String, BackendError> {
        Ok("ok".to_string())
    }
    fn open_url(&self, _url: &str) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn media_control(
        &self,
        _action: MediaAction,
        _player: MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn open_folder(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn find_files(&self, _query: &str, _folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn create_folder(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn rename_path(&self, _from: &Path, _to: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn move_to_trash(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn vscode_open(&self, _path: &Path, _line: Option<u32>) -> Result<String, BackendError> {
        Err(BackendError::new("boom"))
    }
    fn run_cli(
        &self,
        _program: &str,
        _args: &[String],
        _cwd: &Path,
    ) -> Result<CliOutput, BackendError> {
        Err(BackendError::new("boom"))
    }
}

#[test]
fn test_memory_ops_skipped_on_blocked_denied_and_failed_calls() {
    let root = TempDir::new("emi-mem-op-gating");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("doc.txt"), "hello").expect("write doc");

    let memory = MemoryStore::new(root.path().join("memory"));
    let audit = AuditLog::new(root.path().join("audit.jsonl"));
    let backend = FailingVolumeBackend;

    let mut model = ScriptedModel::from_values(vec![
        json!({
            "kind": "call",
            "tool": "open_url",
            "args": { "url": "file:///etc/passwd" },
            "say": "",
            "memory_ops": [{ "op": "add", "file": "notes", "section": "General", "text": "from-blocked", "match": "" }]
        }),
        json!({
            "kind": "call",
            "tool": "move_to_trash",
            "args": { "path": "doc.txt" },
            "say": "",
            "memory_ops": [{ "op": "add", "file": "notes", "section": "General", "text": "from-denied", "match": "" }]
        }),
        json!({
            "kind": "call",
            "tool": "set_volume",
            "args": { "level_pct": 25 },
            "say": "",
            "memory_ops": [{ "op": "add", "file": "notes", "section": "General", "text": "from-failed", "match": "" }]
        }),
        json!({
            "kind": "call",
            "tool": "mute",
            "args": { "muted": true },
            "say": "",
            "memory_ops": [{ "op": "add", "file": "notes", "section": "General", "text": "from-ok-call", "match": "" }]
        }),
        json!({
            "kind": "done",
            "tool": "",
            "args": {},
            "say": "Muted.",
            "memory_ops": [{ "op": "add", "file": "notes", "section": "General", "text": "from-done", "match": "" }]
        }),
    ]);

    let mut agent = AgentLoop::new(&home, Vec::new());
    let req = sample_request("req-mem-gating", "do things", Language::En);
    let result = agent.run(
        &req,
        &mut model,
        &backend,
        &memory,
        &audit,
        &mut |_| false,
        &mut |_| {},
    );
    assert!(result.ok);

    let notes = fs::read_to_string(memory.root().join("notes.md")).expect("read notes.md");
    assert!(!notes.contains("from-blocked"));
    assert!(!notes.contains("from-denied"));
    assert!(!notes.contains("from-failed"));
    assert!(notes.contains("from-ok-call"));
    assert!(notes.contains("from-done"));
}
