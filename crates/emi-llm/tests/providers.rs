use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use emi_core::{turn_response_schema, ProviderKind, ProviderSpec, TurnModel, TOOL_NAMES};
use emi_llm::{
    HttpLlmProvider, HttpRequest, HttpResponse, HttpTransport, MockProvider, ModelError,
};
use serde_json::{json, Value};

#[derive(Default)]
struct RecordedTransport {
    requests: Mutex<Vec<HttpRequest>>,
    responses: Mutex<VecDeque<Result<HttpResponse, ModelError>>>,
}

impl RecordedTransport {
    fn with_responses(
        responses: impl IntoIterator<Item = Result<HttpResponse, ModelError>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            responses: Mutex::new(responses.into_iter().collect()),
        })
    }

    fn take_requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().drain(..).collect()
    }
}

impl HttpTransport for RecordedTransport {
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, ModelError> {
        self.requests.lock().unwrap().push(req.clone());
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::new("unexpected extra HTTP request")))
    }
}

fn spec(kind: ProviderKind, base_url: Option<&str>, model: &str) -> ProviderSpec {
    ProviderSpec {
        kind,
        model_path: None,
        base_url: base_url.map(str::to_string),
        model: Some(model.to_string()),
        n_ctx: 4096,
        n_gpu_layers: 0,
    }
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[test]
fn test_ollama_contract_and_unload() {
    let schema = turn_response_schema(TOOL_NAMES);
    let reply_json = r#"{"kind":"done","tool":"","args":{},"say":"Hi","memory_ops":[]}"#;
    let transport = RecordedTransport::with_responses([
        Ok(HttpResponse {
            status: 200,
            body: json!({
                "message": { "role": "assistant", "content": reply_json }
            })
            .to_string(),
        }),
        Ok(HttpResponse {
            status: 200,
            body: json!({ "done": true }).to_string(),
        }),
    ]);

    let mut provider = HttpLlmProvider::with_transport(
        spec(ProviderKind::Ollama, Some("127.0.0.1:11434/"), "qwen3:4b"),
        Some("sk-should-never-be-sent-1234".to_string()),
        transport.clone(),
    )
    .expect("ollama provider should construct");

    let out = provider
        .complete("system prompt", "hello", &schema)
        .expect("ollama completion should succeed");
    assert_eq!(out, reply_json);

    provider
        .unload_ollama()
        .expect("ollama unload should succeed");

    let reqs = transport.take_requests();
    assert_eq!(reqs.len(), 2);

    let chat = &reqs[0];
    assert_eq!(chat.url, "http://127.0.0.1:11434/api/chat");
    assert_eq!(header(chat, "authorization"), None);
    assert_eq!(header(chat, "x-api-key"), None);
    assert_eq!(header(chat, "x-goog-api-key"), None);
    let chat_body: Value = serde_json::from_str(&chat.body).unwrap();
    assert_eq!(chat_body["model"], "qwen3:4b");
    assert_eq!(chat_body["stream"], false);
    assert_eq!(chat_body["think"], false);
    assert_eq!(chat_body["format"], schema);
    assert_eq!(chat_body["options"]["num_ctx"], 4096);
    assert_eq!(chat_body["options"]["temperature"], 0.1);
    assert_eq!(chat_body["keep_alive"], "5m");

    let unload = &reqs[1];
    assert_eq!(unload.url, "http://127.0.0.1:11434/api/chat");
    assert_eq!(header(unload, "authorization"), None);
    let unload_body: Value = serde_json::from_str(&unload.body).unwrap();
    assert_eq!(unload_body["model"], "qwen3:4b");
    assert_eq!(unload_body["keep_alive"], 0);
}

#[test]
fn test_openai_contract_and_json_object_fallback() {
    let schema = turn_response_schema(TOOL_NAMES);
    let reply_json = r#"{"kind":"done","tool":"","args":{},"say":"Done","memory_ops":[]}"#;
    let transport = RecordedTransport::with_responses([
        Ok(HttpResponse {
            status: 400,
            body: r#"{"error":{"message":"json_schema response_format is not supported"}}"#
                .to_string(),
        }),
        Ok(HttpResponse {
            status: 200,
            body: json!({
                "choices": [
                    { "message": { "role": "assistant", "content": reply_json } }
                ]
            })
            .to_string(),
        }),
    ]);

    let mut provider = HttpLlmProvider::with_transport(
        spec(ProviderKind::OpenAi, None, "gpt-4o-mini"),
        Some("sk-test-openai-9999".to_string()),
        transport.clone(),
    )
    .expect("openai provider should construct");

    let out = provider
        .complete("sys", "usr", &schema)
        .expect("fallback completion should succeed");
    assert_eq!(out, reply_json);

    let reqs = transport.take_requests();
    assert_eq!(reqs.len(), 2);

    let first = &reqs[0];
    assert_eq!(first.url, "https://api.openai.com/v1/chat/completions");
    assert_eq!(
        header(first, "authorization"),
        Some("Bearer sk-test-openai-9999")
    );
    let first_body: Value = serde_json::from_str(&first.body).unwrap();
    assert_eq!(first_body["response_format"]["type"], "json_schema");
    assert_eq!(first_body["response_format"]["json_schema"]["strict"], true);
    assert_eq!(
        first_body["response_format"]["json_schema"]["name"],
        "emi_turn"
    );
    assert_eq!(
        first_body["response_format"]["json_schema"]["schema"],
        schema
    );

    let second = &reqs[1];
    assert_eq!(second.url, "https://api.openai.com/v1/chat/completions");
    let second_body: Value = serde_json::from_str(&second.body).unwrap();
    assert_eq!(
        second_body["response_format"],
        json!({ "type": "json_object" })
    );
}

#[test]
fn test_openai_single_retry_and_custom_base_url_without_key() {
    let schema = turn_response_schema(TOOL_NAMES);
    let transport = RecordedTransport::with_responses([
        Ok(HttpResponse {
            status: 400,
            body: r#"{"error":{"message":"unsupported response_format"}}"#.to_string(),
        }),
        Ok(HttpResponse {
            status: 400,
            body: r#"{"error":{"message":"still unsupported json_schema"}}"#.to_string(),
        }),
    ]);

    let mut provider = HttpLlmProvider::with_transport(
        spec(
            ProviderKind::OpenAi,
            Some("http://127.0.0.1:8080/v1/"),
            "local-model",
        ),
        None,
        transport.clone(),
    )
    .expect("custom OpenAI-compatible provider without key should construct");

    let err = provider
        .complete("sys", "usr", &schema)
        .expect_err("second HTTP 400 should fail without retrying a third time");
    assert!(err.0.contains("400"));

    let reqs = transport.take_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].url, "http://127.0.0.1:8080/v1/chat/completions");
    assert_eq!(header(&reqs[0], "authorization"), None);
}

