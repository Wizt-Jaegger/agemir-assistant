//! Path canonicalization and CLI command safety classification.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::AllowlistEntry;

const MAX_SYMLINK_HOPS: usize = 40;
const BLOCKED_EXACT: &[&str] = &["dd", "mkfs", "format", "diskpart", "fdisk", "parted"];
const CONFIRM_POWER_CMDS: &[&str] = &["shutdown", "reboot", "poweroff"];
const WINDOWS_EXE_SUFFIXES: &[&str] = &[".exe", ".cmd", ".bat", ".com"];

/// Execution risk classification assigned by the safety policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    Safe,
    Confirm,
    Blocked,
}

impl RiskLevel {
    /// Returns the lowercase wire representation (`"safe"`, `"confirm"`, `"blocked"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Confirm => "confirm",
            Self::Blocked => "blocked",
        }
    }
}

/// Failure returned when a requested path escapes the user's home directory or is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyError {
    EmptyPath,
    ParentTraversal { input: String },
    OutsideHome { input: String, resolved: PathBuf },
    SymlinkLoop { input: String },
    Io { input: String, message: String },
}

impl fmt::Display for SafetyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPath => write!(f, "path must not be empty"),
            Self::ParentTraversal { input } => {
                write!(f, "path traversal ('..') is not allowed: {input}")
            }
            Self::OutsideHome { input, resolved } => {
                write!(
                    f,
                    "path '{input}' resolves outside home directory: {}",
                    resolved.display()
                )
            }
            Self::SymlinkLoop { input } => {
                write!(f, "symlink loop detected while resolving '{input}'")
            }
            Self::Io { input, message } => {
                write!(f, "failed to resolve path '{input}': {message}")
            }
        }
    }
}

impl std::error::Error for SafetyError {}

/// Safety classification decision returned by [`classify_cli_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliDecision {
    pub risk: RiskLevel,
    pub reason: String,
}

impl CliDecision {
    fn new(risk: RiskLevel, reason: impl Into<String>) -> Self {
        Self {
            risk,
            reason: reason.into(),
        }
    }
}

/// Canonicalizes `input` relative to `home`, rejecting empty paths, `..` traversal segments,
/// and any symlink (including dangling or chained symlinks) resolving outside `home`.
/// Non-existent trailing components are preserved on top of the canonicalized nearest ancestor.
pub fn resolve_under_home(home: &Path, input: &str) -> Result<PathBuf, SafetyError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SafetyError::EmptyPath);
    }

    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(SafetyError::ParentTraversal {
            input: trimmed.to_string(),
        });
    }

    let canonical_home = fs::canonicalize(home).map_err(|err| SafetyError::Io {
        input: home.display().to_string(),
        message: err.to_string(),
    })?;

    let expanded = expand_tilde(trimmed, &canonical_home);
    if expanded
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(SafetyError::ParentTraversal {
            input: trimmed.to_string(),
        });
    }

    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        canonical_home.join(expanded)
    };

    let resolved = resolve_with_symlinks(&candidate, trimmed, 0)?;
    if !resolved.starts_with(&canonical_home) {
        return Err(SafetyError::OutsideHome {
            input: trimmed.to_string(),
            resolved,
        });
    }

    Ok(resolved)
}

fn expand_tilde(input: &str, home: &Path) -> PathBuf {
    if input == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        return home.join(rest);
    }
    PathBuf::from(input)
}

fn resolve_with_symlinks(path: &Path, input: &str, hops: usize) -> Result<PathBuf, SafetyError> {
    if hops > MAX_SYMLINK_HOPS {
        return Err(SafetyError::SymlinkLoop {
            input: input.to_string(),
        });
    }

    let mut cur = path.to_path_buf();
    let mut missing: Vec<OsString> = Vec::new();

    loop {
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let target = match fs::canonicalize(&cur) {
                        Ok(resolved) => resolved,
                        Err(_) => {
                            let raw_target =
                                fs::read_link(&cur).map_err(|err| SafetyError::Io {
                                    input: input.to_string(),
                                    message: err.to_string(),
                                })?;
                            let joined = if raw_target.is_absolute() {
                                raw_target
                            } else {
                                cur.parent()
                                    .unwrap_or_else(|| Path::new("/"))
                                    .join(raw_target)
                            };
                            let normalized = normalize_lexical(&joined);
                            resolve_with_symlinks(&normalized, input, hops + 1)?
                        }
                    };
                    let mut out = target;
                    for part in missing.into_iter().rev() {
                        out.push(part);
                    }
                    return Ok(out);
                }

                let mut resolved = fs::canonicalize(&cur).map_err(|err| SafetyError::Io {
                    input: input.to_string(),
                    message: err.to_string(),
                })?;
                for part in missing.into_iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let Some(file_name) = cur.file_name() else {
                    return Ok(normalize_lexical(path));
                };
                missing.push(file_name.to_os_string());
                if !cur.pop() {
                    return Ok(normalize_lexical(path));
                }
            }
            Err(err) => {
                return Err(SafetyError::Io {
                    input: input.to_string(),
                    message: err.to_string(),
                });
            }
        }
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Classifies a `run_cli` invocation according to the hard denylist, `cwd` confinement,
/// power-command rules, and exact `(program, args)` allowlist matching.
pub fn classify_cli_command(
    program: &str,
    args: &[String],
    allowlist: &[AllowlistEntry],
    home: &Path,
    cwd: Option<&Path>,
) -> CliDecision {
    let effective_cwd = if let Some(cwd_path) = cwd {
        let Some(cwd_str) = cwd_path.to_str() else {
            return CliDecision::new(RiskLevel::Blocked, "cwd path is not valid UTF-8");
        };
        match resolve_under_home(home, cwd_str) {
            Ok(resolved) => resolved,
            Err(err) => {
                return CliDecision::new(RiskLevel::Blocked, format!("cwd rejected: {err}"));
            }
        }
    } else {
        fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
    };

    let base = normalize_program_name(program);
    if base.is_empty() {
        return CliDecision::new(RiskLevel::Blocked, "program name must not be empty");
    }

    if BLOCKED_EXACT.contains(&base.as_str()) || base.starts_with("mkfs.") {
        return CliDecision::new(
            RiskLevel::Blocked,
            format!("command '{base}' is on the hard denylist"),
        );
    }

    if base == "rm" && is_destructive_rm(args, home, &effective_cwd) {
        return CliDecision::new(
            RiskLevel::Blocked,
            "recursive rm targeting root or home directory is blocked",
        );
    }

    if (base == "del" || base == "erase") && is_destructive_del(args, home, &effective_cwd) {
        return CliDecision::new(
            RiskLevel::Blocked,
            "recursive del targeting drive root or home directory is blocked",
        );
    }

    if CONFIRM_POWER_CMDS.contains(&base.as_str()) {
        return CliDecision::new(
            RiskLevel::Confirm,
            format!("power command '{base}' always requires confirmation"),
        );
    }

    if allowlist
        .iter()
        .any(|entry| entry.program == program && entry.args == args)
    {
        return CliDecision::new(
            RiskLevel::Safe,
            "exact (program, args) match in user allowlist",
        );
    }

    CliDecision::new(
        RiskLevel::Confirm,
        "command is not an exact match in user allowlist",
    )
}

