//! Human-editable Markdown memory store with deterministic updates, secret filtering,
//! overflow pruning, and FIFO recent exchange logging.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use jiff::civil::Date;
use jiff::Timestamp;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::audit::{AuditEntry, AuditLog};
use crate::config::atomic_write;

/// Maximum persisted and prompt-injected size of `profile.md` in bytes.
pub const PROFILE_MAX_BYTES: usize = 2048;
/// Maximum persisted and prompt-injected size of `apps.md` in bytes.
pub const APPS_MAX_BYTES: usize = 2048;
/// Maximum persisted and prompt-injected size of `notes.md` in bytes.
pub const NOTES_MAX_BYTES: usize = 3072;
/// Maximum persisted and prompt-injected size of `recent.md` in bytes.
pub const RECENT_MAX_BYTES: usize = 1024;
/// Maximum combined size of all memory files injected into the prompt.
pub const TOTAL_MEMORY_MAX_BYTES: usize = 8192;
/// Maximum character count of a single bullet's content (excluding the leading `"- "`).
pub const BULLET_MAX_CHARS: usize = 200;
/// Maximum number of FIFO entries retained in `recent.md`.
pub const RECENT_MAX_ENTRIES: usize = 10;

const RECENT_FILENAME: &str = "recent.md";
const DEFAULT_SECTION: &str = "General";
const REDACTED_MARKER: &str = "[REDACTED]";

/// Writable Markdown memory files managed via model-proposed [`MemoryOp`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryFile {
    Profile,
    Apps,
    Notes,
}

impl MemoryFile {
    /// Returns the basename under the memory directory.
    pub fn filename(self) -> &'static str {
        match self {
            Self::Profile => "profile.md",
            Self::Apps => "apps.md",
            Self::Notes => "notes.md",
        }
    }

    /// Returns the maximum allowed file size in bytes.
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Profile => PROFILE_MAX_BYTES,
            Self::Apps => APPS_MAX_BYTES,
            Self::Notes => NOTES_MAX_BYTES,
        }
    }
}

/// Deterministic mutation kind for a [`MemoryOp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryOpKind {
    Add,
    Replace,
    Remove,
}

/// Structured memory update proposed by the agent and executed deterministically by Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryOp {
    pub op: MemoryOpKind,
    pub file: MemoryFile,
    pub section: String,
    pub text: String,
    #[serde(rename = "match")]
    pub match_text: String,
}

/// Summary counters returned by [`MemoryStore::apply_ops`].
/// Never contains rejected secret content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryApplyReport {
    pub added: usize,
    pub replaced: usize,
    pub removed: usize,
    pub skipped_duplicates: usize,
    pub rejected_secrets: usize,
    pub pruned: usize,
}

/// Directory-backed Markdown memory store (`profile.md`, `apps.md`, `notes.md`, `recent.md`).
#[derive(Debug, Clone)]
pub struct MemoryStore {
    root: PathBuf,
}

impl MemoryStore {
    /// Creates a store rooted at `root` (typically `<config>/memory`).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the memory directory root path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Loads `profile.md`, `apps.md`, `notes.md`, and `recent.md`, clamping each file to its
    /// individual cap and the combined output to [`TOTAL_MEMORY_MAX_BYTES`].
    pub fn load_prompt_context(&self) -> io::Result<String> {
        let sources = [
            (MemoryFile::Profile.filename(), PROFILE_MAX_BYTES),
            (MemoryFile::Apps.filename(), APPS_MAX_BYTES),
            (MemoryFile::Notes.filename(), NOTES_MAX_BYTES),
            (RECENT_FILENAME, RECENT_MAX_BYTES),
        ];

        let mut combined = String::new();
        for (name, max_bytes) in sources {
            let content = match fs::read_to_string(self.root.join(name)) {
                Ok(data) => data,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            };
            if content.trim().is_empty() {
                continue;
            }
            let clamped = truncate_bytes(&content, max_bytes);
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(clamped);
        }

        if combined.len() > TOTAL_MEMORY_MAX_BYTES {
            let cut = truncate_bytes(&combined, TOTAL_MEMORY_MAX_BYTES).len();
            combined.truncate(cut);
        }
        Ok(combined)
    }

