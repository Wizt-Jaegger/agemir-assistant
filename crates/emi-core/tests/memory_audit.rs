use std::fs;
use std::path::PathBuf;

use emi_core::{
    contains_secret, AuditEntry, AuditLog, MemoryFile, MemoryOp, MemoryOpKind, MemoryStore,
    APPS_MAX_BYTES, BULLET_MAX_CHARS, NOTES_MAX_BYTES, PROFILE_MAX_BYTES, RECENT_MAX_BYTES,
    RECENT_MAX_ENTRIES, TOTAL_MEMORY_MAX_BYTES,
};
use jiff::civil::Date;
use jiff::Span;
use serde_json::json;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn date(y: i16, m: i8, d: i8) -> Date {
    Date::new(y, m, d).expect("valid date")
}

#[test]
fn test_memory_secret_filter_rejects_sensitive_data() {
    let dir = TempDir::new("emi-secret-filter");
    let store = MemoryStore::new(dir.path().join("memory"));
    let audit = AuditLog::new(dir.path().join("audit.jsonl"));

    let secrets = [
        "Use key sk-proj-1234567890abcdef for requests",
        "Google key AIzaSyFakeKey1234567890",
        "GitHub ghp_1234567890abcdefghij token",
        "Slack bot xoxb-1234567890-abcdef",
        "key_sk-proj-123456",
        "my_AIzaSy12345",
        "tok_ghp_abcdef1234",
        "bot_xoxb-123456",
        "Auth header Bearer eyJhbGciOiJIUzI1NiJ9.fake",
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----",
        "Login password: hunter2",
        "Login password=hunter2",
        "db_password=hunter2",
        "API token=tok_123456",
        "API token: tok_123456",
        "api_token=tok_123456",
        "auth_token: xyz987",
        "Card 4532015112830366 expires soon",
        "Card 4532 0151 1283 0366 expires soon",
        "Card 4532-0151-1283-0366 expires soon",
        "Card 4532\t0151\t1283\t0366 expires soon",
        "Card 4532\n0151\n1283\n0366 expires soon",
    ];

    for sample in &secrets {
        assert!(
            contains_secret(sample),
            "expected secret filter to reject: {sample}"
        );
    }

    let safe_samples = [
        "Prefers Spotify for music playback",
        "Uses task-based planning and risk-free refactors",
        "Forgot my password yesterday",
        "Bearer of good news",
        "Order 4532015112830367",  // fails Luhn
        "ID 12345678901234567890", // 20 digits
        "Empty password=",
        "Empty token:   ",
        "Dummy 0000000000000000",
    ];

    for sample in &safe_samples {
        assert!(
            !contains_secret(sample),
            "expected secret filter to allow: {sample}"
        );
    }

    let mut ops: Vec<MemoryOp> = secrets
        .iter()
        .map(|s| MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Notes,
            section: "Notes".to_string(),
            text: (*s).to_string(),
            match_text: String::new(),
        })
        .collect();

    // Also ensure a secret inside the section heading is rejected.
    ops.push(MemoryOp {
        op: MemoryOpKind::Add,
        file: MemoryFile::Profile,
        section: "sk-proj-section999999".to_string(),
        text: "Harmless body".to_string(),
        match_text: String::new(),
    });

    // Normal preference bullet must be accepted.
    ops.push(MemoryOp {
        op: MemoryOpKind::Add,
        file: MemoryFile::Profile,
        section: "Preferences".to_string(),
        text: "Prefers Spotify for music playback".to_string(),
        match_text: String::new(),
    });

    let report = store
        .apply_ops(&ops, date(2026, 12, 30), Some(&audit))
        .expect("apply_ops");

    assert_eq!(report.rejected_secrets, secrets.len() + 1);
    assert_eq!(report.added, 1);

    let profile = fs::read_to_string(dir.path().join("memory/profile.md")).expect("read profile");
    assert!(profile.contains("Prefers Spotify for music playback (2026-12-30)"));
    assert!(!profile.contains("sk-proj-section999999"));
    assert!(!dir.path().join("memory/notes.md").exists());

    let ctx = store.load_prompt_context().expect("load_prompt_context");
    for s in [
        "sk-proj-1234567890abcdef",
        "AIzaSyFakeKey1234567890",
        "ghp_1234567890abcdefghij",
        "xoxb-1234567890-abcdef",
        "eyJhbGciOiJIUzI1NiJ9.fake",
        "BEGIN PRIVATE KEY",
        "BEGIN RSA PRIVATE KEY",
        "hunter2",
        "tok_123456",
        "xyz987",
        "4532015112830366",
        "4532 0151 1283 0366",
        "4532-0151-1283-0366",
        "4532\t0151\t1283\t0366",
        "4532\n0151\n1283\n0366",
    ] {
        assert!(!ctx.contains(s), "context leaked secret substring: {s}");
    }
}

