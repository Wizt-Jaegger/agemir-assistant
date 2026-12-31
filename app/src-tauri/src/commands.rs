//! Tauri IPC commands, redacted DTOs, event payloads, and pure testable daemon helpers.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use emi_core::{
    config_dir, contains_secret, detect_hardware, provider_env_var, redact_secrets,
    resolve_api_key, store_api_key, AllowlistEntry, AppConfig, AsrSize, AuditEntry, AuditLog,
    ConfirmResponse, HardwareReport, Language, MemoryFile, ModelTier, ProviderKind, ProviderSpec,
};
use emi_llm::{HttpLlmProvider, TurnModel, DEFAULT_OLLAMA_BASE_URL};
use emi_speech::{enroll_wake_variants, list_input_devices, load_wav_mono_16k, FakeAsr};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

use crate::agent_runner::AgentRunner;
use crate::downloader::{
    download_model_by_id, https_only_client, import_local_gguf as import_gguf_file,
};
use crate::tray::{update_tray, TrayState};

pub const EVENT_STATE: &str = "emi:state";
pub const EVENT_CONFIRM_REQUEST: &str = "emi:confirm_request";
pub const EVENT_DOWNLOAD_PROGRESS: &str = "emi:download_progress";
pub const EVENT_MIC_LEVEL: &str = "emi:mic_level";

const CLOUD_PROVIDERS: [ProviderKind; 3] = [
    ProviderKind::OpenAi,
    ProviderKind::Gemini,
    ProviderKind::Anthropic,
];
const DEFAULT_AUDIT_LIMIT: usize = 100;
const CONNECTION_TEST_TIMEOUT_SECS: u64 = 10;
const DEFAULT_TEST_N_CTX: u32 = 2048;

/// Resolved filesystem paths used by the daemon.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_path: PathBuf,
    pub credentials_path: PathBuf,
    pub memory_dir: PathBuf,
    pub audit_path: PathBuf,
    pub models_dir: PathBuf,
}

impl AppPaths {
    /// Resolves paths from standard OS config/data directories (honoring `AGEMIR_CONFIG_DIR`).
    pub fn from_env() -> Self {
        let cfg_dir = config_dir();
        let models_dir = dirs::data_local_dir()
            .unwrap_or_else(|| cfg_dir.clone())
            .join("AgemirAssistant")
            .join("models");
        Self {
            config_path: cfg_dir.join("config.toml"),
            credentials_path: cfg_dir.join("credentials.toml"),
            memory_dir: cfg_dir.join("memory"),
            audit_path: cfg_dir.join("audit.jsonl"),
            models_dir,
        }
    }

    /// Creates isolated paths rooted at `root` for deterministic testing.
    pub fn from_root(root: &Path) -> Self {
        Self {
            config_path: root.join("config.toml"),
            credentials_path: root.join("credentials.toml"),
            memory_dir: root.join("memory"),
            audit_path: root.join("audit.jsonl"),
            models_dir: root.join("models"),
        }
    }
}

/// Inner mutable state protected by [`DaemonState`]'s mutex.
#[derive(Default)]
pub struct DaemonInner {
    pub language: Language,
    pub tray_state: TrayState,
    pub muted: bool,
    pub simulate: bool,
    pub active_agent: Option<AgentRunner>,
    pub pending_confirm: Option<String>,
}

/// Shared Tauri-managed daemon state.
pub struct DaemonState {
    pub paths: AppPaths,
    pub inner: Mutex<DaemonInner>,
}

impl DaemonState {
    pub fn new(paths: AppPaths, language: Language, simulate: bool) -> Self {
        Self {
            paths,
            inner: Mutex::new(DaemonInner {
                language,
                tray_state: TrayState::Idle,
                muted: false,
                simulate,
                active_agent: None,
                pending_confirm: None,
            }),
        }
    }
}

/// Redacted configuration DTO returned by `get_config`.
/// Never contains raw API keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigDto {
    pub language: Language,
    pub wake_phrase: String,
    pub wake_variants: Vec<String>,
    pub wake_device: Option<String>,
    pub wake_threshold: f32,
    pub selected_tier: ModelTier,
    pub selected_asr: AsrSize,
    pub provider: ProviderKind,
    pub provider_models: BTreeMap<String, String>,
    pub provider_base_urls: BTreeMap<String, String>,
    pub cloud_consent_given: bool,
    pub tts_voice: Option<String>,
    pub autostart: bool,
    pub allowlist: Vec<AllowlistEntry>,
    #[serde(default)]
    pub onboarding_complete: bool,
    pub api_key_set: bool,
    pub provider_api_keys_set: BTreeMap<String, bool>,
    #[serde(default)]
    pub simulate: bool,
}

