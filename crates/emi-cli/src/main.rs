use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use emi_core::{
    config_dir, detect_hardware, redact_secrets, resolve_api_key, AgentEvent, AgentLoop,
    AgentRequest, AppConfig, AuditLog, ConfirmRequest, DesktopBackend, MemoryStore, ModelError,
    ProviderKind, ProviderSpec, TurnModel,
};
use emi_llm::{HttpLlmProvider, MockProvider};
use emi_platform::{native_platform, MockPlatform};
use emi_speech::{enroll_wake_variants, load_wav_mono_16k, AsrEngine, FakeAsr, TARGET_SAMPLE_RATE};
use serde_json::{json, Value};
use uuid::Uuid;

#[cfg(feature = "llama")]
use emi_llm::LlamaProvider;

const DEFAULT_N_CTX: u32 = 2048;
const ENROLL_TAKE_COUNT: usize = 5;

enum ActiveModel {
    Mock(MockProvider),
    Http(HttpLlmProvider),
    #[cfg(feature = "llama")]
    Llama(LlamaProvider),
}

impl TurnModel for ActiveModel {
    fn complete(&mut self, system: &str, user: &str, schema: &Value) -> Result<String, ModelError> {
        match self {
            Self::Mock(provider) => provider.complete(system, user, schema),
            Self::Http(provider) => provider.complete(system, user, schema),
            #[cfg(feature = "llama")]
            Self::Llama(provider) => provider.complete(system, user, schema),
        }
    }
}

impl ActiveModel {
    fn cleanup(&self) {
        if let Self::Http(provider) = self {
            if provider.kind() == ProviderKind::Ollama {
                let _ = provider.unload_ollama();
            }
        }
    }
}

fn main() -> ExitCode {
    match run(env::args().skip(1)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: impl IntoIterator<Item = String>) -> Result<bool, String> {
    let mut iter = args.into_iter();
    let Some(subcmd) = iter.next() else {
        return Err(usage().to_string());
    };

    match subcmd.as_str() {
        "ask" => cmd_ask(iter),
        "simulate" => cmd_simulate(iter),
        "bench" => cmd_bench(iter),
        "enroll" => cmd_enroll(iter),
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            Ok(true)
        }
        other => Err(format!("unknown subcommand '{other}'\n\n{}", usage())),
    }
}

fn usage() -> &'static str {
    "Usage:
  emi-cli ask \"<text>\" [--mock-script <file>] [--mock-platform]
  emi-cli simulate --wav <file> [--mock-script <file>]
  emi-cli bench
  emi-cli enroll --wav <f1> <f2> <f3> <f4> <f5> [--mock-transcripts <t1|t2|t3|t4|t5>]"
}

fn cmd_ask(mut args: impl Iterator<Item = String>) -> Result<bool, String> {
    let mut text: Option<String> = None;
    let mut mock_script: Option<PathBuf> = None;
    let mut mock_platform = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mock-script" => {
                let path = args
                    .next()
                    .ok_or_else(|| "missing path after --mock-script".to_string())?;
                mock_script = Some(PathBuf::from(path));
            }
            "--mock-platform" => {
                mock_platform = true;
            }
            flag if flag.starts_with("--") => {
                return Err(format!("unknown flag '{flag}' for ask"));
            }
            value => {
                if text.is_some() {
                    return Err("ask accepts a single transcript argument".to_string());
                }
                text = Some(value.to_string());
            }
        }
    }

    let transcript = text
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ask requires a non-empty text argument".to_string())?;

    let final_event = execute_request(&transcript, mock_script.as_deref(), mock_platform)?;
    if let AgentEvent::Final { ok, say, error } = final_event {
        if ok {
            println!("{say}");
            Ok(true)
        } else {
            if let Some(err) = error {
                eprintln!("{err}");
            }
            println!("{say}");
            Ok(false)
        }
    } else {
        Err("agent did not produce a Final event".to_string())
    }
}