#[test]
fn test_memory_add_replace_remove_and_tolerant_parse() {
    let dir = TempDir::new("emi-memory-crud");
    let mem_dir = dir.path().join("memory");
    fs::create_dir_all(&mem_dir).expect("create memory dir");

    let initial = "\
<!-- Top comment preserved -->

Intro prose line that must survive.

<!--
- not a real bullet
## Not A Heading
-->

## Preferences

* Prefers dark mode (2026-12-01)
- Speaks Spanish and English (2026-12-02)

## Habits
- Drinks coffee in the morning (2026-12-03)
";
    fs::write(mem_dir.join("profile.md"), initial).expect("seed profile.md");

    let long_text = "Prefers explicación detallada en español ".repeat(8);
    assert!(long_text.chars().count() > BULLET_MAX_CHARS);

    let store = MemoryStore::new(&mem_dir);
    let ops = vec![
        // Duplicate of existing bullet (different casing & whitespace, no date)
        MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Profile,
            section: "preferences".to_string(),
            text: "  prefers   DARK mode  ".to_string(),
            match_text: String::new(),
        },
        // Add new bullet to existing section
        MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Profile,
            section: "Preferences".to_string(),
            text: "Prefers Spotify for music".to_string(),
            match_text: String::new(),
        },
        // Add overlong multibyte bullet — must truncate cleanly <= 200 chars
        MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Profile,
            section: "Preferences".to_string(),
            text: long_text,
            match_text: String::new(),
        },
        // Replace existing bullet
        MemoryOp {
            op: MemoryOpKind::Replace,
            file: MemoryFile::Profile,
            section: "Preferences".to_string(),
            text: "Speaks Spanish natively and English fluently".to_string(),
            match_text: "Speaks Spanish and English".to_string(),
        },
        // Remove bullet
        MemoryOp {
            op: MemoryOpKind::Remove,
            file: MemoryFile::Profile,
            section: "Habits".to_string(),
            text: String::new(),
            match_text: "Drinks coffee".to_string(),
        },
        // Add to new section
        MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Apps,
            section: "Aliases".to_string(),
            text: "\"music\" -> Spotify".to_string(),
            match_text: String::new(),
        },
    ];

    let report = store
        .apply_ops(&ops, date(2026, 12, 30), None)
        .expect("apply_ops");

    assert_eq!(report.skipped_duplicates, 1);
    assert_eq!(report.added, 3);
    assert_eq!(report.replaced, 1);
    assert_eq!(report.removed, 1);

    let profile = fs::read_to_string(mem_dir.join("profile.md")).expect("read profile.md");
    assert!(profile.contains("<!-- Top comment preserved -->"));
    assert!(profile.contains("Intro prose line that must survive."));
    assert!(profile.contains("- not a real bullet"));
    assert!(profile.contains("## Not A Heading"));
    assert!(profile.contains("## Preferences"));
    assert!(profile.contains("## Habits"));
    assert!(profile.contains("Prefers Spotify for music (2026-12-30)"));
    assert!(profile.contains("Speaks Spanish natively and English fluently (2026-12-30)"));
    assert!(!profile.contains("Speaks Spanish and English (2026-12-02)"));
    assert!(!profile.contains("Drinks coffee in the morning"));

    // Verify every bullet content after "- " is <= BULLET_MAX_CHARS characters.
    for line in profile.lines() {
        if let Some(content) = line.strip_prefix("- ") {
            assert!(
                content.chars().count() <= BULLET_MAX_CHARS,
                "bullet exceeded {BULLET_MAX_CHARS} chars ({}): {content}",
                content.chars().count()
            );
        }
    }

    // Verify JSON serde matches design spec field name `"match"`.
    let parsed: MemoryOp = serde_json::from_value(json!({
        "op": "replace",
        "file": "notes",
        "section": "General",
        "text": "New value",
        "match": "Old value"
    }))
    .expect("deserialize MemoryOp");
    assert_eq!(parsed.match_text, "Old value");

    let ctx = store.load_prompt_context().expect("load_prompt_context");
    assert!(ctx.contains("Prefers Spotify for music"));
    assert!(ctx.contains("\"music\" -> Spotify"));
}

