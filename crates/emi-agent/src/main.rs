use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use emi_core::{
    config_dir, redact_secrets, resolve_api_key, AgentEvent, AgentLoop, AgentRequest, AppConfig,
    AuditLog, ConfirmRequest, ConfirmResponse, DesktopBackend, Language, MemoryStore, ModelError,
    ProviderKind, TurnModel, CONFIRM_TIMEOUT_SECS,
};
use emi_llm::{HttpLlmProvider, MockProvider};
use emi_platform::{native_platform, MockPlatform};
use serde_json::Value;

#[cfg(feature = "llama")]
use emi_llm::LlamaProvider;

const CONFIRM_TIMEOUT_ENV_MS: &str = "AGEMIR_CONFIRM_TIMEOUT_MS";

struct CliArgs {
    mock_script: Option<PathBuf>,
    mock_platform: bool,
}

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
                // Best-effort unload; never fail the request or emit unredacted errors.
                let _ = provider.unload_ollama();
            }
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) | Err(_) => ExitCode::FAILURE,
    }
}

fn run() -> Result<bool, ()> {
    let args = match parse_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(msg) => {
            emit_fatal(Language::En, &msg, &[]);
            return Err(());
        }
    };

    let stdin_rx = spawn_stdin_reader();
    let first_line = match stdin_rx.recv() {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => {
            emit_fatal(
                Language::En,
                "empty stdin: expected AgentRequest JSON line",
                &[],
            );
            return Err(());
        }
        Ok(Err(err)) => {
            emit_fatal(Language::En, &format!("failed to read stdin: {err}"), &[]);
            return Err(());
        }
        Err(_) => {
            emit_fatal(
                Language::En,
                "stdin reader terminated before AgentRequest",
                &[],
            );
            return Err(());
        }
    };

    let req: AgentRequest = match serde_json::from_str(first_line.trim()) {
        Ok(req) => req,
        Err(err) => {
            emit_fatal(
                Language::En,
                &format!("invalid AgentRequest JSON: {err}"),
                &[],
            );
            return Err(());
        }
    };

    let cfg_dir = config_dir();
    let cfg_path = cfg_dir.join("config.toml");
    let creds_path = cfg_dir.join("credentials.toml");

    // Never resolve or attach cloud API keys to local loopback providers (Llama / Ollama).
    let api_key = match req.provider.kind {
        ProviderKind::Llama | ProviderKind::Ollama => None,
        kind => resolve_api_key(kind, &creds_path),
    };
    let secrets: Vec<String> = api_key.iter().cloned().collect();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();

    let cfg = match AppConfig::load(&cfg_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            emit_fatal(
                req.language,
                &format!("failed to load config.toml: {err}"),
                &secret_refs,
            );
            return Err(());
        }
    };

    let mut model = match build_model(&args, &req, api_key) {
        Ok(model) => model,
        Err(err) => {
            emit_fatal(req.language, &err, &secret_refs);
            return Err(());
        }
    };

    let backend: Box<dyn DesktopBackend> = if args.mock_platform {
        Box::new(MockPlatform::new())
    } else {
        native_platform()
    };

    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let memory = MemoryStore::new(cfg_dir.join("memory"));
    let audit = AuditLog::new(cfg_dir.join("audit.jsonl"));
    let timeout = confirm_timeout();

    let mut agent = AgentLoop::new(home, cfg.allowlist).with_secrets(secrets.clone());
    let mut confirm = |confirm_req: &ConfirmRequest| -> bool {
        wait_for_confirm(&stdin_rx, &confirm_req.call_id, timeout)
    };
    let mut emit = |event: &AgentEvent| {
        emit_event(event);
    };

    let result = agent.run(
        &req,
        &mut model,
        backend.as_ref(),
        &memory,
        &audit,
        &mut confirm,
        &mut emit,
    );

    model.cleanup();
    Ok(result.ok)
}