fn cmd_simulate(mut args: impl Iterator<Item = String>) -> Result<bool, String> {
    let mut wav_path: Option<PathBuf> = None;
    let mut mock_script: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--wav" => {
                let path = args
                    .next()
                    .ok_or_else(|| "missing path after --wav".to_string())?;
                wav_path = Some(PathBuf::from(path));
            }
            "--mock-script" => {
                let path = args
                    .next()
                    .ok_or_else(|| "missing path after --mock-script".to_string())?;
                mock_script = Some(PathBuf::from(path));
            }
            other => {
                return Err(format!("unexpected argument '{other}' for simulate"));
            }
        }
    }

    let wav_path = wav_path.ok_or_else(|| "simulate requires --wav <file>".to_string())?;
    let samples = load_wav_mono_16k(&wav_path).map_err(|err| err.to_string())?;
    if samples.is_empty() {
        return Err(format!("WAV file is empty: {}", wav_path.display()));
    }

    let cfg = AppConfig::load(&config_dir().join("config.toml"))
        .map_err(|err| format!("failed to load config.toml: {err}"))?;

    // No sherpa model paths are configured in AppConfig yet; use deterministic FakeAsr offline.
    eprintln!("note: no local ASR model configured; using offline stub transcript for simulation");
    let mut asr = FakeAsr::with_transcripts(["simulated command"]);
    let transcript = asr
        .transcribe(&samples, TARGET_SAMPLE_RATE, Some(cfg.language))
        .map_err(|err| err.to_string())?;

    let default_script = vec![json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "Simulation complete.",
        "memory_ops": []
    })
    .to_string()];
    let replies = match mock_script.as_deref() {
        Some(path) => load_mock_script(path)?,
        None => default_script,
    };

    let mut model = ActiveModel::Mock(MockProvider::new(replies));
    let backend = MockPlatform::new();
    let final_event = run_agent_with_model(&cfg, &transcript, &mut model, &backend, &[])?;
    let ok = matches!(final_event, AgentEvent::Final { ok: true, .. });
    let encoded = serde_json::to_string(&final_event)
        .map_err(|err| format!("failed to serialize Final event: {err}"))?;
    println!("{encoded}");
    Ok(ok)
}

fn cmd_bench(mut args: impl Iterator<Item = String>) -> Result<bool, String> {
    if let Some(arg) = args.next() {
        return Err(format!("unexpected argument '{arg}' for bench"));
    }
    let report = detect_hardware();
    let encoded = serde_json::to_string_pretty(&report)
        .map_err(|err| format!("failed to serialize HardwareReport: {err}"))?;
    println!("{encoded}");
    Ok(true)
}

fn cmd_enroll(mut args: impl Iterator<Item = String>) -> Result<bool, String> {
    let mut wav_paths: Vec<PathBuf> = Vec::new();
    let mut mock_transcripts: Option<String> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--wav" => {
                for _ in 0..ENROLL_TAKE_COUNT {
                    let Some(path) = args.next() else {
                        return Err(format!(
                            "enroll requires exactly {ENROLL_TAKE_COUNT} WAV files after --wav"
                        ));
                    };
                    if path.starts_with("--") {
                        return Err(format!(
                            "enroll requires exactly {ENROLL_TAKE_COUNT} WAV files after --wav"
                        ));
                    }
                    wav_paths.push(PathBuf::from(path));
                }
            }
            "--mock-transcripts" => {
                let value = args
                    .next()
                    .ok_or_else(|| "missing value after --mock-transcripts".to_string())?;
                mock_transcripts = Some(value);
            }
            other => {
                return Err(format!("unexpected argument '{other}' for enroll"));
            }
        }
    }

    if wav_paths.len() != ENROLL_TAKE_COUNT {
        return Err(format!(
            "enroll requires --wav followed by exactly {ENROLL_TAKE_COUNT} WAV files"
        ));
    }

    let mut takes = Vec::with_capacity(ENROLL_TAKE_COUNT);
    for path in &wav_paths {
        takes.push(load_wav_mono_16k(path).map_err(|err| err.to_string())?);
    }

    let cfg = AppConfig::load(&config_dir().join("config.toml"))
        .map_err(|err| format!("failed to load config.toml: {err}"))?;

    let transcripts: Vec<String> = match mock_transcripts {
        Some(raw) => {
            let parts: Vec<String> = raw.split('|').map(|s| s.to_string()).collect();
            if parts.len() != ENROLL_TAKE_COUNT {
                return Err(format!(
                    "--mock-transcripts expects {ENROLL_TAKE_COUNT} '|'-separated entries, got {}",
                    parts.len()
                ));
            }
            parts
        }
        None => {
            eprintln!(
                "note: no local ASR model configured; using deterministic stub transcripts for wake enrollment"
            );
            vec![cfg.wake_phrase.clone(); ENROLL_TAKE_COUNT]
        }
    };

    let mut asr = FakeAsr::with_transcripts(transcripts);
    let variants = enroll_wake_variants(&takes, &mut asr).map_err(|err| err.to_string())?;
    let encoded = serde_json::to_string_pretty(&json!({ "wake_variants": variants }))
        .map_err(|err| format!("failed to serialize wake_variants: {err}"))?;
    println!("{encoded}");
    Ok(true)
}

