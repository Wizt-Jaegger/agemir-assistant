use std::fs;
use std::path::PathBuf;

use emi_core::benchmark::{check_post_download_tps, detect_hardware, evaluate_tier};
use emi_core::config::{AllowlistEntry, AppConfig, AsrSize, Language, ModelTier, ProviderKind};
use emi_core::credentials::{resolve_api_key, store_api_key};
use emi_core::ipc::{
    AgentEvent, AgentRequest, ConfirmResponse, PrevExchange, ProviderSpec,
    CLOUD_AGENT_TIMEOUT_SECS, CONFIRM_TIMEOUT_SECS, FOLLOWUP_WINDOW_SECS, LOCAL_AGENT_TIMEOUT_SECS,
};
use emi_core::manifest::{load_manifest, verify_file_sha256, ModelKind};
use emi_core::redact::redact_secrets;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("emi-core-{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct EnvGuard {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, val: &str) -> Self {
        let prev = std::env::var_os(key);
        std::env::set_var(key, val);
        Self { key, prev }
    }

    fn remove(key: &'static str) -> Self {
        let prev = std::env::var_os(key);
        std::env::remove_var(key);
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

#[test]
fn test_credentials_0600_and_redaction() {
    let dir = TempDir::new("creds");
    let creds_path = dir.path.join("credentials.toml");

    // Ensure ambient env vars do not interfere with precedence assertions.
    let _g_openai = EnvGuard::remove("OPENAI_API_KEY");
    let _g_gemini = EnvGuard::remove("GEMINI_API_KEY");
    let _g_anthropic = EnvGuard::remove("ANTHROPIC_API_KEY");
    let _g_agemir = EnvGuard::remove("AGEMIR_API_KEY");

    assert_eq!(resolve_api_key(ProviderKind::OpenAi, &creds_path), None);

    store_api_key(ProviderKind::OpenAi, "sk-file-secret-1234", &creds_path)
        .expect("store openai key");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&creds_path)
            .expect("creds metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "credentials.toml must have mode 0600");
    }

    // File value is returned when no env vars are set.
    assert_eq!(
        resolve_api_key(ProviderKind::OpenAi, &creds_path).as_deref(),
        Some("sk-file-secret-1234")
    );

    // AGEMIR_API_KEY overrides credentials.toml.
    {
        let _agemir = EnvGuard::set("AGEMIR_API_KEY", "sk-agemir-override");
        assert_eq!(
            resolve_api_key(ProviderKind::OpenAi, &creds_path).as_deref(),
            Some("sk-agemir-override")
        );

        // Provider-specific env var overrides AGEMIR_API_KEY.
        let _openai = EnvGuard::set("OPENAI_API_KEY", "sk-openai-override");
        assert_eq!(
            resolve_api_key(ProviderKind::OpenAi, &creds_path).as_deref(),
            Some("sk-openai-override")
        );

        // Other cloud providers still fall back to AGEMIR_API_KEY.
        assert_eq!(
            resolve_api_key(ProviderKind::Gemini, &creds_path).as_deref(),
            Some("sk-agemir-override")
        );

        // Local providers must never receive AGEMIR_API_KEY.
        assert_eq!(resolve_api_key(ProviderKind::Llama, &creds_path), None);
        assert_eq!(resolve_api_key(ProviderKind::Ollama, &creds_path), None);
    }

    // Storing another provider preserves OpenAI, and empty string removes only the target entry.
    store_api_key(ProviderKind::Gemini, "AIza-gemini-5678", &creds_path).expect("store gemini key");
    store_api_key(ProviderKind::OpenAi, "", &creds_path).expect("delete openai key");
    assert_eq!(resolve_api_key(ProviderKind::OpenAi, &creds_path), None);
    assert_eq!(
        resolve_api_key(ProviderKind::Gemini, &creds_path).as_deref(),
        Some("AIza-gemini-5678")
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&creds_path)
            .expect("creds metadata after delete")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Redaction: scrubs secrets with len >= 4, ignores empty and short (< 4) strings.
    let raw = "Error echoing sk-secret-value and AIza9999 plus abc and x";
    let redacted = redact_secrets(raw, &["sk-secret-value", "AIza9999", "abc", "x", ""]);
    assert!(!redacted.contains("sk-secret-value"));
    assert!(!redacted.contains("AIza9999"));
    assert_eq!(
        redacted,
        "Error echoing [REDACTED] and [REDACTED] plus abc and x"
    );

    // Longer overlapping secret is scrubbed before shorter substring.
    let overlap = redact_secrets("token=abcdef123456", &["abcdef", "abcdef123456"]);
    assert_eq!(overlap, "token=[REDACTED]");

    // No secrets or only short secrets leaves text untouched.
    assert_eq!(redact_secrets("hello abc", &["", "ab", "abc"]), "hello abc");
}

