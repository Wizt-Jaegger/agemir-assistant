//! Bounded, grammar-constrained agent turn loop with localized EN/ES prompts,
//! argument repair retries, confirmation gating, memory persistence, and audit logging.

use std::fmt;
use std::path::PathBuf;
use std::time::Instant;

use jiff::{Timestamp, Zoned};
use jsonschema::Validator;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::audit::{AuditEntry, AuditLog};
use crate::config::{AllowlistEntry, Language};
use crate::ipc::{AgentEvent, AgentRequest, PrevExchange};
use crate::memory::{MemoryOp, MemoryOpKind, MemoryStore};
use crate::redact::redact_secrets;
use crate::safety::RiskLevel;
use crate::schema::{turn_response_schema, ModelTurn, TurnKind};
use crate::tools::{
    truncate_utf8, DesktopBackend, InstalledApp, ToolContext, ToolRegistry, TOOL_OUTPUT_MAX_BYTES,
};

/// Maximum number of tool executions permitted per user request.
pub const MAX_STEPS: usize = 6;
/// Maximum number of repair retries allowed per step after JSON or schema validation failure.
pub const MAX_REPAIR_RETRIES: usize = 2;

const MAX_APPS_IN_PROMPT: usize = 40;

/// Error returned by a [`TurnModel`] implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelError(pub String);

impl ModelError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelError {}

impl From<String> for ModelError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for ModelError {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

/// Provider-agnostic single-turn structured LLM completion trait.
pub trait TurnModel: Send {
    fn complete(&mut self, system: &str, user: &str, schema: &Value) -> Result<String, ModelError>;
}

/// Confirmation prompt payload passed to the caller's confirmation callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub call_id: String,
    pub tool: String,
    pub summary: String,
    pub args: Value,
    pub risk: RiskLevel,
}

/// Summary returned when [`AgentLoop::run`] finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalResult {
    pub ok: bool,
    pub say: String,
    pub error: Option<String>,
    pub steps_executed: usize,
}

/// Executes a single user request through a bounded loop of schema-validated model turns.
pub struct AgentLoop {
    registry: ToolRegistry,
    home: PathBuf,
    allowlist: Vec<AllowlistEntry>,
    secrets: Vec<String>,
}

impl AgentLoop {
    /// Creates an [`AgentLoop`] rooted at `home` using the supplied exact CLI allowlist.
    pub fn new(home: impl Into<PathBuf>, allowlist: Vec<AllowlistEntry>) -> Self {
        Self {
            registry: ToolRegistry::new(),
            home: home.into(),
            allowlist,
            secrets: Vec::new(),
        }
    }

    /// Registers secrets to redact from audit entries, emitted events, and model observations.
    pub fn with_secrets(mut self, secrets: Vec<String>) -> Self {
        self.secrets = secrets;
        self
    }

