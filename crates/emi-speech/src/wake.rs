//! Pure-Rust wake-phrase normalization, fuzzy prefix matching, enrollment,
//! bilingual voice confirmation parsing, and Supertonic 3 text normalization.

use std::collections::HashSet;

use emi_core::Language;
use strsim::normalized_levenshtein;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::traits::{AsrEngine, SpeechError, TARGET_SAMPLE_RATE};

/// Default fuzzy similarity threshold for wake-phrase matching.
pub const DEFAULT_WAKE_THRESHOLD: f32 = 0.80;

/// Score multiplier applied when matching via phonetic/STT folding rather than
/// raw normalized Levenshtein distance, so exact normalized matches always score `1.0`
/// and outrank folded matches.
const FOLDED_MATCH_SCALE: f32 = 0.90;

/// Result of a positive wake-phrase match.
#[derive(Debug, Clone, PartialEq)]
pub struct WakeMatch {
    /// Normalized enrolled variant that produced the best match.
    pub matched_variant: String,
    /// Similarity score in `[0.0, 1.0]`.
    pub score: f32,
    /// Trailing command text following a matched leading prefix, preserving original casing.
    pub remainder: Option<String>,
}

/// Normalizes a wake phrase or transcript: strips diacritics via NFD combining-mark removal,
/// lowercases, strips punctuation, and collapses whitespace to single ASCII spaces.
pub fn normalize_wake(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    for ch in text.nfd() {
        if is_combining_mark(ch) {
            continue;
        }
        for lower in ch.to_lowercase() {
            if lower.is_alphanumeric() {
                cleaned.push(lower);
            } else {
                cleaned.push(' ');
            }
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Produces a folded STT comparison key that collapses repeated consecutive characters
/// (e.g., `"emmy"` → `"emy"`), maps word-final `'y'` to `'i'` (`"emy"` → `"emi"`),
/// and normalizes `"okay"` to `"ok"`.
///
/// NOTE: `strsim::normalized_levenshtein("ok emi", "okay emmy")` is mathematically `0.5556`
/// (4 edits / 9 chars). Folding handles common Whisper English/Spanish spelling variance
/// without inflating false positives on unrelated phrases like `"ok bye"` or `"ok"`.
fn fold_stt_variants(normalized: &str) -> String {
    let mut out_words = Vec::new();
    for word in normalized.split_whitespace() {
        let mapped = match word {
            "okay" => "ok",
            other => other,
        };
        let mut folded = String::with_capacity(mapped.len());
        let mut prev: Option<char> = None;
        for ch in mapped.chars() {
            if prev == Some(ch) {
                continue;
            }
            folded.push(ch);
            prev = Some(ch);
        }
        if folded.len() > 1 && folded.ends_with('y') {
            folded.pop();
            folded.push('i');
        }
        out_words.push(folded);
    }
    out_words.join(" ")
}

fn wake_similarity(variant_norm: &str, variant_folded: &str, candidate_norm: &str) -> f32 {
    if variant_norm == candidate_norm {
        return 1.0;
    }
    let raw = normalized_levenshtein(variant_norm, candidate_norm) as f32;
    let candidate_folded = fold_stt_variants(candidate_norm);
    let folded =
        normalized_levenshtein(variant_folded, &candidate_folded) as f32 * FOLDED_MATCH_SCALE;
    raw.max(folded)
}

/// Extracts byte spans `(start, end)` for word tokens consisting of alphanumeric
/// characters and attached combining marks.
fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut in_word = false;
    let mut start = 0;

    for (idx, ch) in text.char_indices() {
        let is_word_char = ch.is_alphanumeric() || is_combining_mark(ch);
        if is_word_char && !in_word {
            start = idx;
            in_word = true;
        } else if !is_word_char && in_word {
            spans.push((start, idx));
            in_word = false;
        }
    }
    if in_word {
        spans.push((start, text.len()));
    }
    spans
}

/// Extracts the trailing command substring after a matched wake prefix,
/// stripping surrounding whitespace and leading separator punctuation.
fn extract_remainder(transcript: &str, prefix_end: usize) -> Option<String> {
    let tail = transcript
        .get(prefix_end..)?
        .trim_start_matches(|ch: char| !ch.is_alphanumeric())
        .trim_end();
    if tail.is_empty() {
        None
    } else {
        Some(tail.to_string())
    }
}

/// Fuzzy wake-phrase matcher supporting both full transcripts and leading word prefixes.
#[derive(Debug, Clone)]
pub struct WakeMatcher {
    variants: Vec<(String, String)>,
    threshold: f32,
}

impl WakeMatcher {
    /// Creates a new matcher from enrolled wake variants and a similarity threshold
    /// (clamped to `[0.0, 1.0]`). Empty variants are skipped and duplicates removed.
    pub fn new<I, S>(variants: I, threshold: f32) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut seen = HashSet::new();
        let mut normalized_variants = Vec::new();
        for variant in variants {
            let norm = normalize_wake(variant.as_ref());
            if !norm.is_empty() && seen.insert(norm.clone()) {
                let folded = fold_stt_variants(&norm);
                normalized_variants.push((norm, folded));
            }
        }
        Self {
            variants: normalized_variants,
            threshold: threshold.clamp(0.0, 1.0),
        }
    }

    /// Creates a matcher using [`DEFAULT_WAKE_THRESHOLD`] (`0.80`).
    pub fn with_default_threshold<I, S>(variants: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new(variants, DEFAULT_WAKE_THRESHOLD)
    }

    /// Returns the similarity threshold.
    pub fn threshold(&self) -> f32 {
        self.threshold
    }

    /// Returns the deduplicated normalized wake variants.
    pub fn variants(&self) -> Vec<&str> {
        self.variants.iter().map(|(v, _)| v.as_str()).collect()
    }

    /// Matches either the full normalized transcript or any leading word prefix against
    /// enrolled variants, returning the highest-scoring match meeting `threshold`.
    /// On score ties, the longer prefix is preferred to avoid leaving stray wake words
    /// inside `remainder`.
    pub fn match_transcript(&self, transcript: &str) -> Option<WakeMatch> {
        if self.variants.is_empty() {
            return None;
        }
        let spans = word_spans(transcript);
        if spans.is_empty() {
            return None;
        }

        let mut best: Option<(usize, WakeMatch)> = None;
        for prefix_len in 1..=spans.len() {
            let start = spans[0].0;
            let end = spans[prefix_len - 1].1;
            let candidate_norm = normalize_wake(&transcript[start..end]);
            if candidate_norm.is_empty() {
                continue;
            }
            for (variant_norm, variant_folded) in &self.variants {
                let score = wake_similarity(variant_norm, variant_folded, &candidate_norm);
                if score + f32::EPSILON < self.threshold {
                    continue;
                }
                let replace = match &best {
                    None => true,
                    Some((best_len, best_match)) => {
                        score > best_match.score + 1e-6
                            || ((score - best_match.score).abs() <= 1e-6 && prefix_len > *best_len)
                    }
                };
                if replace {
                    let remainder = if prefix_len < spans.len() {
                        extract_remainder(transcript, end)
                    } else {
                        None
                    };
                    best = Some((
                        prefix_len,
                        WakeMatch {
                            matched_variant: variant_norm.clone(),
                            score,
                            remainder,
                        },
                    ));
                }
            }
        }
        best.map(|(_, m)| m)
    }
}

/// Runs wake enrollment takes through `asr`, normalizes each transcript, and returns
/// deduplicated variants in first-seen order. Rejects empty input or empty takes.
pub fn enroll_wake_variants(
    takes: &[Vec<f32>],
    asr: &mut dyn AsrEngine,
) -> Result<Vec<String>, SpeechError> {
    if takes.is_empty() {
        return Err(SpeechError::Enrollment(
            "at least one enrollment take is required".to_string(),
        ));
    }

    let mut seen = HashSet::new();
    let mut variants = Vec::new();
    for (idx, take) in takes.iter().enumerate() {
        if take.is_empty() {
            return Err(SpeechError::Enrollment(format!(
                "enrollment take {} is empty",
                idx + 1
            )));
        }
        let raw = asr.transcribe(take, TARGET_SAMPLE_RATE, None)?;
        let normalized = normalize_wake(&raw);
        if normalized.is_empty() {
            return Err(SpeechError::Enrollment(format!(
                "enrollment take {} produced an empty transcript",
                idx + 1
            )));
        }
        if seen.insert(normalized.clone()) {
            variants.push(normalized);
        }
    }
    Ok(variants)
}

/// Parses a localized voice confirmation response (`yes`/`no` in English, `sí`/`no` in Spanish).
///
/// Only accepts concise utterances (at most 2 normalized words) with unambiguous polarity,
/// preventing Spanish words like `"para"` ("for") or `"si"` ("if") inside longer sentences
/// from accidentally confirming or cancelling an action.
pub fn parse_voice_confirmation(transcript: &str, lang: Language) -> Option<bool> {
    let normalized = normalize_wake(transcript);
    let words: Vec<&str> = normalized.split_whitespace().collect();
    if words.is_empty() || words.len() > 2 {
        return None;
    }

    let (yes_words, no_words): (&[&str], &[&str]) = match lang {
        Language::En => (&["yes", "yeah", "confirm", "ok"], &["no", "cancel", "stop"]),
        Language::Es => (&["si", "dale", "confirma"], &["no", "cancela", "para"]),
    };

    let has_yes = words.iter().any(|w| yes_words.contains(w));
    let has_no = words.iter().any(|w| no_words.contains(w));

    if has_yes && has_no {
        return None;
    }
    if yes_words.contains(&words[0]) {
        Some(true)
    } else if no_words.contains(&words[0]) {
        Some(false)
    } else {
        None
    }
}

/// Applies NFKD compatibility normalization while preserving/recomposing Spanish
/// `ñ` (`U+00F1`) and `Ñ` (`U+00D1`) so Supertonic 3 pronounces Spanish accurately
/// instead of receiving bare `n`/`N` + combining tilde (`U+0303`).
pub fn normalize_supertonic_text(text: &str) -> String {
    let mut chars = text.nfkd().peekable();
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if matches!(chars.peek(), Some('\u{0303}')) {
            match ch {
                'n' => {
                    let _ = chars.next();
                    out.push('\u{00F1}');
                    continue;
                }
                'N' => {
                    let _ = chars.next();
                    out.push('\u{00D1}');
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }
    out
}