fn execute_request(
    transcript: &str,
    mock_script: Option<&Path>,
    mock_platform: bool,
) -> Result<AgentEvent, String> {
    let cfg_dir = config_dir();
    let cfg = AppConfig::load(&cfg_dir.join("config.toml"))
        .map_err(|err| format!("failed to load config.toml: {err}"))?;
    let creds_path = cfg_dir.join("credentials.toml");

    let api_key = match cfg.provider {
        ProviderKind::Llama | ProviderKind::Ollama => None,
        kind => resolve_api_key(kind, &creds_path),
    };
    let secrets: Vec<String> = api_key.iter().cloned().collect();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();

    let spec = ProviderSpec {
        kind: cfg.provider,
        model_path: (cfg.provider == ProviderKind::Llama)
            .then(|| cfg.model_for(ProviderKind::Llama).map(str::to_string))
            .flatten(),
        base_url: cfg.active_base_url().map(str::to_string),
        model: cfg.active_model().map(str::to_string),
        n_ctx: DEFAULT_N_CTX,
        n_gpu_layers: 0,
    };

    let mut model = match mock_script {
        Some(path) => ActiveModel::Mock(MockProvider::new(load_mock_script(path)?)),
        None => match spec.kind {
            ProviderKind::Llama => build_llama_model(&spec)?,
            ProviderKind::Ollama
            | ProviderKind::OpenAi
            | ProviderKind::Gemini
            | ProviderKind::Anthropic => {
                let provider = HttpLlmProvider::new(spec, api_key)
                    .map_err(|err| redact_secrets(&err.to_string(), &secret_refs))?;
                ActiveModel::Http(provider)
            }
        },
    };

    let backend: Box<dyn DesktopBackend> = if mock_platform {
        Box::new(MockPlatform::new())
    } else {
        native_platform()
    };

    let event = run_agent_with_model(&cfg, transcript, &mut model, backend.as_ref(), &secrets)?;
    model.cleanup();
    Ok(event)
}

#[cfg(feature = "llama")]
fn build_llama_model(spec: &ProviderSpec) -> Result<ActiveModel, String> {
    let model_path = spec
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "no local GGUF model path configured for llama provider".to_string())?;
    let provider =
        LlamaProvider::load(Path::new(model_path), spec.n_ctx).map_err(|e| e.to_string())?;
    Ok(ActiveModel::Llama(provider))
}

#[cfg(not(feature = "llama"))]
fn build_llama_model(_spec: &ProviderSpec) -> Result<ActiveModel, String> {
    Err(
        "emi-cli was built without the 'llama' feature; pass --mock-script for offline runs"
            .to_string(),
    )
}

fn run_agent_with_model(
    cfg: &AppConfig,
    transcript: &str,
    model: &mut dyn TurnModel,
    backend: &dyn DesktopBackend,
    secrets: &[String],
) -> Result<AgentEvent, String> {
    let cfg_dir = config_dir();
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let memory = MemoryStore::new(cfg_dir.join("memory"));
    let audit = AuditLog::new(cfg_dir.join("audit.jsonl"));

    let req = AgentRequest {
        id: Uuid::new_v4().to_string(),
        transcript: transcript.to_string(),
        language: cfg.language,
        prev_exchange: None,
        provider: ProviderSpec {
            kind: cfg.provider,
            model_path: (cfg.provider == ProviderKind::Llama)
                .then(|| cfg.model_for(ProviderKind::Llama).map(str::to_string))
                .flatten(),
            base_url: cfg.active_base_url().map(str::to_string),
            model: cfg.active_model().map(str::to_string),
            n_ctx: DEFAULT_N_CTX,
            n_gpu_layers: 0,
        },
    };

    let mut agent = AgentLoop::new(home, cfg.allowlist.clone()).with_secrets(secrets.to_vec());
    let mut final_event = None;
    let mut confirm = |confirm_req: &ConfirmRequest| -> bool {
        eprintln!(
            "confirmation required for '{}' (headless mode denies by default): {}",
            confirm_req.tool, confirm_req.summary
        );
        false
    };
    let mut emit = |event: &AgentEvent| {
        if matches!(event, AgentEvent::Final { .. }) {
            final_event = Some(event.clone());
        }
    };

    let result = agent.run(
        &req,
        model,
        backend,
        &memory,
        &audit,
        &mut confirm,
        &mut emit,
    );

    Ok(final_event.unwrap_or(AgentEvent::Final {
        ok: result.ok,
        say: result.say,
        error: result.error,
    }))
}

fn load_mock_script(path: &Path) -> Result<Vec<String>, String> {
    let contents = fs::read_to_string(path)
        .map_err(|err| format!("failed to read mock script {}: {err}", path.display()))?;
    serde_json::from_str::<Vec<String>>(&contents)
        .map_err(|err| format!("invalid mock script JSON {}: {err}", path.display()))
}