fn parse_args(iter: impl IntoIterator<Item = String>) -> Result<CliArgs, String> {
    let mut mock_script = None;
    let mut mock_platform = false;
    let mut args = iter.into_iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mock-script" => {
                let value = args
                    .next()
                    .ok_or_else(|| "missing path after --mock-script".to_string())?;
                mock_script = Some(PathBuf::from(value));
            }
            "--mock-platform" => {
                mock_platform = true;
            }
            _ => {
                // Never echo unknown argument values back, in case a secret was passed via argv.
                return Err(
                    "unexpected CLI argument; transcripts, memory, and secrets are not accepted on argv"
                        .to_string(),
                );
            }
        }
    }

    Ok(CliArgs {
        mock_script,
        mock_platform,
    })
}

fn build_model(
    args: &CliArgs,
    req: &AgentRequest,
    api_key: Option<String>,
) -> Result<ActiveModel, String> {
    if let Some(script_path) = &args.mock_script {
        let replies = load_mock_script(script_path)?;
        return Ok(ActiveModel::Mock(MockProvider::new(replies)));
    }

    match req.provider.kind {
        ProviderKind::Llama => build_llama_model(req),
        ProviderKind::Ollama
        | ProviderKind::OpenAi
        | ProviderKind::Gemini
        | ProviderKind::Anthropic => {
            let provider = HttpLlmProvider::new(req.provider.clone(), api_key)
                .map_err(|err| err.to_string())?;
            Ok(ActiveModel::Http(provider))
        }
    }
}

#[cfg(feature = "llama")]
fn build_llama_model(req: &AgentRequest) -> Result<ActiveModel, String> {
    let model_path = req
        .provider
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "missing provider.model_path for llama provider".to_string())?;
    let provider = LlamaProvider::load(Path::new(model_path), req.provider.n_ctx)
        .map_err(|e| e.to_string())?;
    Ok(ActiveModel::Llama(provider))
}

#[cfg(not(feature = "llama"))]
fn build_llama_model(_req: &AgentRequest) -> Result<ActiveModel, String> {
    Err("emi-agent was built without the 'llama' feature".to_string())
}

fn load_mock_script(path: &Path) -> Result<Vec<String>, String> {
    let contents = fs::read_to_string(path)
        .map_err(|err| format!("failed to read mock script {}: {err}", path.display()))?;
    serde_json::from_str::<Vec<String>>(&contents)
        .map_err(|err| format!("invalid mock script JSON {}: {err}", path.display()))
}

fn spawn_stdin_reader() -> Receiver<io::Result<Option<String>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        loop {
            let mut line = String::new();
            match lock.read_line(&mut line) {
                Ok(0) => {
                    let _ = tx.send(Ok(None));
                    break;
                }
                Ok(_) => {
                    if tx.send(Ok(Some(line))).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                    break;
                }
            }
        }
    });
    rx
}

fn confirm_timeout() -> Duration {
    if let Ok(raw) = env::var(CONFIRM_TIMEOUT_ENV_MS) {
        if let Ok(ms) = raw.trim().parse::<u64>() {
            return Duration::from_millis(ms);
        }
    }
    Duration::from_secs(CONFIRM_TIMEOUT_SECS)
}

fn wait_for_confirm(
    rx: &Receiver<io::Result<Option<String>>>,
    call_id: &str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(CONFIRM_TIMEOUT_SECS));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        match rx.recv_timeout(remaining) {
            Ok(Ok(Some(line))) => {
                if let Ok(resp) = serde_json::from_str::<ConfirmResponse>(line.trim()) {
                    if resp.call_id == call_id {
                        return resp.approved;
                    }
                }
            }
            Ok(Ok(None))
            | Ok(Err(_))
            | Err(RecvTimeoutError::Timeout)
            | Err(RecvTimeoutError::Disconnected) => {
                return false;
            }
        }
    }
}

fn emit_event(event: &AgentEvent) {
    if let Ok(encoded) = serde_json::to_string(event) {
        let stdout = io::stdout();
        let mut lock = stdout.lock();
        let _ = writeln!(lock, "{encoded}");
        let _ = lock.flush();
    }
}

fn emit_fatal(language: Language, message: &str, secrets: &[&str]) {
    let say = match language {
        Language::En => "I ran into an error and couldn't complete that.",
        Language::Es => "Ocurrió un error y no pude completar la solicitud.",
    };
    let redacted = redact_secrets(message, secrets);
    emit_event(&AgentEvent::Final {
        ok: false,
        say: say.to_string(),
        error: Some(redacted),
    });
}