fn normalize_program_name(program: &str) -> String {
    let trimmed = program.trim();
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let lower = basename.to_ascii_lowercase();
    for suffix in WINDOWS_EXE_SUFFIXES {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

fn is_destructive_rm(args: &[String], home: &Path, cwd: &Path) -> bool {
    let mut recursive = false;
    let mut stop_flags = false;
    let mut targets: Vec<&str> = Vec::new();

    for arg in args {
        if !stop_flags && arg == "--" {
            stop_flags = true;
            continue;
        }
        if !stop_flags && arg.starts_with('-') && arg.len() > 1 {
            if is_rm_recursive_flag(arg) {
                recursive = true;
            }
            continue;
        }
        targets.push(arg.as_str());
    }

    recursive && targets.iter().any(|t| is_root_or_home_target(t, home, cwd))
}

fn is_rm_recursive_flag(arg: &str) -> bool {
    if arg == "--recursive" {
        return true;
    }
    arg.starts_with('-') && !arg.starts_with("--") && arg[1..].chars().any(|c| c == 'r' || c == 'R')
}

fn is_destructive_del(args: &[String], home: &Path, cwd: &Path) -> bool {
    let mut recursive = false;
    let mut targets: Vec<&str> = Vec::new();

    for arg in args {
        if is_windows_del_flag(arg) {
            let lower = arg.to_ascii_lowercase();
            if lower.split('/').skip(1).any(|flag| flag == "s") {
                recursive = true;
            }
            continue;
        }
        targets.push(arg.as_str());
    }

    recursive && targets.iter().any(|t| is_root_or_home_target(t, home, cwd))
}

fn is_windows_del_flag(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() || rest.contains('\\') {
        return false;
    }
    rest.split('/').all(|seg| {
        matches!(
            seg.to_ascii_lowercase().as_str(),
            "s" | "q" | "p" | "f" | "a" | "a:h" | "a:s" | "a:r" | "a:a"
        )
    })
}

fn is_root_or_home_target(target: &str, home: &Path, cwd: &Path) -> bool {
    let mut t = target.trim();
    if t.is_empty() {
        return false;
    }

    if t == "/" || t == "/*" {
        return true;
    }

    // Strip trailing wildcards like /* or \* for root/home comparisons.
    if let Some(stripped) = t.strip_suffix("/*").or_else(|| t.strip_suffix("\\*")) {
        t = stripped;
        if t.is_empty() {
            return true;
        }
    }

    let lower = t.to_ascii_lowercase();
    let trimmed_sep = lower.trim_end_matches(['/', '\\']);
    if trimmed_sep.is_empty() {
        return true;
    }

    if matches!(trimmed_sep, "~" | "$home" | "${home}" | "%userprofile%")
        || is_windows_drive_root(trimmed_sep)
    {
        return true;
    }

    let canonical_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let home_norm = home
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_string();
    let canon_home_norm = canonical_home
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_string();
    let raw_norm = t.trim_end_matches(['/', '\\']);

    if raw_norm == home_norm || raw_norm == canon_home_norm {
        return true;
    }

    if raw_norm == "." {
        let cwd_norm = cwd
            .to_string_lossy()
            .trim_end_matches(['/', '\\'])
            .to_string();
        if cwd_norm == home_norm || cwd_norm == canon_home_norm || cwd_norm.is_empty() {
            return true;
        }
    }

    let target_path = Path::new(t);
    let candidate = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        cwd.join(target_path)
    };
    if let Ok(resolved) = fs::canonicalize(&candidate) {
        if resolved == canonical_home || resolved == Path::new("/") {
            return true;
        }
    }

    false
}

fn is_windows_drive_root(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}