/// Payload emitted on the `emi:state` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateEventPayload {
    pub state: TrayState,
    pub muted: bool,
    #[serde(default)]
    pub simulate: bool,
}

/// Payload emitted on the `emi:confirm_request` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmEventPayload {
    pub call_id: String,
    pub tool: String,
    pub summary: String,
    pub args: Value,
    pub risk: String,
    pub timeout_secs: u64,
}

/// Payload emitted on the `emi:mic_level` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicLevelPayload {
    pub level: f32,
}

/// Result returned by `start_wake_enrollment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeEnrollmentResult {
    pub wake_variants: Vec<String>,
    pub note: Option<String>,
}

/// Result returned by `test_tts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsTestResult {
    pub spoken: bool,
    pub backend: String,
    pub message: String,
}

/// Result returned by `test_provider_connection`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub provider: ProviderKind,
    pub message: String,
}

/// Loads `config.toml` and returns a redacted [`ConfigDto`] with `api_key_set` booleans only.
pub fn get_config_dto(paths: &AppPaths) -> Result<ConfigDto, String> {
    get_config_dto_with_simulate(paths, false)
}

/// Loads `config.toml` and returns a redacted [`ConfigDto`] including active `--simulate` mode.
pub fn get_config_dto_with_simulate(paths: &AppPaths, simulate: bool) -> Result<ConfigDto, String> {
    let cfg = AppConfig::load(&paths.config_path)
        .map_err(|err| format!("failed to load config.toml: {err}"))?;

    let mut provider_api_keys_set = BTreeMap::new();
    for kind in CLOUD_PROVIDERS {
        let is_set = resolve_api_key(kind, &paths.credentials_path).is_some();
        provider_api_keys_set.insert(kind.as_str().to_string(), is_set);
    }

    let api_key_set = match cfg.provider {
        ProviderKind::Llama | ProviderKind::Ollama => provider_api_keys_set.values().any(|&v| v),
        active => *provider_api_keys_set.get(active.as_str()).unwrap_or(&false),
    };

    Ok(ConfigDto {
        language: cfg.language,
        wake_phrase: cfg.wake_phrase,
        wake_variants: cfg.wake_variants,
        wake_device: cfg.wake_device,
        wake_threshold: cfg.wake_threshold,
        selected_tier: cfg.selected_tier,
        selected_asr: cfg.selected_asr,
        provider: cfg.provider,
        provider_models: cfg.provider_models,
        provider_base_urls: cfg.provider_base_urls,
        cloud_consent_given: cfg.cloud_consent_given,
        tts_voice: cfg.tts_voice,
        autostart: cfg.autostart,
        allowlist: cfg.allowlist,
        onboarding_complete: cfg.onboarding_complete,
        api_key_set,
        provider_api_keys_set,
        simulate,
    })
}

/// Saves `config` atomically to `paths.config_path`.
pub fn save_config_at(paths: &AppPaths, config: &AppConfig) -> Result<(), String> {
    config
        .save(&paths.config_path)
        .map_err(|err| format!("failed to save config.toml: {err}"))
}

/// Write-only credential setter storing `key` in `credentials.toml` (POSIX `0600`).
/// Never echoes `key` in return values or errors.
pub fn set_api_key_at(paths: &AppPaths, provider: ProviderKind, key: &str) -> Result<(), String> {
    if provider_env_var(provider).is_none() {
        return Err(format!(
            "provider '{}' does not use an API key",
            provider.as_str()
        ));
    }
    store_api_key(provider, key, &paths.credentials_path)
        .map_err(|_| format!("failed to persist API key for '{}'", provider.as_str()))
}

/// Reads up to `limit` most recent entries from `audit.jsonl`.
pub fn read_audit_log_at(paths: &AppPaths, limit: usize) -> Result<Vec<AuditEntry>, String> {
    AuditLog::new(&paths.audit_path)
        .read_recent(limit)
        .map_err(|err| format!("failed to read audit log: {err}"))
}