#[test]
fn test_memory_notes_overflow_prunes_oldest_and_audits() {
    let dir = TempDir::new("emi-notes-overflow");
    let store = MemoryStore::new(dir.path().join("memory"));
    let audit = AuditLog::new(dir.path().join("audit.jsonl"));

    // Each bullet is ~130 bytes; 35 bullets easily exceed NOTES_MAX_BYTES (3072).
    let padding = "x".repeat(95);
    for i in 1..=35u32 {
        let d = date(2026, 11, 1)
            .checked_add(Span::new().days(i64::from(i)))
            .expect("valid date");
        let op = MemoryOp {
            op: MemoryOpKind::Add,
            file: MemoryFile::Notes,
            section: "Notes".to_string(),
            text: format!("Note #{i:02} {padding}"),
            match_text: String::new(),
        };
        store.apply_ops(&[op], d, Some(&audit)).expect("apply note");
    }

    let notes_path = dir.path().join("memory/notes.md");
    let notes = fs::read_to_string(&notes_path).expect("read notes.md");
    assert!(
        notes.len() <= NOTES_MAX_BYTES,
        "notes.md exceeded {NOTES_MAX_BYTES} bytes: {}",
        notes.len()
    );
    assert!(!notes.contains("Note #01 "), "oldest note should be pruned");
    assert!(notes.contains("Note #35 "), "newest note should remain");

    let entries = audit.read_recent(50).expect("read audit");
    assert!(
        entries.iter().any(|e| e.tool == "memory_prune" && e.ok),
        "expected memory_prune audit entry, got: {entries:?}"
    );

    // Verify profile.md and apps.md also respect their per-file byte caps.
    for (file, cap) in [
        (MemoryFile::Profile, PROFILE_MAX_BYTES),
        (MemoryFile::Apps, APPS_MAX_BYTES),
    ] {
        let ops: Vec<MemoryOp> = (1..=30u32)
            .map(|i| MemoryOp {
                op: MemoryOpKind::Add,
                file,
                section: "Items".to_string(),
                text: format!("Entry #{i:02} {padding}"),
                match_text: String::new(),
            })
            .collect();
        let report = store
            .apply_ops(&ops, date(2026, 12, 30), Some(&audit))
            .expect("apply capped ops");
        assert!(report.pruned > 0, "expected pruning for {file:?}");
        let raw = fs::read_to_string(dir.path().join("memory").join(format!(
            "{}.md",
            match file {
                MemoryFile::Profile => "profile",
                MemoryFile::Apps => "apps",
                MemoryFile::Notes => "notes",
            }
        )))
        .expect("read capped file");
        assert!(raw.len() <= cap, "{file:?} exceeded {cap}: {}", raw.len());
    }
}

#[test]
fn test_recent_fifo_caps_at_ten() {
    let dir = TempDir::new("emi-recent-fifo");
    let store = MemoryStore::new(dir.path().join("memory"));

    for i in 1..=14u32 {
        store
            .append_recent(
                &format!("user message {i}"),
                &format!("assistant reply {i}"),
                date(2026, 12, 30),
            )
            .expect("append_recent");
    }

    let recent_path = dir.path().join("memory/recent.md");
    let recent = fs::read_to_string(&recent_path).expect("read recent.md");
    let lines: Vec<&str> = recent.lines().collect();

    assert_eq!(lines.len(), RECENT_MAX_ENTRIES);
    assert!(recent.len() <= RECENT_MAX_BYTES);

    for i in 1..=4u32 {
        assert!(
            !recent.contains(&format!("user message {i} ")),
            "old exchange {i} should be evicted"
        );
    }
    for (idx, i) in (5..=14u32).enumerate() {
        assert!(
            lines[idx].contains(&format!("user message {i}"))
                && lines[idx].contains(&format!("assistant reply {i}")),
            "line {idx} should contain exchange {i}, got: {}",
            lines[idx]
        );
    }

    // Appending huge entries with multibyte chars still keeps recent.md <= RECENT_MAX_BYTES.
    for i in 1..=5u32 {
        store
            .append_recent(
                &format!("pregunta {i} {}", "ñáéíóú".repeat(120)),
                &format!("respuesta {i} {}", "😀".repeat(120)),
                date(2026, 12, 30),
            )
            .expect("append huge recent");
    }
    let recent_after = fs::read_to_string(&recent_path).expect("read recent.md after huge");
    assert!(
        recent_after.len() <= RECENT_MAX_BYTES,
        "recent.md exceeded {RECENT_MAX_BYTES}: {}",
        recent_after.len()
    );
}

