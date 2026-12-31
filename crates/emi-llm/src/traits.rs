//! Shared HTTP transport and model trait re-exports for `emi-llm`.

pub use emi_core::{ModelError, TurnModel};

/// Outbound HTTP POST request built by [`crate::HttpLlmProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub timeout_secs: u64,
}

/// Raw HTTP response returned by an [`HttpTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Mockable synchronous HTTP POST hook mirroring Agemir's `ProviderTransportFn`.
pub trait HttpTransport: Send + Sync {
    fn post(&self, req: &HttpRequest) -> Result<HttpResponse, ModelError>;
}