/// Reads a single allowed Markdown memory file (`profile.md`, `apps.md`, or `notes.md`).
pub fn read_memory_file_at(paths: &AppPaths, file: MemoryFile) -> Result<String, String> {
    let target = paths.memory_dir.join(file.filename());
    match fs::read_to_string(&target) {
        Ok(contents) => Ok(contents),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("failed to read {}: {err}", file.filename())),
    }
}

/// Validates and atomically writes a Markdown memory file (`profile.md`, `apps.md`, or `notes.md`).
pub fn save_memory_file_at(
    paths: &AppPaths,
    file: MemoryFile,
    content: &str,
) -> Result<(), String> {
    if contains_secret(content) {
        return Err("memory content appears to contain a secret and was rejected".to_string());
    }
    if content.len() > file.max_bytes() {
        return Err(format!(
            "{} exceeds maximum size of {} bytes (got {})",
            file.filename(),
            file.max_bytes(),
            content.len()
        ));
    }
    let target = paths.memory_dir.join(file.filename());
    atomic_write_private(&target, content.as_bytes())
        .map_err(|err| format!("failed to save {}: {err}", file.filename()))
}

fn atomic_write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp_path = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp_path)?;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Tests connectivity for local or cloud LLM providers with strict secret redaction.
pub fn test_provider_connection_at(
    paths: &AppPaths,
    provider: ProviderKind,
    base_url: Option<String>,
    model: Option<String>,
) -> ConnectionTestResult {
    match provider {
        ProviderKind::Llama => {
            let Some(path_str) = model.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                return ConnectionTestResult {
                    ok: false,
                    provider,
                    message: "no local .gguf model path provided".to_string(),
                };
            };
            let path = Path::new(path_str);
            if path.is_file() {
                ConnectionTestResult {
                    ok: true,
                    provider,
                    message: "local GGUF model file found".to_string(),
                }
            } else {
                ConnectionTestResult {
                    ok: false,
                    provider,
                    message: format!("local GGUF model file not found: {path_str}"),
                }
            }
        }
        ProviderKind::Ollama => {
            let raw_base = base_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_OLLAMA_BASE_URL);
            let normalized = if raw_base.contains("://") {
                raw_base.to_string()
            } else {
                format!("http://{raw_base}")
            };
            let base = normalized.trim_end_matches('/');
            let url = format!("{base}/api/tags");
            let client = match Client::builder()
                .timeout(Duration::from_secs(CONNECTION_TEST_TIMEOUT_SECS))
                .build()
            {
                Ok(c) => c,
                Err(err) => {
                    return ConnectionTestResult {
                        ok: false,
                        provider,
                        message: format!("failed to build HTTP client: {err}"),
                    };
                }
            };
            match client.get(&url).send() {
                Ok(resp) if resp.status().is_success() => ConnectionTestResult {
                    ok: true,
                    provider,
                    message: format!("Ollama reachable at {base}"),
                },
                Ok(resp) => ConnectionTestResult {
                    ok: false,
                    provider,
                    message: format!("Ollama returned HTTP {}", resp.status().as_u16()),
                },
                Err(err) => ConnectionTestResult {
                    ok: false,
                    provider,
                    message: format!("failed to reach Ollama: {err}"),
                },
            }
        }
        ProviderKind::OpenAi | ProviderKind::Gemini | ProviderKind::Anthropic => {
            let api_key = resolve_api_key(provider, &paths.credentials_path);
            let secrets: Vec<String> = api_key.iter().cloned().collect();
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let spec = ProviderSpec {
                kind: provider,
                model_path: None,
                base_url,
                model,
                n_ctx: DEFAULT_TEST_N_CTX,
                n_gpu_layers: 0,
            };
            let mut llm = match HttpLlmProvider::new(spec, api_key) {
                Ok(p) => p,
                Err(err) => {
                    return ConnectionTestResult {
                        ok: false,
                        provider,
                        message: redact_secrets(&err.0, &secret_refs),
                    };
                }
            };
            let schema = json!({
                "type": "object",
                "properties": { "ok": { "type": "boolean" } },
                "required": ["ok"],
                "additionalProperties": false
            });
            match llm.complete("Reply with {\"ok\":true}.", "ping", &schema) {
                Ok(_) => ConnectionTestResult {
                    ok: true,
                    provider,
                    message: format!("{} connection verified", provider.as_str()),
                },
                Err(err) => ConnectionTestResult {
                    ok: false,
                    provider,
                    message: redact_secrets(&err.0, &secret_refs),
                },
            }
        }
    }
}