#[test]
fn test_load_prompt_context_caps_total_bytes() {
    let dir = TempDir::new("emi-total-cap");
    let mem_dir = dir.path().join("memory");
    fs::create_dir_all(&mem_dir).expect("create memory dir");

    fs::write(
        mem_dir.join("profile.md"),
        "p".repeat(PROFILE_MAX_BYTES + 500),
    )
    .unwrap();
    fs::write(mem_dir.join("apps.md"), "a".repeat(APPS_MAX_BYTES + 500)).unwrap();
    fs::write(mem_dir.join("notes.md"), "n".repeat(NOTES_MAX_BYTES + 500)).unwrap();
    fs::write(
        mem_dir.join("recent.md"),
        "r".repeat(RECENT_MAX_BYTES + 500),
    )
    .unwrap();

    let store = MemoryStore::new(&mem_dir);
    let ctx = store.load_prompt_context().expect("load_prompt_context");
    assert!(
        ctx.len() <= TOTAL_MEMORY_MAX_BYTES,
        "context exceeded {TOTAL_MEMORY_MAX_BYTES}: {}",
        ctx.len()
    );
    assert!(ctx.contains('p'));
    assert!(ctx.contains('a'));
    assert!(ctx.contains('n'));
    assert!(ctx.contains('r'));
}

#[test]
fn test_audit_log_redacts_secrets() {
    let dir = TempDir::new("emi-audit-log");
    let path = dir.path().join("audit.jsonl");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&path, "").expect("pre-create audit.jsonl");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("set 0644");
    }
    let log = AuditLog::new(&path);

    let secret = "super-secret-api-key-98765";
    let entry1 = AuditEntry {
        ts: format!("2026-12-30T12:00:00Z-{secret}"),
        request_id: "req-1".to_string(),
        tool: format!("http_call_{secret}"),
        args: json!({
            "header": format!("Bearer {secret}"),
            "nested": {
                "list": [format!("prefix-{secret}-suffix"), 42, true, null]
            }
        }),
        risk: "confirm".to_string(),
        confirmed: true,
        ok: false,
        status: format!("failed with {secret}"),
        duration_ms: 123,
    };
    let entry2 = AuditEntry {
        ts: "2026-12-30T12:00:05Z".to_string(),
        request_id: "req-2".to_string(),
        tool: "open_app".to_string(),
        args: json!({ "name": "Spotify" }),
        risk: "safe".to_string(),
        confirmed: false,
        ok: true,
        status: "launched".to_string(),
        duration_ms: 45,
    };

    log.append(&entry1, &[secret]).expect("append entry1");
    log.append(&entry2, &[secret]).expect("append entry2");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .expect("audit metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "audit.jsonl permissions must be tightened to 0600"
        );
    }

    let raw = fs::read_to_string(&path).expect("read raw audit.jsonl");
    assert!(!raw.contains(secret), "audit.jsonl leaked secret");
    assert!(raw.contains("[REDACTED]"));

    let recent = log.read_recent(1).expect("read_recent(1)");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].request_id, "req-2");

    let all = log.read_recent(10).expect("read_recent(10)");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].ts, "2026-12-30T12:00:00Z-[REDACTED]");
    assert_eq!(all[0].tool, "http_call_[REDACTED]");
    assert_eq!(all[0].args["header"], "Bearer [REDACTED]");
    assert_eq!(all[0].args["nested"]["list"][0], "prefix-[REDACTED]-suffix");
    assert_eq!(all[0].status, "failed with [REDACTED]");
}
