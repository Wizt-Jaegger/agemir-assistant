//! Unified HTTP LLM provider supporting Ollama, OpenAI-compatible, Gemini Interactions,
//! and Anthropic Messages APIs with strict secret redaction.

use std::sync::Arc;
use std::time::Duration;

use emi_core::{
    redact_secrets, truncate_utf8, ProviderKind, ProviderSpec, CLOUD_AGENT_TIMEOUT_SECS,
    LOCAL_AGENT_TIMEOUT_SECS,
};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};

use crate::traits::{HttpRequest, HttpResponse, HttpTransport, ModelError, TurnModel};

/// Default local Ollama server URL.
pub const DEFAULT_OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";
/// Default OpenAI-compatible API base URL.
pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
/// Default Google Gemini API base URL.
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";
/// Default Anthropic API base URL.
pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

const GEMINI_API_REVISION: &str = "2026-05-20";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 2048;
const MAX_ERROR_BODY_BYTES: usize = 512;

/// Production [`HttpTransport`] backed by `reqwest::blocking` with `rustls`.
pub struct ReqwestTransport {
    client: Client,
}

impl ReqwestTransport {
    /// Builds a reusable blocking HTTP client backed by `rustls`.
    pub fn new() -> Result<Self, ModelError> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| ModelError::new(format!("failed to build HTTP client: {err}")))?;
        Ok(Self { client })
    }
}

impl HttpTransport for ReqwestTransport {
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, ModelError> {
        let mut headers = HeaderMap::new();
        for (name, value) in &req.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|err| ModelError::new(format!("invalid header name '{name}': {err}")))?;
            let header_value = HeaderValue::from_str(value).map_err(|err| {
                ModelError::new(format!("invalid header value for '{name}': {err}"))
            })?;
            headers.insert(header_name, header_value);
        }

        let response = self
            .client
            .post(&req.url)
            .headers(headers)
            .timeout(Duration::from_secs(req.timeout_secs))
            .body(req.body.clone())
            .send()
            .map_err(|err| ModelError::new(format!("HTTP request failed: {err}")))?;

        let status = response.status().as_u16();
        let body = response
            .text()
            .map_err(|err| ModelError::new(format!("failed to read HTTP response body: {err}")))?;

        Ok(HttpResponse { status, body })
    }
}

/// Synchronous HTTP provider implementing [`TurnModel`] for `Ollama`, `OpenAi`, `Gemini`,
/// and `Anthropic`.
pub struct HttpLlmProvider {
    kind: ProviderKind,
    base_url: String,
    model: String,
    n_ctx: u32,
    api_key: Option<String>,
    secrets: Vec<String>,
    transport: Arc<dyn HttpTransport>,
}

impl HttpLlmProvider {
    /// Creates an [`HttpLlmProvider`] using the default `reqwest` + `rustls` transport.
    pub fn new(spec: ProviderSpec, api_key: Option<String>) -> Result<Self, ModelError> {
        let transport = Arc::new(ReqwestTransport::new()?);
        Self::with_transport(spec, api_key, transport)
    }

    /// Creates an [`HttpLlmProvider`] using a caller-supplied [`HttpTransport`].
    pub fn with_transport(
        spec: ProviderSpec,
        api_key: Option<String>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, ModelError> {
        if spec.kind == ProviderKind::Llama {
            return Err(ModelError::new(
                "ProviderKind::Llama is handled by LlamaProvider, not HttpLlmProvider",
            ));
        }

        let model = spec
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| {
                ModelError::new(format!(
                    "missing model name for provider {}",
                    spec.kind.as_str()
                ))
            })?
            .to_string();

        let (base_url, custom_base_url) = normalize_base_url(spec.kind, spec.base_url.as_deref());
        let cleaned_key = api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());

        // Retain any caller-supplied secret for redaction even when it will not be attached.
        let secrets = cleaned_key.iter().cloned().collect::<Vec<_>>();

        // Never attach a cloud API key (e.g. AGEMIR_API_KEY) to loopback Ollama requests.
        let scoped_key = match spec.kind {
            ProviderKind::Ollama => None,
            ProviderKind::OpenAi => {
                if cleaned_key.is_none() && !custom_base_url {
                    return Err(ModelError::new("missing API key for openai provider"));
                }
                cleaned_key
            }
            ProviderKind::Gemini | ProviderKind::Anthropic => {
                if cleaned_key.is_none() {
                    return Err(ModelError::new(format!(
                        "missing API key for {} provider",
                        spec.kind.as_str()
                    )));
                }
                cleaned_key
            }
            ProviderKind::Llama => unreachable!("handled above"),
        };

