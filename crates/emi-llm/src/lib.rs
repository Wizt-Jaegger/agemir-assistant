//! Unified LLM provider layer (HTTP APIs and CPU-only `llama-cpp-2`) for Agemir Assistant ("Emi").

pub mod http;
#[cfg(feature = "llama")]
pub mod llama;
pub mod mock;
pub mod traits;

pub use http::{
    HttpLlmProvider, ReqwestTransport, DEFAULT_ANTHROPIC_BASE_URL, DEFAULT_GEMINI_BASE_URL,
    DEFAULT_OLLAMA_BASE_URL, DEFAULT_OPENAI_BASE_URL,
};
#[cfg(feature = "llama")]
pub use llama::LlamaProvider;
pub use mock::{MockCall, MockProvider};
pub use traits::{HttpRequest, HttpResponse, HttpTransport, ModelError, TurnModel};