    /// Applies `ops` deterministically across `profile.md`, `apps.md`, and `notes.md`.
    /// Rejects secret-bearing writes, deduplicates bullets, truncates bullets to
    /// [`BULLET_MAX_CHARS`], prunes oldest bullets on per-file overflow, and logs any prune
    /// event to `audit` when supplied.
    pub fn apply_ops(
        &self,
        ops: &[MemoryOp],
        today: Date,
        audit: Option<&AuditLog>,
    ) -> io::Result<MemoryApplyReport> {
        let mut report = MemoryApplyReport::default();

        for file in [MemoryFile::Profile, MemoryFile::Apps, MemoryFile::Notes] {
            let file_ops: Vec<&MemoryOp> = ops.iter().filter(|op| op.file == file).collect();
            if file_ops.is_empty() {
                continue;
            }

            let path = self.root.join(file.filename());
            let initial = match fs::read_to_string(&path) {
                Ok(data) => data,
                Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err),
            };

            let mut items = parse_markdown(&initial);
            let mut modified = false;

            for op in file_ops {
                if matches!(op.op, MemoryOpKind::Add | MemoryOpKind::Replace)
                    && (contains_secret(&op.text)
                        || contains_secret(&collapse_whitespace(&op.text))
                        || contains_secret(&op.section)
                        || contains_secret(&collapse_whitespace(&op.section)))
                {
                    report.rejected_secrets += 1;
                    continue;
                }

                match op.op {
                    MemoryOpKind::Add => {
                        match apply_add(&mut items, &op.section, &op.text, today) {
                            AddOutcome::Added => {
                                report.added += 1;
                                modified = true;
                            }
                            AddOutcome::Duplicate => report.skipped_duplicates += 1,
                            AddOutcome::Empty => {}
                        }
                    }
                    MemoryOpKind::Replace => {
                        match apply_replace(
                            &mut items,
                            &op.section,
                            &op.match_text,
                            &op.text,
                            today,
                        ) {
                            ReplaceOutcome::Replaced => {
                                report.replaced += 1;
                                modified = true;
                            }
                            ReplaceOutcome::Duplicate => report.skipped_duplicates += 1,
                            ReplaceOutcome::Skipped => {}
                        }
                    }
                    MemoryOpKind::Remove => {
                        if apply_remove(&mut items, &op.section, &op.match_text) {
                            report.removed += 1;
                            modified = true;
                        }
                    }
                }
            }

            if !modified {
                continue;
            }

            let pruned_count = prune_to_budget(&mut items, file.max_bytes());
            let rendered = render_items(&items);
            atomic_write(&path, rendered.as_bytes(), true)?;

            if pruned_count > 0 {
                report.pruned += pruned_count;
                if let Some(log) = audit {
                    let entry = AuditEntry {
                        ts: Timestamp::now().to_string(),
                        request_id: format!("memory-prune-{}", Uuid::new_v4()),
                        tool: "memory_prune".to_string(),
                        args: json!({
                            "file": file.filename(),
                            "pruned_count": pruned_count,
                            "max_bytes": file.max_bytes(),
                            "resulting_bytes": rendered.len(),
                        }),
                        risk: "safe".to_string(),
                        confirmed: false,
                        ok: true,
                        status: format!(
                            "pruned {pruned_count} oldest bullets from {}",
                            file.filename()
                        ),
                        duration_ms: 0,
                    };
                    log.append(&entry, &[])?;
                }
            }
        }

        Ok(report)
    }

    /// Appends one deterministic single-line exchange to `recent.md`, keeping at most
    /// [`RECENT_MAX_ENTRIES`] entries and at most [`RECENT_MAX_BYTES`] bytes (FIFO).
    pub fn append_recent(&self, user: &str, assistant: &str, today: Date) -> io::Result<()> {
        let path = self.root.join(RECENT_FILENAME);
        let existing = match fs::read_to_string(&path) {
            Ok(data) => data,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err),
        };

        let mut entries: Vec<String> = existing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        let user_clean = sanitize_recent_field(user);
        let assistant_clean = sanitize_recent_field(assistant);
        let line = format!("- [{today}] User: {user_clean} | Emi: {assistant_clean}");
        entries.push(line);

        while entries.len() > RECENT_MAX_ENTRIES {
            entries.remove(0);
        }

        let max_single_bytes = RECENT_MAX_BYTES.saturating_sub(1);
        while render_lines(&entries).len() > RECENT_MAX_BYTES {
            if entries.len() > 1 {
                entries.remove(0);
            } else {
                let truncated = truncate_bytes(&entries[0], max_single_bytes).to_string();
                entries[0] = truncated;
                break;
            }
        }

        let rendered = render_lines(&entries);
        atomic_write(&path, rendered.as_bytes(), true)
    }
}

