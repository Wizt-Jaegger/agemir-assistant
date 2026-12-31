//! JSON-Lines IPC protocol shared between the daemon listener and `emi-agent`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{Language, ProviderKind};

/// Timeout in seconds waiting for user confirmation before defaulting to deny.
pub const CONFIRM_TIMEOUT_SECS: u64 = 20;
/// Hard execution timeout in seconds for local LLM requests (`llama.cpp` / Ollama).
pub const LOCAL_AGENT_TIMEOUT_SECS: u64 = 120;
/// Hard execution timeout in seconds for cloud LLM requests.
pub const CLOUD_AGENT_TIMEOUT_SECS: u64 = 60;
/// Follow-up listening window in seconds after Emi finishes speaking.
pub const FOLLOWUP_WINDOW_SECS: u64 = 8;

/// Single prior turn passed only during the follow-up window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrevExchange {
    pub user: String,
    pub assistant: String,
}

/// Provider configuration sent to `emi-agent` (never carries an API key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSpec {
    pub kind: ProviderKind,
    pub model_path: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub n_ctx: u32,
    pub n_gpu_layers: u32,
}

/// First line written from the listener to `emi-agent` `stdin`.
/// Deliberately omits any `api_key` field; `emi-agent` resolves credentials directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "request")]
pub struct AgentRequest {
    pub id: String,
    pub transcript: String,
    pub language: Language,
    pub prev_exchange: Option<PrevExchange>,
    pub provider: ProviderSpec,
}

/// Events streamed as JSONL from `emi-agent` `stdout` back to the listener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Status {
        phase: String,
    },
    ConfirmRequest {
        call_id: String,
        tool: String,
        summary: String,
        args: Value,
        risk: String,
    },
    ToolResult {
        call_id: String,
        tool: String,
        ok: bool,
        summary: String,
    },
    Final {
        ok: bool,
        say: String,
        error: Option<String>,
    },
}

/// Confirmation reply written from the listener to `emi-agent` `stdin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "confirm_response")]
pub struct ConfirmResponse {
    pub call_id: String,
    pub approved: bool,
}
