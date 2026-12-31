//! Credential resolution and POSIX `0600` atomic `credentials.toml` storage.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use crate::config::{atomic_write, ProviderKind};

const SHARED_API_KEY_ENV: &str = "AGEMIR_API_KEY";

/// Returns the provider-specific environment variable name, if any.
pub fn provider_env_var(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::OpenAi => Some("OPENAI_API_KEY"),
        ProviderKind::Gemini => Some("GEMINI_API_KEY"),
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Llama | ProviderKind::Ollama => None,
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    let val = std::env::var(name).ok()?;
    let trimmed = val.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn load_creds_map(creds_path: &Path) -> io::Result<BTreeMap<String, String>> {
    match fs::read_to_string(creds_path) {
        Ok(contents) => toml::from_str(&contents).map_err(|_| {
            io::Error::new(
                ErrorKind::InvalidData,
                "invalid TOML syntax in credentials.toml",
            )
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err),
    }
}

/// Resolves an API key using precedence:
/// provider env var (`OPENAI_API_KEY` / `GEMINI_API_KEY` / `ANTHROPIC_API_KEY`)
/// -> `AGEMIR_API_KEY` -> `credentials.toml`.
pub fn resolve_api_key(kind: ProviderKind, creds_path: &Path) -> Option<String> {
    if let Some(var_name) = provider_env_var(kind) {
        if let Some(val) = non_empty_env(var_name) {
            return Some(val);
        }
    }

    if let Some(val) = non_empty_env(SHARED_API_KEY_ENV) {
        return Some(val);
    }

    let map = load_creds_map(creds_path).ok()?;
    let stored = map.get(kind.as_str())?;
    let trimmed = stored.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Atomically stores `key` for `kind` in `creds_path` with POSIX mode `0600`.
/// Passing an empty (or whitespace-only) `key` removes the entry for `kind`.
pub fn store_api_key(kind: ProviderKind, key: &str, creds_path: &Path) -> io::Result<()> {
    let mut map = load_creds_map(creds_path)?;
    let trimmed = key.trim();
    if trimmed.is_empty() {
        map.remove(kind.as_str());
    } else {
        map.insert(kind.as_str().to_string(), trimmed.to_string());
    }

    let encoded =
        toml::to_string_pretty(&map).map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
    atomic_write(creds_path, encoded.as_bytes(), true)
}