struct SecretMatchers {
    api_key: Regex,
    bearer: Regex,
    kv_secret: Regex,
    pem_key: Regex,
    card_candidate: Regex,
}

fn secret_matchers() -> &'static SecretMatchers {
    static MATCHERS: OnceLock<SecretMatchers> = OnceLock::new();
    MATCHERS.get_or_init(|| SecretMatchers {
        api_key: Regex::new(
            r"(?i)(?:^|[^A-Za-z0-9])(?:sk-[0-9A-Za-z_.-]{4,}|AIza[0-9A-Za-z_.-]{4,}|ghp_[0-9A-Za-z_.-]{4,}|xoxb-[0-9A-Za-z_.-]{4,})",
        )
        .expect("valid api_key regex"),
        bearer: Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{4,}")
            .expect("valid bearer regex"),
        kv_secret: Regex::new(r"(?i)(?:^|[^A-Za-z0-9])(?:password|token)\s*[:=]\s*\S+")
            .expect("valid kv_secret regex"),
        pem_key: Regex::new(r"(?i)-----BEGIN\s+[A-Z0-9 ]*PRIVATE KEY-----")
            .expect("valid pem_key regex"),
        card_candidate: Regex::new(r"\b\d(?:[\s-]?\d){12,18}\b")
            .expect("valid card_candidate regex"),
    })
}

/// Returns `true` if `text` contains a probable API key, bearer token, inline password/token
/// assignment, PEM private key header, or a 13–19 digit Luhn-valid payment card number.
pub fn contains_secret(text: &str) -> bool {
    let m = secret_matchers();
    if m.api_key.is_match(text)
        || m.bearer.is_match(text)
        || m.kv_secret.is_match(text)
        || m.pem_key.is_match(text)
    {
        return true;
    }

    for mat in m.card_candidate.find_iter(text) {
        let digits: Vec<u8> = mat
            .as_str()
            .bytes()
            .filter(u8::is_ascii_digit)
            .map(|b| b - b'0')
            .collect();
        if luhn_is_valid(&digits) {
            return true;
        }
    }

    false
}

fn luhn_is_valid(digits: &[u8]) -> bool {
    if !(13..=19).contains(&digits.len()) || digits.iter().all(|&d| d == 0) {
        return false;
    }
    let mut sum = 0u32;
    for (idx, &d) in digits.iter().rev().enumerate() {
        let val = if idx % 2 == 1 {
            let doubled = d * 2;
            if doubled > 9 {
                doubled - 9
            } else {
                doubled
            }
        } else {
            d
        };
        sum += u32::from(val);
    }
    sum.is_multiple_of(10)
}

#[derive(Debug, Clone)]
enum DocItem {
    Heading {
        section: String,
        raw: String,
    },
    Bullet {
        section: String,
        body: String,
        date: Option<Date>,
        raw: String,
    },
    Other(String),
}

enum AddOutcome {
    Added,
    Duplicate,
    Empty,
}

enum ReplaceOutcome {
    Replaced,
    Duplicate,
    Skipped,
}

fn parse_markdown(content: &str) -> Vec<DocItem> {
    let mut items = Vec::new();
    let mut current_section = String::new();
    let mut in_html_comment = false;

    for line in content.lines() {
        if in_html_comment {
            items.push(DocItem::Other(line.to_string()));
            in_html_comment = update_comment_state(line, true);
            continue;
        }

        let trimmed = line.trim();
        if trimmed.starts_with("<!--") {
            items.push(DocItem::Other(line.to_string()));
            in_html_comment = update_comment_state(trimmed, false);
            continue;
        }

        if let Some(rest) = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("##\t"))
        {
            let section = collapse_whitespace(rest);
            current_section = section.clone();
            items.push(DocItem::Heading {
                section,
                raw: line.to_string(),
            });
            continue;
        }

        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let (body, date) = split_trailing_date(rest);
            items.push(DocItem::Bullet {
                section: current_section.clone(),
                body: body.to_string(),
                date,
                raw: line.to_string(),
            });
            continue;
        }

        items.push(DocItem::Other(line.to_string()));
    }

    items
}

fn update_comment_state(mut slice: &str, mut in_comment: bool) -> bool {
    loop {
        if in_comment {
            match slice.find("-->") {
                Some(idx) => {
                    in_comment = false;
                    slice = &slice[idx + 3..];
                }
                None => return true,
            }
        } else {
            match slice.find("<!--") {
                Some(idx) => {
                    in_comment = true;
                    slice = &slice[idx + 4..];
                }
                None => return false,
            }
        }
    }
}

