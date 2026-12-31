//! Secret redaction helper for logs, errors, and audit records.

const MIN_SECRET_LEN: usize = 4;
const REDACTED: &str = "[REDACTED]";

/// Replaces every occurrence of any secret with byte length >= 4 with `[REDACTED]`.
/// Secrets are applied longest-first to avoid leaving partial suffixes behind.
pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut candidates: Vec<&str> = secrets
        .iter()
        .copied()
        .filter(|s| s.len() >= MIN_SECRET_LEN)
        .collect();

    if candidates.is_empty() {
        return text.to_string();
    }

    candidates.sort_by_key(|s| std::cmp::Reverse(s.len()));
    candidates.dedup();

    let mut out = text.to_string();
    for secret in candidates {
        if out.contains(secret) {
            out = out.replace(secret, REDACTED);
        }
    }
    out
}
