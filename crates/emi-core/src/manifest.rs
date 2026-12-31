//! Model download manifest parsing, validation, and streaming SHA256 verification.

use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::ModelTier;

const SHA256_HEX_LEN: usize = 64;
const HASH_BUFFER_BYTES: usize = 64 * 1024;

/// Category of downloadable model asset in `models.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Vad,
    Asr,
    Tts,
    Llm,
}

/// Single pinned model artifact entry in `models.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub kind: ModelKind,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub license: String,
    pub tier: Option<ModelTier>,
}

/// Parsed and validated model manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub models: Vec<ModelEntry>,
}

impl ModelManifest {
    /// Looks up a model entry by exact `id`.
    pub fn find(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|entry| entry.id == id)
    }
}

/// Errors produced when parsing a manifest or verifying a downloaded file.
#[derive(Debug)]
pub enum ManifestError {
    Parse(String),
    EmptyField { id: String, field: &'static str },
    DuplicateId(String),
    InvalidUrl { id: String, url: String },
    InvalidSha256 { id: String, sha256: String },
    InvalidSize { id: String, size_bytes: u64 },
    Sha256Mismatch { expected: String, actual: String },
    Io(io::Error),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "manifest parse error: {msg}"),
            Self::EmptyField { id, field } => {
                write!(
                    f,
                    "manifest entry '{id}' has empty required field '{field}'"
                )
            }
            Self::DuplicateId(id) => write!(f, "duplicate manifest model id '{id}'"),
            Self::InvalidUrl { id, url } => {
                write!(
                    f,
                    "manifest entry '{id}' must use an https:// URL, got '{url}'"
                )
            }
            Self::InvalidSha256 { id, sha256 } => {
                write!(
                    f,
                    "manifest entry '{id}' has invalid SHA256 digest '{sha256}' (expected 64 hex chars)"
                )
            }
            Self::InvalidSize { id, size_bytes } => {
                write!(
                    f,
                    "manifest entry '{id}' has invalid size_bytes {size_bytes}"
                )
            }
            Self::Sha256Mismatch { expected, actual } => {
                write!(f, "SHA256 mismatch: expected {expected}, got {actual}")
            }
            Self::Io(err) => write!(f, "I/O error verifying model file: {err}"),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for ManifestError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_https_url(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
}

/// Parses and validates a `models.toml` document.
pub fn load_manifest(toml_str: &str) -> Result<ModelManifest, ManifestError> {
    let manifest: ModelManifest =
        toml::from_str(toml_str).map_err(|err| ManifestError::Parse(err.to_string()))?;

    let mut seen_ids = HashSet::with_capacity(manifest.models.len());
    for entry in &manifest.models {
        if entry.id.trim().is_empty() {
            return Err(ManifestError::EmptyField {
                id: entry.id.clone(),
                field: "id",
            });
        }
        if !seen_ids.insert(entry.id.as_str()) {
            return Err(ManifestError::DuplicateId(entry.id.clone()));
        }
        if !is_valid_https_url(&entry.url) {
            return Err(ManifestError::InvalidUrl {
                id: entry.id.clone(),
                url: entry.url.clone(),
            });
        }
        if !is_valid_sha256_hex(&entry.sha256) {
            return Err(ManifestError::InvalidSha256 {
                id: entry.id.clone(),
                sha256: entry.sha256.clone(),
            });
        }
        if entry.size_bytes == 0 {
            return Err(ManifestError::InvalidSize {
                id: entry.id.clone(),
                size_bytes: entry.size_bytes,
            });
        }
        if entry.license.trim().is_empty() {
            return Err(ManifestError::EmptyField {
                id: entry.id.clone(),
                field: "license",
            });
        }
    }

    Ok(manifest)
}

/// Streams `path` through SHA256 and verifies it matches `expected_hex` (case-insensitive).
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), ManifestError> {
    if !is_valid_sha256_hex(expected_hex) {
        return Err(ManifestError::InvalidSha256 {
            id: path.display().to_string(),
            sha256: expected_hex.to_string(),
        });
    }

    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUFFER_BYTES];

    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    let actual = hex::encode(hasher.finalize());
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(ManifestError::Sha256Mismatch {
            expected: expected_hex.to_ascii_lowercase(),
            actual,
        })
    }
}