fn apply_add(
    items: &mut Vec<DocItem>,
    raw_section: &str,
    raw_text: &str,
    today: Date,
) -> AddOutcome {
    let Some((body, date, raw)) = format_bullet(raw_text, today) else {
        return AddOutcome::Empty;
    };
    let needle = normalize_key(&body);
    let already_exists = items.iter().any(|item| match item {
        DocItem::Bullet { body, .. } => normalize_key(body) == needle,
        _ => false,
    });
    if already_exists {
        return AddOutcome::Duplicate;
    }

    let section = normalize_section(raw_section);
    let section_key = normalize_key(&section);

    let heading_idx = items.iter().rposition(|item| match item {
        DocItem::Heading { section: s, .. } => normalize_key(s) == section_key,
        _ => false,
    });

    if let Some(h_idx) = heading_idx {
        let mut insert_at = items.len();
        for (idx, item) in items.iter().enumerate().skip(h_idx + 1) {
            if matches!(item, DocItem::Heading { .. }) {
                insert_at = idx;
                break;
            }
        }
        while insert_at > h_idx + 1 {
            match &items[insert_at - 1] {
                DocItem::Other(s) if s.trim().is_empty() => insert_at -= 1,
                _ => break,
            }
        }
        let target_section = match &items[h_idx] {
            DocItem::Heading { section: s, .. } => s.clone(),
            _ => section,
        };
        items.insert(
            insert_at,
            DocItem::Bullet {
                section: target_section,
                body,
                date: Some(date),
                raw,
            },
        );
    } else {
        if !items.is_empty()
            && !matches!(items.last(), Some(DocItem::Other(s)) if s.trim().is_empty())
        {
            items.push(DocItem::Other(String::new()));
        }
        items.push(DocItem::Heading {
            section: section.clone(),
            raw: format!("## {section}"),
        });
        items.push(DocItem::Bullet {
            section,
            body,
            date: Some(date),
            raw,
        });
    }

    AddOutcome::Added
}

fn apply_replace(
    items: &mut [DocItem],
    raw_section: &str,
    match_text: &str,
    new_text: &str,
    today: Date,
) -> ReplaceOutcome {
    let Some(target_idx) = find_bullet_index(items, raw_section, match_text) else {
        return ReplaceOutcome::Skipped;
    };
    let Some((new_body, new_date, new_raw)) = format_bullet(new_text, today) else {
        return ReplaceOutcome::Skipped;
    };

    let new_key = normalize_key(&new_body);
    let current_key = match &items[target_idx] {
        DocItem::Bullet { body, .. } => normalize_key(body),
        _ => return ReplaceOutcome::Skipped,
    };
    if current_key == new_key {
        return ReplaceOutcome::Duplicate;
    }
    let collides_with_other =
        items
            .iter()
            .enumerate()
            .any(|(idx, item)| match (idx != target_idx, item) {
                (true, DocItem::Bullet { body, .. }) => normalize_key(body) == new_key,
                _ => false,
            });
    if collides_with_other {
        return ReplaceOutcome::Duplicate;
    }

    if let DocItem::Bullet {
        body, date, raw, ..
    } = &mut items[target_idx]
    {
        *body = new_body;
        *date = Some(new_date);
        *raw = new_raw;
    }
    ReplaceOutcome::Replaced
}

fn apply_remove(items: &mut Vec<DocItem>, raw_section: &str, match_text: &str) -> bool {
    let Some(target_idx) = find_bullet_index(items, raw_section, match_text) else {
        return false;
    };
    items.remove(target_idx);
    true
}

fn find_bullet_index(items: &[DocItem], raw_section: &str, match_text: &str) -> Option<usize> {
    let collapsed_match = collapse_whitespace(match_text);
    let (cleaned_match, _) = split_trailing_date(&collapsed_match);
    let needle = normalize_key(cleaned_match);
    if needle.is_empty() {
        return None;
    }

    let section_filter = {
        let trimmed = raw_section.trim().trim_start_matches('#').trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(normalize_key(trimmed))
        }
    };

    let matches_section = |sec: &str| match &section_filter {
        Some(filter) => normalize_key(sec) == *filter,
        None => true,
    };

    // Prefer exact normalized match inside the requested section, then substring match.
    items
        .iter()
        .position(|item| match item {
            DocItem::Bullet { section, body, .. } => {
                matches_section(section) && normalize_key(body) == needle
            }
            _ => false,
        })
        .or_else(|| {
            items.iter().position(|item| match item {
                DocItem::Bullet { section, body, .. } => {
                    matches_section(section) && normalize_key(body).contains(&needle)
                }
                _ => false,
            })
        })
}