        Ok(Self {
            kind: spec.kind,
            base_url,
            model,
            n_ctx: spec.n_ctx,
            api_key: scoped_key,
            secrets,
            transport,
        })
    }

    /// Returns the provider backend kind.
    pub fn kind(&self) -> ProviderKind {
        self.kind
    }

    /// Returns the normalized base URL without a trailing slash.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the configured model identifier.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Unloads the active Ollama model (`keep_alive: 0`). No-op for non-Ollama providers.
    pub fn unload_ollama(&self) -> Result<(), ModelError> {
        if self.kind != ProviderKind::Ollama {
            return Ok(());
        }

        let payload = json!({
            "model": self.model,
            "messages": [],
            "stream": false,
            "keep_alive": 0
        });
        let req = HttpRequest {
            url: format!("{}/api/chat", self.base_url),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: self.encode_json(&payload)?,
            timeout_secs: self.timeout_secs(),
        };

        let resp = self.send(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(self.http_status_error("ollama unload", resp.status, &resp.body));
        }
        Ok(())
    }

    fn timeout_secs(&self) -> u64 {
        match self.kind {
            ProviderKind::Ollama | ProviderKind::Llama => LOCAL_AGENT_TIMEOUT_SECS,
            ProviderKind::OpenAi | ProviderKind::Gemini | ProviderKind::Anthropic => {
                CLOUD_AGENT_TIMEOUT_SECS
            }
        }
    }

    fn redact(&self, text: &str) -> String {
        let refs: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
        redact_secrets(text, &refs)
    }

    fn encode_json(&self, value: &Value) -> Result<String, ModelError> {
        serde_json::to_string(value)
            .map_err(|err| ModelError::new(self.redact(&format!("JSON serialize failed: {err}"))))
    }

    fn send(&self, req: &HttpRequest) -> Result<HttpResponse, ModelError> {
        self.transport
            .post(req)
            .map_err(|err| ModelError::new(self.redact(&err.0)))
    }

    fn http_status_error(&self, provider: &str, status: u16, body: &str) -> ModelError {
        // Redact before truncating so a secret crossing the byte limit cannot leak a prefix.
        let redacted = self.redact(body);
        let snippet = truncate_utf8(&redacted, MAX_ERROR_BODY_BYTES);
        ModelError::new(format!("{provider} HTTP {status}: {snippet}"))
    }

    fn complete_ollama(
        &self,
        system: &str,
        user: &str,
        schema: &Value,
    ) -> Result<String, ModelError> {
        let payload = json!({
            "model": self.model,
            "stream": false,
            "think": false,
            "keep_alive": "5m",
            "options": {
                "num_ctx": self.n_ctx,
                "temperature": 0.1
            },
            "format": schema,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user }
            ]
        });

        let req = HttpRequest {
            url: format!("{}/api/chat", self.base_url),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: self.encode_json(&payload)?,
            timeout_secs: self.timeout_secs(),
        };

        let resp = self.send(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(self.http_status_error("ollama", resp.status, &resp.body));
        }

        let value: Value = serde_json::from_str(&resp.body).map_err(|err| {
            ModelError::new(self.redact(&format!("ollama invalid JSON response: {err}")))
        })?;
        value
            .pointer("/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ModelError::new("ollama response missing message.content"))
    }

    fn complete_openai(
        &self,
        system: &str,
        user: &str,
        schema: &Value,
    ) -> Result<String, ModelError> {
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(key) = &self.api_key {
            headers.push(("Authorization".to_string(), format!("Bearer {key}")));
        }

        let mut payload = json!({
            "model": self.model,
            "temperature": 0.1,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user }
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "emi_turn",
                    "strict": true,
                    "schema": schema
                }
            }
        });

        let url = format!("{}/chat/completions", self.base_url);
        let first_req = HttpRequest {
            url: url.clone(),
            headers: headers.clone(),
            body: self.encode_json(&payload)?,
            timeout_secs: self.timeout_secs(),
        };

        let mut resp = self.send(&first_req)?;
        if resp.status == 400 && mentions_schema_format(&resp.body) {
            payload["response_format"] = json!({ "type": "json_object" });
            let retry_req = HttpRequest {
                url,
                headers,
                body: self.encode_json(&payload)?,
                timeout_secs: self.timeout_secs(),
            };
            resp = self.send(&retry_req)?;
        }

        if !(200..300).contains(&resp.status) {
            return Err(self.http_status_error("openai", resp.status, &resp.body));
        }

        let value: Value = serde_json::from_str(&resp.body).map_err(|err| {
            ModelError::new(self.redact(&format!("openai invalid JSON response: {err}")))
        })?;
        value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ModelError::new("openai response missing choices[0].message.content"))
    }

    fn complete_gemini(
        &self,
        system: &str,
        user: &str,
        schema: &Value,
    ) -> Result<String, ModelError> {
        let key = self
            .api_key
            .as_deref()
            .ok_or_else(|| ModelError::new("missing API key for gemini provider"))?;

        // Gemini Interactions intentionally omits temperature, top_p, and top_k.
        let payload = json!({
            "model": self.model,
            "system_instruction": system,
            "input": user,
            "generation_config": {
                "max_output_tokens": DEFAULT_MAX_OUTPUT_TOKENS
            },
            "response_format": {
                "type": "text",
                "mime_type": "application/json",
                "schema": schema
            }
        });

        let req = HttpRequest {
            url: format!("{}/v1beta/interactions", self.base_url),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("x-goog-api-key".to_string(), key.to_string()),
                ("Api-Revision".to_string(), GEMINI_API_REVISION.to_string()),
            ],
            body: self.encode_json(&payload)?,
            timeout_secs: self.timeout_secs(),
        };

        let resp = self.send(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(self.http_status_error("gemini", resp.status, &resp.body));
        }

        let value: Value = serde_json::from_str(&resp.body).map_err(|err| {
            ModelError::new(self.redact(&format!("gemini invalid JSON response: {err}")))
        })?;

        let mut text = String::new();
        if let Some(steps) = value.get("steps").and_then(Value::as_array) {
            for step in steps {
                if step.get("type").and_then(Value::as_str) != Some("model_output") {
                    continue;
                }
                if let Some(content) = step.get("content").and_then(Value::as_array) {
                    for part in content {
                        if part.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                                text.push_str(chunk);
                            }
                        }
                    }
                }
            }
        }

        if text.is_empty() {
            return Err(ModelError::new(
                "gemini response missing model_output text content",
            ));
        }
        Ok(text)
    }

    fn complete_anthropic(
        &self,
        system: &str,
        user: &str,
        schema: &Value,
    ) -> Result<String, ModelError> {
        let key = self
            .api_key
            .as_deref()
            .ok_or_else(|| ModelError::new("missing API key for anthropic provider"))?;

        // Anthropic Messages intentionally omits deprecated temperature and output_format.
        let payload = json!({
            "model": self.model,
            "max_tokens": DEFAULT_MAX_OUTPUT_TOKENS,
            "system": system,
            "messages": [
                { "role": "user", "content": user }
            ],
            "output_config": {
                "format": {
                    "type": "json_schema",
                    "schema": schema
                }
            }
        });

        let req = HttpRequest {
            url: format!("{}/v1/messages", self.base_url),
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("x-api-key".to_string(), key.to_string()),
                (
                    "anthropic-version".to_string(),
                    ANTHROPIC_VERSION.to_string(),
                ),
            ],
            body: self.encode_json(&payload)?,
            timeout_secs: self.timeout_secs(),
        };

        let resp = self.send(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(self.http_status_error("anthropic", resp.status, &resp.body));
        }

        let value: Value = serde_json::from_str(&resp.body).map_err(|err| {
            ModelError::new(self.redact(&format!("anthropic invalid JSON response: {err}")))
        })?;

        let mut text = String::new();
        if let Some(blocks) = value.get("content").and_then(Value::as_array) {
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(chunk) = block.get("text").and_then(Value::as_str) {
                        text.push_str(chunk);
                    }
                }
            }
        }

        if text.is_empty() {
            return Err(ModelError::new("anthropic response missing text content"));
        }
        Ok(text)
    }
}