#[test]
fn test_config_roundtrip_and_provider_scoping() {
    let dir = TempDir::new("config");
    let cfg_path = dir.path.join("nested").join("config.toml");

    // Missing config loads defaults cleanly.
    let defaults = AppConfig::load(&cfg_path).expect("load missing config");
    assert_eq!(defaults.language, Language::En);
    assert_eq!(defaults.provider, ProviderKind::Llama);
    assert!(!defaults.onboarding_complete);
    assert!(defaults.wake_variants.is_empty());

    let mut cfg = defaults;
    cfg.language = Language::Es;
    cfg.wake_phrase = "ok emi".to_string();
    cfg.wake_variants = vec!["ok emi".to_string(), "okey emi".to_string()];
    cfg.wake_device = Some("Built-in Mic".to_string());
    cfg.wake_threshold = 0.82;
    cfg.selected_tier = ModelTier::Tier2;
    cfg.selected_asr = AsrSize::Base;
    cfg.provider = ProviderKind::OpenAi;
    cfg.set_base_url_for(ProviderKind::OpenAi, "https://api.openai.com/v1");
    cfg.set_model_for(ProviderKind::OpenAi, "gpt-4.1-mini");
    cfg.cloud_consent_given = true;
    cfg.tts_voice = Some("es_ES".to_string());
    cfg.autostart = true;
    cfg.onboarding_complete = true;
    cfg.allowlist = vec![AllowlistEntry {
        program: "echo".to_string(),
        args: vec!["hi".to_string()],
    }];

    cfg.save(&cfg_path).expect("save config");
    let loaded = AppConfig::load(&cfg_path).expect("reload config");
    assert_eq!(loaded, cfg);
    assert_eq!(loaded.active_base_url(), Some("https://api.openai.com/v1"));
    assert_eq!(loaded.active_model(), Some("gpt-4.1-mini"));

    // Switching to Gemini or Anthropic must NOT inherit OpenAI's base URL or model.
    let mut switched = loaded;
    switched.provider = ProviderKind::Gemini;
    assert_eq!(switched.active_base_url(), None);
    assert_eq!(switched.active_model(), None);

    switched.provider = ProviderKind::Anthropic;
    assert_eq!(switched.active_base_url(), None);
    assert_eq!(switched.active_model(), None);

    // Setting Gemini values keeps OpenAI values intact.
    switched.set_model_for(ProviderKind::Gemini, "gemini-2.5-flash");
    assert_eq!(
        switched.model_for(ProviderKind::OpenAi),
        Some("gpt-4.1-mini")
    );
    assert_eq!(
        switched.model_for(ProviderKind::Gemini),
        Some("gemini-2.5-flash")
    );
    assert_eq!(switched.base_url_for(ProviderKind::Gemini), None);
    assert_eq!(
        switched.base_url_for(ProviderKind::OpenAi),
        Some("https://api.openai.com/v1")
    );
}

#[test]
fn test_config_dir_honors_env_override() {
    let custom = TempDir::new("env-cfg");
    let _guard = EnvGuard::set(
        "AGEMIR_CONFIG_DIR",
        custom.path.to_str().expect("utf8 path"),
    );
    assert_eq!(emi_core::config::config_dir(), custom.path);
}

#[test]
fn test_manifest_rejects_non_https_and_bad_sha256() {
    let bad_url = r#"
[[models]]
id = "insecure-model"
kind = "llm"
url = "http://example.com/model.gguf"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
size_bytes = 123
license = "Apache-2.0"
tier = "tier1"
"#;
    assert!(
        load_manifest(bad_url).is_err(),
        "http:// URL must be rejected"
    );

    let bad_sha = r#"
[[models]]
id = "bad-sha"
kind = "vad"
url = "https://example.com/vad.onnx"
sha256 = "not-a-valid-sha"
size_bytes = 123
license = "Apache-2.0"
"#;
    assert!(
        load_manifest(bad_sha).is_err(),
        "invalid sha256 must be rejected"
    );

    // Verify file SHA256 match and mismatch.
    let dir = TempDir::new("manifest");
    let sample = dir.path.join("sample.bin");
    let payload = b"agemir-assistant-sha256-test-payload";
    fs::write(&sample, payload).expect("write sample");

    let expected = hex::encode(Sha256::digest(payload));
    verify_file_sha256(&sample, &expected).expect("matching digest must pass");

    let wrong = "0".repeat(64);
    assert!(
        verify_file_sha256(&sample, &wrong).is_err(),
        "mismatched digest must fail"
    );
    assert!(
        verify_file_sha256(&sample, "short").is_err(),
        "malformed digest must fail"
    );
}