fn prune_to_budget(items: &mut Vec<DocItem>, max_bytes: usize) -> usize {
    let mut pruned = 0;

    while render_items(items).len() > max_bytes {
        let oldest_idx = items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| match item {
                DocItem::Bullet { date, .. } => Some((*date, idx)),
                _ => None,
            })
            .min()
            .map(|(_, idx)| idx);

        let Some(idx) = oldest_idx else {
            break;
        };
        items.remove(idx);
        pruned += 1;
        drop_empty_headings(items);
    }

    pruned
}

fn drop_empty_headings(items: &mut Vec<DocItem>) {
    let mut idx = 0;
    while idx < items.len() {
        if !matches!(items[idx], DocItem::Heading { .. }) {
            idx += 1;
            continue;
        }
        let mut end = idx + 1;
        let mut has_content = false;
        while end < items.len() && !matches!(items[end], DocItem::Heading { .. }) {
            match &items[end] {
                DocItem::Bullet { .. } => has_content = true,
                DocItem::Other(s) if !s.trim().is_empty() => has_content = true,
                _ => {}
            }
            end += 1;
        }
        if !has_content {
            items.drain(idx..end);
        } else {
            idx = end;
        }
    }
}

fn render_items(items: &[DocItem]) -> String {
    let lines: Vec<&str> = items
        .iter()
        .map(|item| match item {
            DocItem::Heading { raw, .. } | DocItem::Bullet { raw, .. } | DocItem::Other(raw) => {
                raw.as_str()
            }
        })
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn render_lines(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn format_bullet(raw_text: &str, today: Date) -> Option<(String, Date, String)> {
    let collapsed = collapse_whitespace(raw_text);
    let stripped = collapsed
        .strip_prefix("- ")
        .or_else(|| collapsed.strip_prefix("* "))
        .unwrap_or(&collapsed)
        .trim();
    if stripped.is_empty() {
        return None;
    }

    let (raw_body, existing_date) = split_trailing_date(stripped);
    let date = existing_date.unwrap_or(today);
    let suffix = format!(" ({date})");
    let body_budget = BULLET_MAX_CHARS.saturating_sub(suffix.chars().count());
    let truncated_body = truncate_chars(raw_body, body_budget).trim_end();
    if truncated_body.is_empty() {
        return None;
    }

    let raw = format!("- {truncated_body}{suffix}");
    Some((truncated_body.to_string(), date, raw))
}

fn split_trailing_date(text: &str) -> (&str, Option<Date>) {
    let trimmed = text.trim_end();
    if trimmed.len() >= 13 && trimmed.ends_with(')') {
        let open_idx = trimmed.len() - 12;
        let bytes = trimmed.as_bytes();
        if bytes[open_idx] == b'('
            && bytes[open_idx - 1].is_ascii_whitespace()
            && trimmed.is_char_boundary(open_idx)
        {
            let candidate = &trimmed[open_idx + 1..trimmed.len() - 1];
            let cb = candidate.as_bytes();
            let is_iso = cb.len() == 10
                && cb[4] == b'-'
                && cb[7] == b'-'
                && cb[..4].iter().all(u8::is_ascii_digit)
                && cb[5..7].iter().all(u8::is_ascii_digit)
                && cb[8..10].iter().all(u8::is_ascii_digit);
            if is_iso {
                if let Ok(parsed) = candidate.parse::<Date>() {
                    return (trimmed[..open_idx].trim_end(), Some(parsed));
                }
            }
        }
    }
    (trimmed.trim(), None)
}

fn sanitize_recent_field(text: &str) -> String {
    let clean = collapse_whitespace(text);
    if contains_secret(&clean) {
        REDACTED_MARKER.to_string()
    } else {
        clean
    }
}

fn normalize_section(raw: &str) -> String {
    let clean = collapse_whitespace(raw.trim_start_matches('#'));
    if clean.is_empty() {
        DEFAULT_SECTION.to_string()
    } else {
        clean
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_key(text: &str) -> String {
    collapse_whitespace(text).to_lowercase()
}

fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

fn truncate_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