#[test]
fn test_gemini_interactions_contract_omits_sampling_params() {
    let schema = turn_response_schema(TOOL_NAMES);
    let transport = RecordedTransport::with_responses([Ok(HttpResponse {
        status: 200,
        body: json!({
            "steps": [
                { "type": "thought", "content": [{ "type": "text", "text": "ignore me" }] },
                {
                    "type": "model_output",
                    "content": [
                        { "type": "text", "text": r#"{"kind":"done","tool":"","args":{},"# },
                        { "type": "image", "data": "..." },
                        { "type": "text", "text": r#""say":"Hello","memory_ops":[]}"# }
                    ]
                }
            ]
        })
        .to_string(),
    })]);

    let mut provider = HttpLlmProvider::with_transport(
        spec(ProviderKind::Gemini, None, "gemini-2.5-flash"),
        Some("AIza-secret-gemini-1234".to_string()),
        transport.clone(),
    )
    .expect("gemini provider should construct");

    let out = provider
        .complete("system text", "user text", &schema)
        .expect("gemini completion should succeed");
    assert_eq!(
        out,
        r#"{"kind":"done","tool":"","args":{},"say":"Hello","memory_ops":[]}"#
    );

    let reqs = transport.take_requests();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!(
        req.url,
        "https://generativelanguage.googleapis.com/v1beta/interactions"
    );
    assert_eq!(
        header(req, "x-goog-api-key"),
        Some("AIza-secret-gemini-1234")
    );
    assert_eq!(header(req, "Api-Revision"), Some("2026-05-20"));
    assert_eq!(header(req, "Content-Type"), Some("application/json"));

    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["model"], "gemini-2.5-flash");
    assert_eq!(body["system_instruction"], "system text");
    assert_eq!(body["input"], "user text");
    assert!(
        body["generation_config"]["max_output_tokens"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(body["response_format"]["type"], "text");
    assert_eq!(body["response_format"]["mime_type"], "application/json");
    assert_eq!(body["response_format"]["schema"], schema);

    for forbidden in ["temperature", "top_p", "top_k"] {
        assert!(
            body.get(forbidden).is_none(),
            "unexpected top-level {forbidden}"
        );
        assert!(
            body["generation_config"].get(forbidden).is_none(),
            "unexpected generation_config.{forbidden}"
        );
    }
}

#[test]
fn test_anthropic_messages_contract_omits_deprecated() {
    let schema = turn_response_schema(TOOL_NAMES);
    let transport = RecordedTransport::with_responses([Ok(HttpResponse {
        status: 200,
        body: json!({
            "content": [
                { "type": "thinking", "thinking": "skip" },
                { "type": "text", "text": r#"{"kind":"done","tool":"","args":{},"# },
                { "type": "text", "text": r#""say":"Listo","memory_ops":[]}"# }
            ]
        })
        .to_string(),
    })]);

    let mut provider = HttpLlmProvider::with_transport(
        spec(ProviderKind::Anthropic, None, "claude-sonnet-4-20250514"),
        Some("sk-ant-secret-5678".to_string()),
        transport.clone(),
    )
    .expect("anthropic provider should construct");

    let out = provider
        .complete("system text", "user text", &schema)
        .expect("anthropic completion should succeed");
    assert_eq!(
        out,
        r#"{"kind":"done","tool":"","args":{},"say":"Listo","memory_ops":[]}"#
    );

    let reqs = transport.take_requests();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!(req.url, "https://api.anthropic.com/v1/messages");
    assert_eq!(header(req, "x-api-key"), Some("sk-ant-secret-5678"));
    assert_eq!(header(req, "anthropic-version"), Some("2023-06-01"));
    assert_eq!(header(req, "Content-Type"), Some("application/json"));

    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["model"], "claude-sonnet-4-20250514");
    assert!(body["max_tokens"].as_u64().unwrap() > 0);
    assert_eq!(body["system"], "system text");
    assert_eq!(
        body["messages"],
        json!([{ "role": "user", "content": "user text" }])
    );
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(body["output_config"]["format"]["schema"], schema);
    assert!(
        body.get("temperature").is_none(),
        "temperature must be absent"
    );
    assert!(
        body.get("output_format").is_none(),
        "output_format must be absent"
    );
}

#[test]
fn test_http_errors_redact_api_key() {
    let schema = turn_response_schema(TOOL_NAMES);
    let cases = [
        (ProviderKind::OpenAi, 429u16, "sk-openai-leak-1234"),
        (ProviderKind::Gemini, 500u16, "AIza-gemini-leak-5678"),
        (ProviderKind::Anthropic, 429u16, "sk-ant-leak-9012"),
    ];

    for (kind, status, secret) in cases {
        let transport = RecordedTransport::with_responses([Ok(HttpResponse {
            status,
            body: format!("rate/server error echoing key={secret}"),
        })]);
        let mut provider = HttpLlmProvider::with_transport(
            spec(kind, None, "test-model"),
            Some(secret.to_string()),
            transport,
        )
        .expect("provider should construct");

        let err = provider
            .complete("sys", "usr", &schema)
            .expect_err("non-2xx response must error");
        assert!(
            err.0.contains("[REDACTED]"),
            "expected [REDACTED] in error for {kind:?}: {}",
            err.0
        );
        assert!(
            !err.0.contains(secret),
            "raw secret leaked in error for {kind:?}: {}",
            err.0
        );
    }

    let secret = "sk-transport-leak-4321";
    let transport = RecordedTransport::with_responses([Err(ModelError::new(format!(
        "request failed with Authorization: Bearer {secret}"
    )))]);
    let mut provider = HttpLlmProvider::with_transport(
        spec(ProviderKind::OpenAi, None, "test-model"),
        Some(secret.to_string()),
        transport,
    )
    .expect("provider should construct");
    let err = provider
        .complete("sys", "usr", &schema)
        .expect_err("transport error must propagate redacted");
    assert!(err.0.contains("[REDACTED]"));
    assert!(!err.0.contains(secret));
}

#[test]
fn test_mock_provider_scripts_and_captures() {
    let schema = turn_response_schema(TOOL_NAMES);
    let mut mock = MockProvider::new([
        r#"{"kind":"done","tool":"","args":{},"say":"ok","memory_ops":[]}"#.to_string(),
    ]);
    let reply = mock.complete("sys-a", "usr-a", &schema).unwrap();
    assert!(reply.contains("\"say\":\"ok\""));
    assert_eq!(mock.calls().len(), 1);
    assert_eq!(mock.calls()[0].system, "sys-a");
    assert_eq!(mock.calls()[0].user, "usr-a");
    assert_eq!(mock.calls()[0].schema, schema);
    assert!(mock.complete("sys-b", "usr-b", &schema).is_err());
}

#[cfg(feature = "llama")]
#[test]
fn test_llama_turn_schema_compiles_to_gbnf() {
    let schema = turn_response_schema(TOOL_NAMES);
    let schema_json = serde_json::to_string(&schema).unwrap();
    let gbnf = emi_llm::LlamaProvider::compile_grammar(&schema_json)
        .expect("turn response schema should compile to GBNF");
    assert!(
        gbnf.contains("root ::="),
        "expected GBNF root rule, got:\n{gbnf}"
    );
}