#[tauri::command]
pub fn get_config(state: State<'_, DaemonState>) -> Result<ConfigDto, String> {
    let simulate = state.inner.lock().map(|g| g.simulate).unwrap_or(false);
    get_config_dto_with_simulate(&state.paths, simulate)
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, DaemonState>,
    config: AppConfig,
) -> Result<(), String> {
    let prev_autostart = AppConfig::load(&state.paths.config_path)
        .map(|cfg| cfg.autostart)
        .unwrap_or(false);
    save_config_at(&state.paths, &config)?;
    if config.autostart != prev_autostart {
        sync_autostart(&app, config.autostart);
    }
    let (tray_state, muted) = {
        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "daemon state poisoned".to_string())?;
        inner.language = config.language;
        (inner.tray_state, inner.muted)
    };
    update_tray(&app, config.language, tray_state, muted);
    Ok(())
}

fn sync_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let autolaunch = app.autolaunch();
    let result = if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    };
    if let Err(err) = result {
        let action = if enabled { "enable" } else { "disable" };
        eprintln!("warning: failed to {action} autostart: {err}");
    }
}

#[tauri::command]
pub fn set_api_key(
    state: State<'_, DaemonState>,
    provider: ProviderKind,
    key: String,
) -> Result<(), String> {
    set_api_key_at(&state.paths, provider, &key)
}

#[tauri::command]
pub async fn run_benchmark() -> Result<HardwareReport, String> {
    tokio::task::spawn_blocking(detect_hardware)
        .await
        .map_err(|err| format!("benchmark task failed: {err}"))
}

#[tauri::command]
pub async fn download_model(
    app: AppHandle,
    state: State<'_, DaemonState>,
    model_id: String,
) -> Result<String, String> {
    let dest_dir = state.paths.models_dir.clone();
    tokio::task::spawn_blocking(move || {
        let client = https_only_client().map_err(|err| err.to_string())?;
        let path = download_model_by_id(&model_id, &dest_dir, &client, |progress| {
            let _ = app.emit(EVENT_DOWNLOAD_PROGRESS, progress);
        })
        .map_err(|err| err.to_string())?;
        Ok::<String, String>(path.display().to_string())
    })
    .await
    .map_err(|err| format!("download task failed: {err}"))?
}

#[tauri::command]
pub async fn import_local_gguf(
    state: State<'_, DaemonState>,
    path: String,
) -> Result<String, String> {
    let dest_dir = state.paths.models_dir.clone();
    tokio::task::spawn_blocking(move || {
        let imported =
            import_gguf_file(Path::new(&path), &dest_dir).map_err(|err| err.to_string())?;
        Ok::<String, String>(imported.display().to_string())
    })
    .await
    .map_err(|err| format!("import task failed: {err}"))?
}