impl TurnModel for HttpLlmProvider {
    fn complete(&mut self, system: &str, user: &str, schema: &Value) -> Result<String, ModelError> {
        match self.kind {
            ProviderKind::Ollama => self.complete_ollama(system, user, schema),
            ProviderKind::OpenAi => self.complete_openai(system, user, schema),
            ProviderKind::Gemini => self.complete_gemini(system, user, schema),
            ProviderKind::Anthropic => self.complete_anthropic(system, user, schema),
            ProviderKind::Llama => Err(ModelError::new(
                "ProviderKind::Llama is handled by LlamaProvider, not HttpLlmProvider",
            )),
        }
    }
}

fn default_base_url(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Ollama => DEFAULT_OLLAMA_BASE_URL,
        ProviderKind::OpenAi => DEFAULT_OPENAI_BASE_URL,
        ProviderKind::Gemini => DEFAULT_GEMINI_BASE_URL,
        ProviderKind::Anthropic => DEFAULT_ANTHROPIC_BASE_URL,
        ProviderKind::Llama => "",
    }
}

fn normalize_base_url(kind: ProviderKind, raw: Option<&str>) -> (String, bool) {
    let default = default_base_url(kind);
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return (default.to_string(), false);
    }

    let with_scheme = if kind == ProviderKind::Ollama && !trimmed.contains("://") {
        format!("http://{trimmed}")
    } else {
        trimmed.to_string()
    };

    let normalized = with_scheme.trim_end_matches('/').to_string();
    let is_custom = normalized != default;
    (normalized, is_custom)
}

fn mentions_schema_format(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("json_schema") || lower.contains("response_format")
}