#[test]
fn test_bundled_models_manifest_valid() {
    let toml_str = include_str!("../../../assets/models.toml");
    let manifest = load_manifest(toml_str).expect("assets/models.toml must parse cleanly");
    assert_eq!(manifest.models.len(), 14);
    for entry in &manifest.models {
        assert!(
            entry.url.starts_with("https://"),
            "non-HTTPS: {}",
            entry.url
        );
        assert_eq!(entry.sha256.len(), 64, "bad sha256 len for {}", entry.id);
        assert!(
            entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "non-hex sha256 for {}",
            entry.id
        );
        assert!(entry.size_bytes > 0, "zero size for {}", entry.id);
    }
    assert!(manifest.models.iter().any(|m| m.kind == ModelKind::Vad));
    assert!(manifest.models.iter().any(|m| m.kind == ModelKind::Asr));
    assert!(manifest.models.iter().any(|m| m.kind == ModelKind::Tts));
    assert_eq!(
        manifest
            .models
            .iter()
            .filter(|m| m.kind == ModelKind::Llm)
            .count(),
        3
    );
}

#[test]
fn test_hardware_tier_thresholds_non_overlapping() {
    const GB: u64 = 1_000_000_000;
    let sufficient_avail = 8 * GB;

    assert_eq!(
        evaluate_tier(5_900_000_000, sufficient_avail),
        (None, AsrSize::Tiny, true)
    );
    assert_eq!(
        evaluate_tier(6_000_000_000, 3_000_000_000),
        (Some(ModelTier::Tier1), AsrSize::Tiny, false)
    );
    assert_eq!(
        evaluate_tier(9_900_000_000, sufficient_avail),
        (Some(ModelTier::Tier1), AsrSize::Tiny, false)
    );
    assert_eq!(
        evaluate_tier(10_000_000_000, sufficient_avail),
        (Some(ModelTier::Tier2), AsrSize::Base, false)
    );
    assert_eq!(
        evaluate_tier(15_900_000_000, sufficient_avail),
        (Some(ModelTier::Tier2), AsrSize::Base, false)
    );
    assert_eq!(
        evaluate_tier(16_000_000_000, sufficient_avail),
        (Some(ModelTier::Tier3), AsrSize::Small, false)
    );
    // Low available RAM (< 3.0 GB) forces cloud recommendation regardless of total RAM.
    assert_eq!(
        evaluate_tier(32 * GB, 2_999_999_999),
        (None, AsrSize::Tiny, true)
    );

    assert!(!check_post_download_tps(2.9));
    assert!(check_post_download_tps(3.0));
    assert!(check_post_download_tps(12.5));
    assert!(!check_post_download_tps(f32::NAN));

    let report = detect_hardware();
    assert!(report.total_ram_bytes > 0);
    assert!(report.cpu_cores >= 1);
}