#[tauri::command]
pub fn list_audio_devices() -> Result<Vec<String>, String> {
    list_input_devices().map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn start_wake_enrollment(
    state: State<'_, DaemonState>,
    take_paths: Option<Vec<String>>,
) -> Result<WakeEnrollmentResult, String> {
    let cfg = AppConfig::load(&state.paths.config_path)
        .map_err(|err| format!("failed to load config.toml: {err}"))?;

    if let Some(paths) = take_paths {
        if paths.is_empty() {
            return Err("at least one enrollment audio path is required".to_string());
        }
        let phrase = cfg.wake_phrase.clone();
        return tokio::task::spawn_blocking(move || {
            let mut takes = Vec::with_capacity(paths.len());
            for path in &paths {
                let samples = load_wav_mono_16k(Path::new(path)).map_err(|err| err.to_string())?;
                takes.push(samples);
            }
            let mut asr = FakeAsr::with_transcripts(vec![phrase; takes.len()]);
            let variants = enroll_wake_variants(&takes, &mut asr).map_err(|err| err.to_string())?;
            Ok(WakeEnrollmentResult {
                wake_variants: variants,
                note: Some(
                    "enrolled using offline stub ASR (enable 'sherpa' feature for live ASR)"
                        .to_string(),
                ),
            })
        })
        .await
        .map_err(|err| format!("enrollment task failed: {err}"))?;
    }

    Ok(WakeEnrollmentResult {
        wake_variants: vec![cfg.wake_phrase],
        note: Some(
            "live microphone enrollment requires the 'sherpa' feature and downloaded Whisper models"
                .to_string(),
        ),
    })
}

#[tauri::command]
pub async fn test_tts(
    state: State<'_, DaemonState>,
    text: Option<String>,
    language: Option<Language>,
) -> Result<TtsTestResult, String> {
    let cfg = AppConfig::load(&state.paths.config_path)
        .map_err(|err| format!("failed to load config.toml: {err}"))?;
    let lang = language.unwrap_or(cfg.language);
    let phrase = text.unwrap_or_else(|| match lang {
        Language::En => "Hello, I am Emi. Voice output is working.".to_string(),
        Language::Es => "Hola, soy Emi. La salida de voz está funcionando.".to_string(),
    });

    tokio::task::spawn_blocking(move || speak_test_phrase(&phrase, lang))
        .await
        .map_err(|err| format!("TTS test task failed: {err}"))?
}

#[cfg(feature = "os-tts")]
fn speak_test_phrase(phrase: &str, lang: Language) -> Result<TtsTestResult, String> {
    use emi_speech::{OsTtsEngine, TtsEngine};
    let mut engine = OsTtsEngine::new().map_err(|err| err.to_string())?;
    engine.speak(phrase, lang).map_err(|err| err.to_string())?;
    Ok(TtsTestResult {
        spoken: true,
        backend: "os-tts".to_string(),
        message: "OK".to_string(),
    })
}

#[cfg(not(feature = "os-tts"))]
fn speak_test_phrase(_phrase: &str, _lang: Language) -> Result<TtsTestResult, String> {
    Ok(TtsTestResult {
        spoken: false,
        backend: "stub".to_string(),
        message: "os-tts feature is not enabled in this build".to_string(),
    })
}

#[tauri::command]
pub fn submit_confirmation(
    state: State<'_, DaemonState>,
    call_id: String,
    approved: bool,
) -> Result<bool, String> {
    let mut inner = state
        .inner
        .lock()
        .map_err(|_| "daemon state poisoned".to_string())?;
    if inner.pending_confirm.as_deref() != Some(call_id.as_str()) {
        return Ok(false);
    }
    inner.pending_confirm = None;
    let Some(runner) = inner.active_agent.as_mut() else {
        return Ok(false);
    };
    runner
        .send_confirm(&ConfirmResponse { call_id, approved })
        .map_err(|err| format!("failed to send confirmation to emi-agent: {err}"))?;
    Ok(true)
}

#[tauri::command]
pub fn read_audit_log(
    state: State<'_, DaemonState>,
    limit: Option<usize>,
) -> Result<Vec<AuditEntry>, String> {
    read_audit_log_at(&state.paths, limit.unwrap_or(DEFAULT_AUDIT_LIMIT))
}

#[tauri::command]
pub fn read_memory_file(state: State<'_, DaemonState>, file: MemoryFile) -> Result<String, String> {
    read_memory_file_at(&state.paths, file)
}

#[tauri::command]
pub fn save_memory_file(
    state: State<'_, DaemonState>,
    file: MemoryFile,
    content: String,
) -> Result<(), String> {
    save_memory_file_at(&state.paths, file, &content)
}

#[tauri::command]
pub fn set_mute(
    app: AppHandle,
    state: State<'_, DaemonState>,
    muted: bool,
) -> Result<bool, String> {
    Ok(crate::apply_mute_with_state(&app, &state, muted))
}

#[tauri::command]
pub fn kill_active_agent(app: AppHandle, state: State<'_, DaemonState>) -> Result<bool, String> {
    Ok(crate::kill_agent_with_state(&app, &state))
}

#[tauri::command]
pub async fn test_provider_connection(
    state: State<'_, DaemonState>,
    provider: ProviderKind,
    base_url: Option<String>,
    model: Option<String>,
) -> Result<ConnectionTestResult, String> {
    let paths = state.paths.clone();
    tokio::task::spawn_blocking(move || {
        test_provider_connection_at(&paths, provider, base_url, model)
    })
    .await
    .map_err(|err| format!("connection test task failed: {err}"))
}
