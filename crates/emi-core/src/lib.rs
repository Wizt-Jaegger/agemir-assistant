//! Core types, configuration, and shared primitives for Agemir Assistant ("Emi").

pub mod audit;
pub mod benchmark;
pub mod config;
pub mod credentials;
pub mod ipc;
pub mod manifest;
pub mod memory;
pub mod redact;

pub use audit::{AuditEntry, AuditLog};
pub use benchmark::{check_post_download_tps, detect_hardware, evaluate_tier, HardwareReport};
pub use config::{
    config_dir, config_path, credentials_path, AllowlistEntry, AppConfig, AsrSize, Language,
    ModelTier, ProviderKind,
};
pub use credentials::{provider_env_var, resolve_api_key, store_api_key};
pub use ipc::{
    AgentEvent, AgentRequest, ConfirmResponse, PrevExchange, ProviderSpec,
    CLOUD_AGENT_TIMEOUT_SECS, CONFIRM_TIMEOUT_SECS, FOLLOWUP_WINDOW_SECS, LOCAL_AGENT_TIMEOUT_SECS,
};
pub use manifest::{
    load_manifest, verify_file_sha256, ManifestError, ModelEntry, ModelKind, ModelManifest,
};
pub use memory::{
    contains_secret, MemoryApplyReport, MemoryFile, MemoryOp, MemoryOpKind, MemoryStore,
    APPS_MAX_BYTES, BULLET_MAX_CHARS, NOTES_MAX_BYTES, PROFILE_MAX_BYTES, RECENT_MAX_BYTES,
    RECENT_MAX_ENTRIES, TOTAL_MEMORY_MAX_BYTES,
};
pub use redact::redact_secrets;

/// Returns the crate version string.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_non_empty() {
        assert!(!version().is_empty());
    }
}