#[test]
fn test_ipc_jsonl_roundtrip_no_api_key_field() {
    assert_eq!(CONFIRM_TIMEOUT_SECS, 20);
    assert_eq!(LOCAL_AGENT_TIMEOUT_SECS, 120);
    assert_eq!(CLOUD_AGENT_TIMEOUT_SECS, 60);
    assert_eq!(FOLLOWUP_WINDOW_SECS, 8);

    let req = AgentRequest {
        id: Uuid::new_v4().to_string(),
        transcript: "pause Spotify".to_string(),
        language: Language::En,
        prev_exchange: Some(PrevExchange {
            user: "open Spotify".to_string(),
            assistant: "Opened Spotify.".to_string(),
        }),
        provider: ProviderSpec {
            kind: ProviderKind::OpenAi,
            model_path: None,
            base_url: Some("https://api.openai.com/v1".to_string()),
            model: Some("gpt-4.1-mini".to_string()),
            n_ctx: 4096,
            n_gpu_layers: 0,
        },
    };

    let json_line = serde_json::to_string(&req).expect("serialize request");
    assert!(!json_line.contains('\n'));
    let val: serde_json::Value = serde_json::from_str(&json_line).expect("parse request json");
    assert_eq!(val["type"], "request");
    assert!(
        val.get("api_key").is_none(),
        "AgentRequest must not have api_key"
    );
    assert!(
        val["provider"].get("api_key").is_none(),
        "ProviderSpec must not have api_key"
    );
    let req_roundtrip: AgentRequest = serde_json::from_str(&json_line).expect("roundtrip request");
    assert_eq!(req_roundtrip, req);

    let events = [
        AgentEvent::Status {
            phase: "thinking".to_string(),
        },
        AgentEvent::ConfirmRequest {
            call_id: "call-1".to_string(),
            tool: "move_to_trash".to_string(),
            summary: "Move notes.txt to Trash".to_string(),
            args: json!({ "path": "~/notes.txt" }),
            risk: "confirm".to_string(),
        },
        AgentEvent::ToolResult {
            call_id: "call-1".to_string(),
            tool: "move_to_trash".to_string(),
            ok: true,
            summary: "Moved to Trash.".to_string(),
        },
        AgentEvent::Final {
            ok: true,
            say: "Done.".to_string(),
            error: None,
        },
    ];

    let expected_types = ["status", "confirm_request", "tool_result", "final"];
    for (event, expected_type) in events.iter().zip(expected_types) {
        let line = serde_json::to_string(event).expect("serialize event");
        assert!(!line.contains('\n'));
        let parsed_val: serde_json::Value = serde_json::from_str(&line).expect("parse event val");
        assert_eq!(parsed_val["type"], expected_type);
        let decoded: AgentEvent = serde_json::from_str(&line).expect("roundtrip event");
        assert_eq!(&decoded, event);
    }

    let confirm = ConfirmResponse {
        call_id: "call-1".to_string(),
        approved: true,
    };
    let confirm_line = serde_json::to_string(&confirm).expect("serialize confirm");
    let confirm_val: serde_json::Value =
        serde_json::from_str(&confirm_line).expect("parse confirm json");
    assert_eq!(confirm_val["type"], "confirm_response");
    let confirm_decoded: ConfirmResponse =
        serde_json::from_str(&confirm_line).expect("roundtrip confirm");
    assert_eq!(confirm_decoded, confirm);
}

#[test]
fn test_corrupt_credentials_error_does_not_leak_secret() {
    let dir = TempDir::new("corrupt-creds");
    let creds_path = dir.path.join("credentials.toml");
    let leaked_secret = "sk-leaked-secret-9999";
    fs::write(
        &creds_path,
        format!("openai = \"{leaked_secret}\" trailing"),
    )
    .expect("write corrupt");

    let err = store_api_key(ProviderKind::Gemini, "AIza-new-key", &creds_path)
        .expect_err("corrupt credentials.toml must return an error");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        !err.to_string().contains(leaked_secret),
        "error message leaked secret contents: {err}"
    );
}

#[test]
fn test_atomic_write_uses_unique_tmp_and_leaves_no_leftovers() {
    let dir = TempDir::new("atomic-tmp");
    let cfg_path = dir.path.join("config.toml");
    let fixed_cfg_tmp = dir.path.join("config.toml.tmp");
    fs::write(&fixed_cfg_tmp, "untouched-tmp-file").expect("write fixture tmp");

    let cfg = AppConfig::default();
    cfg.save(&cfg_path).expect("save config");
    assert_eq!(
        fs::read_to_string(&fixed_cfg_tmp).expect("read fixture tmp"),
        "untouched-tmp-file",
        "atomic_write must not touch fixed <path>.tmp"
    );

    let creds_path = dir.path.join("credentials.toml");
    let sentinel = dir.path.join("sentinel.txt");
    fs::write(&sentinel, "sentinel-untouched").expect("write sentinel");
    #[cfg(unix)]
    {
        let fixed_creds_tmp = dir.path.join("credentials.toml.tmp");
        std::os::unix::fs::symlink(&sentinel, &fixed_creds_tmp).expect("create symlink");
    }

    store_api_key(ProviderKind::OpenAi, "sk-safe-1234", &creds_path).expect("store api key");
    assert_eq!(
        fs::read_to_string(&sentinel).expect("read sentinel"),
        "sentinel-untouched",
        "atomic_write must not follow pre-existing <path>.tmp symlink"
    );

    // No UUID .tmp leftovers should remain in the directory.
    let tmp_entries: Vec<String> = fs::read_dir(&dir.path)
        .expect("read temp dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    for name in &tmp_entries {
        assert!(
            name == "config.toml.tmp" || name == "credentials.toml.tmp",
            "unexpected leftover temp file: {name}"
        );
    }

    assert_eq!(AppConfig::load(&cfg_path).expect("reload config"), cfg);
}