    /// Returns a reference to the underlying v1 tool registry.
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// Runs the bounded agent loop for `req`, flushing memory operations and appending to
    /// `recent.md` and `audit.jsonl` before returning.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        req: &AgentRequest,
        model: &mut dyn TurnModel,
        backend: &dyn DesktopBackend,
        memory: &MemoryStore,
        audit: &AuditLog,
        confirm: &mut dyn FnMut(&ConfirmRequest) -> bool,
        emit: &mut dyn FnMut(&AgentEvent),
    ) -> FinalResult {
        let schema = turn_response_schema(self.registry.tool_names());
        let turn_validator = jsonschema::draft7::new(&schema)
            .expect("built-in turn response schema must be valid Draft-07");
        let secret_refs: Vec<&str> = self.secrets.iter().map(String::as_str).collect();

        let now = Zoned::now();
        let today = now.date();
        let memory_ctx = memory.load_prompt_context().unwrap_or_default();
        let installed_apps = backend.list_installed_apps().unwrap_or_default();
        let system_prompt = build_system_prompt(
            req.language,
            &now,
            std::env::consts::OS,
            &installed_apps,
            &memory_ctx,
            req.prev_exchange.as_ref(),
            &self.registry,
        );

        let mut user_prompt = req.transcript.clone();
        let mut collected_memory_ops: Vec<MemoryOp> = Vec::new();
        let mut steps_executed = 0usize;

        loop {
            emit(&AgentEvent::Status {
                phase: "thinking".to_string(),
            });

            let mut repair_attempts = 0usize;
            let mut attempt_prompt = user_prompt.clone();
            let parsed_turn = loop {
                let raw = match model.complete(&system_prompt, &attempt_prompt, &schema) {
                    Ok(text) => text,
                    Err(err) => {
                        let msg = redact_secrets(&err.to_string(), &secret_refs);
                        return self.finalize(
                            req,
                            false,
                            localized_model_error(req.language),
                            Some(msg),
                            steps_executed,
                            &collected_memory_ops,
                            today,
                            memory,
                            audit,
                            emit,
                            &secret_refs,
                        );
                    }
                };

                match parse_and_validate_turn(&raw, &turn_validator, &self.registry) {
                    Ok(turn) => break turn,
                    Err(validation_err) => {
                        if repair_attempts >= MAX_REPAIR_RETRIES {
                            let err_msg = redact_secrets(
                                &format!(
                                    "exhausted {MAX_REPAIR_RETRIES} repair retries: {validation_err}"
                                ),
                                &secret_refs,
                            );
                            return self.finalize(
                                req,
                                false,
                                localized_repair_exhausted(req.language),
                                Some(err_msg),
                                steps_executed,
                                &collected_memory_ops,
                                today,
                                memory,
                                audit,
                                emit,
                                &secret_refs,
                            );
                        }
                        repair_attempts += 1;
                        attempt_prompt.push_str(&format!(
                            "\n\n[Validation error (attempt {repair_attempts}/{MAX_REPAIR_RETRIES})]: {validation_err}\nFix your JSON response and try again."
                        ));
                    }
                }
            };

            if parsed_turn.kind == TurnKind::Done {
                collected_memory_ops.extend(parsed_turn.memory_ops);
                let say = if parsed_turn.say.trim().is_empty() {
                    localized_default_done(req.language)
                } else {
                    parsed_turn.say
                };
                return self.finalize(
                    req,
                    true,
                    say,
                    None,
                    steps_executed,
                    &collected_memory_ops,
                    today,
                    memory,
                    audit,
                    emit,
                    &secret_refs,
                );
            }

            if steps_executed >= MAX_STEPS {
                let err_msg = format!("reached maximum tool steps ({MAX_STEPS})");
                return self.finalize(
                    req,
                    false,
                    localized_step_limit(req.language, MAX_STEPS),
                    Some(err_msg),
                    steps_executed,
                    &collected_memory_ops,
                    today,
                    memory,
                    audit,
                    emit,
                    &secret_refs,
                );
            }

            steps_executed += 1;
            let call_id = Uuid::new_v4().to_string();
            let tool = parsed_turn.tool;
            let args = parsed_turn.args;
            let redacted_args = redact_json(&args, &secret_refs);
            let (risk, risk_reason) =
                self.registry
                    .classify_risk(&tool, &args, &self.home, &self.allowlist);

            match risk {
                RiskLevel::Blocked => {
                    let status = redact_secrets(&format!("blocked: {risk_reason}"), &secret_refs);
                    let _ = audit.append(
                        &AuditEntry {
                            ts: Timestamp::now().to_string(),
                            request_id: req.id.clone(),
                            tool: tool.clone(),
                            args: redacted_args,
                            risk: risk.as_str().to_string(),
                            confirmed: false,
                            ok: false,
                            status: status.clone(),
                            duration_ms: 0,
                        },
                        &secret_refs,
                    );
                    emit(&AgentEvent::ToolResult {
                        call_id,
                        tool: tool.clone(),
                        ok: false,
                        summary: status.clone(),
                    });
                    user_prompt.push_str(&format!("\n\n[Tool {tool} BLOCKED]: {status}"));
                }
                RiskLevel::Confirm => {
                    let summary = localized_confirm_summary(req.language, &tool, &redacted_args);
                    let confirm_req = ConfirmRequest {
                        call_id: call_id.clone(),
                        tool: tool.clone(),
                        summary: summary.clone(),
                        args: redacted_args.clone(),
                        risk: RiskLevel::Confirm,
                    };
                    emit(&AgentEvent::ConfirmRequest {
                        call_id: call_id.clone(),
                        tool: tool.clone(),
                        summary,
                        args: redacted_args.clone(),
                        risk: RiskLevel::Confirm.as_str().to_string(),
                    });

                    if !confirm(&confirm_req) {
                        let denied_summary = localized_denied(req.language);
                        let _ = audit.append(
                            &AuditEntry {
                                ts: Timestamp::now().to_string(),
                                request_id: req.id.clone(),
                                tool: tool.clone(),
                                args: redacted_args,
                                risk: RiskLevel::Confirm.as_str().to_string(),
                                confirmed: false,
                                ok: false,
                                status: "denied by user".to_string(),
                                duration_ms: 0,
                            },
                            &secret_refs,
                        );
                        emit(&AgentEvent::ToolResult {
                            call_id,
                            tool: tool.clone(),
                            ok: false,
                            summary: denied_summary,
                        });
                        user_prompt.push_str(&format!(
                            "\n\n[Tool {tool} DENIED]: user declined confirmation"
                        ));
                    } else if self.execute_and_record(
                        req,
                        &call_id,
                        &tool,
                        &args,
                        &redacted_args,
                        RiskLevel::Confirm,
                        true,
                        backend,
                        audit,
                        emit,
                        &secret_refs,
                        &mut user_prompt,
                    ) {
                        collected_memory_ops.extend(parsed_turn.memory_ops);
                    }
                }
                RiskLevel::Safe => {
                    if self.execute_and_record(
                        req,
                        &call_id,
                        &tool,
                        &args,
                        &redacted_args,
                        RiskLevel::Safe,
                        false,
                        backend,
                        audit,
                        emit,
                        &secret_refs,
                        &mut user_prompt,
                    ) {
                        collected_memory_ops.extend(parsed_turn.memory_ops);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_and_record(
        &self,
        req: &AgentRequest,
        call_id: &str,
        tool: &str,
        args: &Value,
        redacted_args: &Value,
        risk: RiskLevel,
        confirmed: bool,
        backend: &dyn DesktopBackend,
        audit: &AuditLog,
        emit: &mut dyn FnMut(&AgentEvent),
        secret_refs: &[&str],
        user_prompt: &mut String,
    ) -> bool {
        emit(&AgentEvent::Status {
            phase: "running_tool".to_string(),
        });
        let started = Instant::now();
        let ctx = ToolContext {
            home: &self.home,
            allowlist: &self.allowlist,
            backend,
        };
        let result = self.registry.execute(tool, args, &ctx);
        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let summary = redact_secrets(&result.summary, secret_refs);
        let output = truncate_utf8(
            &redact_secrets(&result.output, secret_refs),
            TOOL_OUTPUT_MAX_BYTES,
        );
        let status = if result.ok || output.is_empty() {
            summary.clone()
        } else {
            truncate_utf8(&format!("{summary}: {output}"), TOOL_OUTPUT_MAX_BYTES)
        };

        let _ = audit.append(
            &AuditEntry {
                ts: Timestamp::now().to_string(),
                request_id: req.id.clone(),
                tool: tool.to_string(),
                args: redacted_args.clone(),
                risk: risk.as_str().to_string(),
                confirmed,
                ok: result.ok,
                status,
                duration_ms,
            },
            secret_refs,
        );

        emit(&AgentEvent::ToolResult {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            ok: result.ok,
            summary: summary.clone(),
        });

        let tag = if result.ok { "OK" } else { "ERROR" };
        user_prompt.push_str(&format!("\n\n[Tool {tool} {tag}]: {summary}\n{output}"));
        result.ok
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize(
        &self,
        req: &AgentRequest,
        ok: bool,
        say: String,
        error: Option<String>,
        steps_executed: usize,
        memory_ops: &[MemoryOp],
        today: jiff::civil::Date,
        memory: &MemoryStore,
        audit: &AuditLog,
        emit: &mut dyn FnMut(&AgentEvent),
        secret_refs: &[&str],
    ) -> FinalResult {
        emit(&AgentEvent::Status {
            phase: "saving_memory".to_string(),
        });

        let filtered_ops: Vec<MemoryOp> = memory_ops
            .iter()
            .filter(|op| {
                !(matches!(op.op, MemoryOpKind::Add | MemoryOpKind::Replace)
                    && (contains_registered_secret(&op.section, secret_refs)
                        || contains_registered_secret(&op.text, secret_refs)))
            })
            .cloned()
            .collect();
        if !filtered_ops.is_empty() {
            let _ = memory.apply_ops(&filtered_ops, today, Some(audit));
        }
        let redacted_user = redact_secrets(&req.transcript, secret_refs);
        let redacted_say = redact_secrets(&say, secret_refs);
        let _ = memory.append_recent(&redacted_user, &redacted_say, today);

        let redacted_error = error.map(|e| redact_secrets(&e, secret_refs));
        emit(&AgentEvent::Final {
            ok,
            say: redacted_say.clone(),
            error: redacted_error.clone(),
        });

        FinalResult {
            ok,
            say: redacted_say,
            error: redacted_error,
            steps_executed,
        }
    }
}

fn parse_and_validate_turn(
    raw: &str,
    turn_validator: &Validator,
    registry: &ToolRegistry,
) -> Result<ModelTurn, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|err| format!("invalid JSON response: {err}"))?;

    let envelope_errors: Vec<String> = turn_validator
        .iter_errors(&value)
        .map(|err| err.to_string())
        .collect();
    if !envelope_errors.is_empty() {
        return Err(format!(
            "turn schema validation failed: {}",
            envelope_errors.join("; ")
        ));
    }

    let turn: ModelTurn =
        serde_json::from_value(value).map_err(|err| format!("invalid turn structure: {err}"))?;

    match turn.kind {
        TurnKind::Call => {
            if turn.tool.is_empty() {
                return Err("kind='call' requires a non-empty tool name".to_string());
            }
            registry.validate_args(&turn.tool, &turn.args)?;
        }
        TurnKind::Done => {
            if !turn.tool.is_empty() {
                return Err("kind='done' requires tool=''".to_string());
            }
        }
    }

    Ok(turn)
}

fn build_system_prompt(
    language: Language,
    now: &Zoned,
    os_name: &str,
    apps: &[InstalledApp],
    memory_ctx: &str,
    prev_exchange: Option<&PrevExchange>,
    registry: &ToolRegistry,
) -> String {
    let apps_list = if apps.is_empty() {
        match language {
            Language::En => "(none discovered)".to_string(),
            Language::Es => "(ninguna detectada)".to_string(),
        }
    } else {
        apps.iter()
            .take(MAX_APPS_IN_PROMPT)
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut prompt = match language {
        Language::En => format!(
            "You are Emi, a helpful, concise desktop voice assistant.\n\
             Always reply in English using the required JSON schema.\n\
             Current local date/time: {now}\n\
             OS: {os_name}\n\
             Active language: en\n\
             Discovered apps: {apps_list}\n\
             Rules: set kind=\"call\" with a tool name and valid args to run a tool; set kind=\"done\" with tool=\"\" and a short spoken reply in say when finished. Never invent tool results.\n"
        ),
        Language::Es => format!(
            "Eres Emi, una asistente de voz de escritorio útil y concisa.\n\
             Responde siempre en español usando el esquema JSON requerido.\n\
             Fecha y hora local actual: {now}\n\
             Sistema operativo: {os_name}\n\
             Idioma activo: es\n\
             Aplicaciones detectadas: {apps_list}\n\
             Reglas: usa kind=\"call\" con una herramienta y args válidos para ejecutarla; usa kind=\"done\" con tool=\"\" y una respuesta breve hablada en say al terminar. Nunca inventes resultados de herramientas.\n"
        ),
    };

    if !memory_ctx.trim().is_empty() {
        match language {
            Language::En => prompt.push_str("\n## Memory\n"),
            Language::Es => prompt.push_str("\n## Memoria\n"),
        }
        prompt.push_str(memory_ctx);
        if !memory_ctx.ends_with('\n') {
            prompt.push('\n');
        }
    }

    if let Some(prev) = prev_exchange {
        match language {
            Language::En => prompt.push_str(&format!(
                "\n## Previous exchange\nUser: {}\nEmi: {}\n",
                prev.user, prev.assistant
            )),
            Language::Es => prompt.push_str(&format!(
                "\n## Intercambio anterior\nUsuario: {}\nEmi: {}\n",
                prev.user, prev.assistant
            )),
        }
    }

    match language {
        Language::En => prompt.push_str("\n## Available tools\n"),
        Language::Es => prompt.push_str("\n## Herramientas disponibles\n"),
    }
    prompt.push_str(&registry.catalog_text());
    prompt
}

fn contains_registered_secret(text: &str, secrets: &[&str]) -> bool {
    secrets.iter().any(|s| s.len() >= 4 && text.contains(s))
}

fn redact_json(value: &Value, secrets: &[&str]) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_json(v, secrets)).collect())
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(redact_secrets(k, secrets), redact_json(v, secrets));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn localized_confirm_summary(language: Language, tool: &str, args: &Value) -> String {
    match (language, tool) {
        (Language::En, "move_to_trash") => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("item");
            format!("Move {path} to trash?")
        }
        (Language::Es, "move_to_trash") => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("elemento");
            format!("¿Mover {path} a la papelera?")
        }
        (Language::En, "rename_path") => {
            let from = args.get("from").and_then(Value::as_str).unwrap_or("?");
            let to = args.get("to").and_then(Value::as_str).unwrap_or("?");
            format!("Rename {from} to {to}?")
        }
        (Language::Es, "rename_path") => {
            let from = args.get("from").and_then(Value::as_str).unwrap_or("?");
            let to = args.get("to").and_then(Value::as_str).unwrap_or("?");
            format!("¿Renombrar {from} a {to}?")
        }
        (Language::En, "close_app") => {
            let name = args.get("name").and_then(Value::as_str).unwrap_or("app");
            format!("Force close {name}?")
        }
        (Language::Es, "close_app") => {
            let name = args.get("name").and_then(Value::as_str).unwrap_or("app");
            format!("¿Forzar el cierre de {name}?")
        }
        (Language::En, _) => format!("Allow running {tool} with {args}?"),
        (Language::Es, _) => format!("¿Permitir ejecutar {tool} con {args}?"),
    }
}

fn localized_denied(language: Language) -> String {
    match language {
        Language::En => "Action cancelled by user.".to_string(),
        Language::Es => "Acción cancelada por el usuario.".to_string(),
    }
}

fn localized_default_done(language: Language) -> String {
    match language {
        Language::En => "Done.".to_string(),
        Language::Es => "Listo.".to_string(),
    }
}

fn localized_repair_exhausted(language: Language) -> String {
    match language {
        Language::En => "I couldn't form a valid action after several tries.".to_string(),
        Language::Es => "No pude generar una acción válida después de varios intentos.".to_string(),
    }
}

fn localized_step_limit(language: Language, max_steps: usize) -> String {
    match language {
        Language::En => {
            format!("I stopped after {max_steps} steps without finishing the request.")
        }
        Language::Es => {
            format!("Me detuve después de {max_steps} pasos sin completar la solicitud.")
        }
    }
}

fn localized_model_error(language: Language) -> String {
    match language {
        Language::En => {
            "I ran into an error while thinking and couldn't complete that.".to_string()
        }
        Language::Es => {
            "Ocurrió un error al procesar la solicitud y no pude completarla.".to_string()
        }
    }
}
