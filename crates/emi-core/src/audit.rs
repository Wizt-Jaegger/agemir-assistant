//! Append-only, secret-redacted JSONL audit log (`audit.jsonl`).

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::redact::redact_secrets;

/// Single tool-execution or system event recorded in `audit.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts: String,
    pub request_id: String,
    pub tool: String,
    pub args: Value,
    pub risk: String,
    pub confirmed: bool,
    pub ok: bool,
    pub status: String,
    pub duration_ms: u64,
}

/// Append-only JSONL writer and tail reader for `audit.jsonl`.
#[derive(Debug, Clone)]
pub struct AuditLog {
    path: PathBuf,
}

impl AuditLog {
    /// Creates an audit log handle targeting `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the filesystem path of the underlying JSONL file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Redacts all supplied secrets across `entry` and appends it as a single JSON line.
    pub fn append(&self, entry: &AuditEntry, secrets: &[&str]) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let redacted = AuditEntry {
            ts: redact_secrets(&entry.ts, secrets),
            request_id: redact_secrets(&entry.request_id, secrets),
            tool: redact_secrets(&entry.tool, secrets),
            args: redact_value(&entry.args, secrets),
            risk: redact_secrets(&entry.risk, secrets),
            confirmed: entry.confirmed,
            ok: entry.ok,
            status: redact_secrets(&entry.status, secrets),
            duration_ms: entry.duration_ms,
        };

        let line = serde_json::to_string(&redacted)
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;

        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = options.open(&self.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        writeln!(file, "{line}")?;
        file.flush()
    }

    /// Reads up to the most recent `limit` entries in chronological (oldest-to-newest) order.
    pub fn read_recent(&self, limit: usize) -> io::Result<Vec<AuditEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let contents = match fs::read_to_string(&self.path) {
            Ok(data) => data,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };

        let mut entries = Vec::new();
        for (line_no, line) in contents.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let entry: AuditEntry = serde_json::from_str(trimmed).map_err(|err| {
                io::Error::new(
                    ErrorKind::InvalidData,
                    format!("invalid audit.jsonl entry on line {}: {err}", line_no + 1),
                )
            })?;
            entries.push(entry);
        }

        if entries.len() > limit {
            entries.drain(..entries.len() - limit);
        }
        Ok(entries)
    }
}

fn redact_value(value: &Value, secrets: &[&str]) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_value(v, secrets)).collect())
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(redact_secrets(k, secrets), redact_value(v, secrets));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}
