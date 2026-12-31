//! Typed v1 20-tool registry, Draft-07 argument validation, and `DesktopBackend` trait.

use std::fmt;
use std::path::{Path, PathBuf};

use jsonschema::Validator;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::AllowlistEntry;
use crate::safety::{classify_cli_command, resolve_under_home, RiskLevel};

/// Maximum byte length of tool output returned to the model or stored in summaries.
pub const TOOL_OUTPUT_MAX_BYTES: usize = 4096;

/// All 20 v1 tools in everyday priority order.
pub const TOOL_NAMES: &[&str] = &[
    "open_app",
    "close_app",
    "list_running_apps",
    "set_volume",
    "mute",
    "open_url",
    "web_search",
    "spotify_play_search",
    "ytmusic_search",
    "media_play_pause",
    "media_next",
    "media_previous",
    "media_now_playing",
    "open_folder",
    "find_files",
    "create_folder",
    "rename_path",
    "move_to_trash",
    "vscode_open",
    "run_cli",
];

const DEFAULT_SEARCH_URL_PREFIX: &str = "https://duckduckgo.com/?q=";
const YTMUSIC_SEARCH_URL_PREFIX: &str = "https://music.youtube.com/search?q=";
const SPOTIFY_SEARCH_URI_PREFIX: &str = "spotify:search:";

/// Media transport action sent to [`DesktopBackend::media_control`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
    NowPlaying,
}

/// Optional player selector shared by all four media tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaPlayerTarget {
    #[default]
    Auto,
    Spotify,
    Browser,
    YtMusic,
}

impl MediaPlayerTarget {
    fn from_args(args: &Value) -> Self {
        match args.get("player").and_then(Value::as_str) {
            Some("spotify") => Self::Spotify,
            Some("browser") => Self::Browser,
            Some("ytmusic") => Self::YtMusic,
            _ => Self::Auto,
        }
    }
}

/// Installed desktop application entry injected into the system prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub name: String,
    pub id: String,
}

/// Running desktop application entry returned by `list_running_apps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningApp {
    pub name: String,
    pub pid: Option<u32>,
}

/// Structured output returned by [`DesktopBackend::run_cli`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Error returned by a [`DesktopBackend`] implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

impl BackendError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}

impl From<String> for BackendError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for BackendError {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

/// Normalized result returned after executing a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub ok: bool,
    pub summary: String,
    pub output: String,
}

impl ToolResult {
    pub fn ok(summary: impl Into<String>, output: impl Into<String>) -> Self {
        let output = truncate_utf8(&output.into(), TOOL_OUTPUT_MAX_BYTES);
        Self {
            ok: true,
            summary: summary.into(),
            output,
        }
    }

    pub fn err(summary: impl Into<String>, output: impl Into<String>) -> Self {
        let output = truncate_utf8(&output.into(), TOOL_OUTPUT_MAX_BYTES);
        Self {
            ok: false,
            summary: summary.into(),
            output,
        }
    }
}

/// Platform abstraction implemented by `emi-platform` and test fakes.
/// All filesystem paths passed to backend methods have already passed `resolve_under_home`.
pub trait DesktopBackend: Send + Sync {
    fn open_app(&self, name: &str) -> Result<String, BackendError>;
    fn close_app(&self, name: &str, force: bool) -> Result<String, BackendError>;
    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError>;
    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError>;
    fn set_volume(&self, level_pct: u8) -> Result<String, BackendError>;
    fn set_mute(&self, muted: bool) -> Result<String, BackendError>;
    fn open_url(&self, url: &str) -> Result<String, BackendError>;
    fn media_control(
        &self,
        action: MediaAction,
        player: MediaPlayerTarget,
    ) -> Result<String, BackendError>;
    fn open_folder(&self, path: &Path) -> Result<String, BackendError>;
    fn find_files(&self, query: &str, folder: &Path) -> Result<Vec<PathBuf>, BackendError>;
    fn create_folder(&self, path: &Path) -> Result<String, BackendError>;
    fn rename_path(&self, from: &Path, to: &Path) -> Result<String, BackendError>;
    fn move_to_trash(&self, path: &Path) -> Result<String, BackendError>;
    fn vscode_open(&self, path: &Path, line: Option<u32>) -> Result<String, BackendError>;
    fn run_cli(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CliOutput, BackendError>;
}

/// Execution context passed into [`ToolRegistry::execute`].
pub struct ToolContext<'a> {
    pub home: &'a Path,
    pub allowlist: &'a [AllowlistEntry],
    pub backend: &'a dyn DesktopBackend,
}

struct RegisteredTool {
    name: &'static str,
    description: &'static str,
    args_schema: Value,
    validator: Validator,
}

/// Registry holding all 20 v1 tool definitions and compiled Draft-07 argument validators.
pub struct ToolRegistry {
    tools: Vec<RegisteredTool>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    /// Builds the v1 registry with all 20 tools and precompiled Draft-07 JSON Schema validators.
    pub fn new() -> Self {
        let defs = tool_definitions();
        let tools = defs
            .into_iter()
            .map(|(name, description, args_schema)| {
                let validator = jsonschema::draft7::new(&args_schema)
                    .unwrap_or_else(|err| panic!("invalid built-in schema for {name}: {err}"));
                RegisteredTool {
                    name,
                    description,
                    args_schema,
                    validator,
                }
            })
            .collect();
        Self { tools }
    }

    /// Returns all registered tool names in everyday priority order.
    pub fn tool_names(&self) -> &[&'static str] {
        TOOL_NAMES
    }

    /// Returns a compact text catalog of tools for injection into the system prompt.
    pub fn catalog_text(&self) -> String {
        let mut out = String::new();
        for tool in &self.tools {
            out.push_str(&format!(
                "- {}: {} | args: {}\n",
                tool.name, tool.description, tool.args_schema
            ));
        }
        out
    }

    /// Validates `args` against `tool`'s Draft-07 JSON schema.
    pub fn validate_args(&self, tool: &str, args: &Value) -> Result<(), String> {
        let Some(spec) = self.tools.iter().find(|t| t.name == tool) else {
            return Err(format!("unknown tool: {tool}"));
        };

        let errors: Vec<String> = spec
            .validator
            .iter_errors(args)
            .map(|err| err.to_string())
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!("invalid args for '{tool}': {}", errors.join("; ")))
        }
    }

    /// Evaluates the risk level of invoking `tool` with `args` before execution or confirmation.
    pub fn classify_risk(
        &self,
        tool: &str,
        args: &Value,
        home: &Path,
        allowlist: &[AllowlistEntry],
    ) -> (RiskLevel, String) {
        match tool {
            "close_app" => {
                if args.get("force").and_then(Value::as_bool) == Some(true) {
                    (
                        RiskLevel::Confirm,
                        "force closing an application may lose unsaved work".to_string(),
                    )
                } else {
                    (RiskLevel::Safe, "graceful app close".to_string())
                }
            }
            "open_url" => match args.get("url").and_then(Value::as_str) {
                Some(url) if is_http_or_https_url(url) => {
                    (RiskLevel::Safe, "http/https URL".to_string())
                }
                _ => (
                    RiskLevel::Blocked,
                    "only http and https URLs are allowed".to_string(),
                ),
            },
            "open_folder" | "create_folder" | "vscode_open" => {
                let raw = args.get("path").and_then(Value::as_str).unwrap_or("");
                match resolve_under_home(home, raw) {
                    Ok(_) => (RiskLevel::Safe, "path is under home directory".to_string()),
                    Err(err) => (RiskLevel::Blocked, err.to_string()),
                }
            }
            "find_files" => {
                let raw = match args.get("folder") {
                    None => ".",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => {
                        return (
                            RiskLevel::Blocked,
                            "folder argument must be a string".to_string(),
                        );
                    }
                };
                match resolve_under_home(home, raw) {
                    Ok(_) => (
                        RiskLevel::Safe,
                        "folder is under home directory".to_string(),
                    ),
                    Err(err) => (RiskLevel::Blocked, err.to_string()),
                }
            }
            "rename_path" => {
                let from = args.get("from").and_then(Value::as_str).unwrap_or("");
                let to = args.get("to").and_then(Value::as_str).unwrap_or("");
                if let Err(reason) = resolve_non_root_under_home(home, from) {
                    return (RiskLevel::Blocked, reason);
                }
                if let Err(reason) = resolve_non_root_under_home(home, to) {
                    return (RiskLevel::Blocked, reason);
                }
                (
                    RiskLevel::Confirm,
                    "renaming files or folders requires confirmation".to_string(),
                )
            }
            "move_to_trash" => {
                let raw = args.get("path").and_then(Value::as_str).unwrap_or("");
                if let Err(reason) = resolve_non_root_under_home(home, raw) {
                    return (RiskLevel::Blocked, reason);
                }
                (
                    RiskLevel::Confirm,
                    "moving a path to trash requires confirmation".to_string(),
                )
            }
            "run_cli" => {
                let Some(program) = args.get("program").and_then(Value::as_str) else {
                    return (RiskLevel::Blocked, "missing program argument".to_string());
                };
                let cli_args: Vec<String> = match args.get("args") {
                    None => Vec::new(),
                    Some(Value::Array(items)) => {
                        let mut parsed = Vec::with_capacity(items.len());
                        for item in items {
                            let Some(s) = item.as_str() else {
                                return (
                                    RiskLevel::Blocked,
                                    "run_cli args elements must be strings".to_string(),
                                );
                            };
                            parsed.push(s.to_owned());
                        }
                        parsed
                    }
                    Some(_) => {
                        return (
                            RiskLevel::Blocked,
                            "run_cli args must be an array of strings".to_string(),
                        );
                    }
                };
                let cwd = match args.get("cwd") {
                    None => None,
                    Some(Value::String(s)) => Some(Path::new(s.as_str())),
                    Some(_) => {
                        return (
                            RiskLevel::Blocked,
                            "run_cli cwd argument must be a string".to_string(),
                        );
                    }
                };
                let decision = classify_cli_command(program, &cli_args, allowlist, home, cwd);
                (decision.risk, decision.reason)
            }
            other if TOOL_NAMES.contains(&other) => (RiskLevel::Safe, "safe v1 tool".to_string()),
            other => (RiskLevel::Blocked, format!("unknown tool: {other}")),
        }
    }

    /// Re-validates arguments and safety invariants, then executes `tool` via `ctx.backend`.
    pub fn execute(&self, tool: &str, args: &Value, ctx: &ToolContext<'_>) -> ToolResult {
        if let Err(err) = self.validate_args(tool, args) {
            return ToolResult::err(err.clone(), err);
        }

        match tool {
            "open_app" => {
                let name = str_arg(args, "name");
                from_backend(ctx.backend.open_app(name), &format!("Opened {name}"))
            }
            "close_app" => {
                let name = str_arg(args, "name");
                let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
                from_backend(
                    ctx.backend.close_app(name, force),
                    &format!("Closed {name}"),
                )
            }
            "list_running_apps" => match ctx.backend.list_running_apps() {
                Ok(apps) => {
                    let count = apps.len();
                    let out = apps
                        .into_iter()
                        .map(|a| match a.pid {
                            Some(pid) => format!("{} (pid {pid})", a.name),
                            None => a.name,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ToolResult::ok(format!("Found {count} running apps"), out)
                }
                Err(err) => ToolResult::err(err.to_string(), err.to_string()),
            },
            "set_volume" => {
                let Some(level) = args
                    .get("level_pct")
                    .and_then(json_as_u64_exact)
                    .filter(|&v| v <= 100)
                    .map(|v| v as u8)
                else {
                    return ToolResult::err(
                        "Invalid level_pct argument",
                        "level_pct must be an integer between 0 and 100",
                    );
                };
                from_backend(
                    ctx.backend.set_volume(level),
                    &format!("Volume set to {level}%"),
                )
            }
            "mute" => {
                let muted = args.get("muted").and_then(Value::as_bool).unwrap_or(false);
                let label = if muted {
                    "Muted audio"
                } else {
                    "Unmuted audio"
                };
                from_backend(ctx.backend.set_mute(muted), label)
            }
            "open_url" => {
                let url = str_arg(args, "url");
                if !is_http_or_https_url(url) {
                    return ToolResult::err(
                        "Rejected non-http/https URL",
                        "only http and https URLs are allowed",
                    );
                }
                from_backend(ctx.backend.open_url(url), &format!("Opened {url}"))
            }
            "web_search" => {
                let query = str_arg(args, "query");
                let url = format!("{DEFAULT_SEARCH_URL_PREFIX}{}", percent_encode(query));
                from_backend(
                    ctx.backend.open_url(&url),
                    &format!("Searched web for {query}"),
                )
            }
            "spotify_play_search" => {
                let query = str_arg(args, "query");
                let uri = format!("{SPOTIFY_SEARCH_URI_PREFIX}{}", percent_encode(query));
                from_backend(
                    ctx.backend.open_url(&uri),
                    &format!("Searched Spotify for {query}"),
                )
            }
            "ytmusic_search" => {
                let query = str_arg(args, "query");
                let url = format!("{YTMUSIC_SEARCH_URL_PREFIX}{}", percent_encode(query));
                from_backend(
                    ctx.backend.open_url(&url),
                    &format!("Searched YouTube Music for {query}"),
                )
            }
            "media_play_pause" => {
                let player = MediaPlayerTarget::from_args(args);
                from_backend(
                    ctx.backend.media_control(MediaAction::PlayPause, player),
                    "Toggled play/pause",
                )
            }
            "media_next" => {
                let player = MediaPlayerTarget::from_args(args);
                from_backend(
                    ctx.backend.media_control(MediaAction::Next, player),
                    "Skipped to next track",
                )
            }
            "media_previous" => {
                let player = MediaPlayerTarget::from_args(args);
                from_backend(
                    ctx.backend.media_control(MediaAction::Previous, player),
                    "Went to previous track",
                )
            }
            "media_now_playing" => {
                let player = MediaPlayerTarget::from_args(args);
                from_backend(
                    ctx.backend.media_control(MediaAction::NowPlaying, player),
                    "Checked current track",
                )
            }
            "open_folder" => {
                let raw = str_arg(args, "path");
                let resolved = match resolve_under_home(ctx.home, raw) {
                    Ok(p) => p,
                    Err(err) => return ToolResult::err(err.to_string(), err.to_string()),
                };
                from_backend(
                    ctx.backend.open_folder(&resolved),
                    &format!("Opened folder {raw}"),
                )
            }
            "find_files" => {
                let query = str_arg(args, "query");
                let raw_folder = args.get("folder").and_then(Value::as_str).unwrap_or(".");
                let resolved = match resolve_under_home(ctx.home, raw_folder) {
                    Ok(p) => p,
                    Err(err) => return ToolResult::err(err.to_string(), err.to_string()),
                };
                match ctx.backend.find_files(query, &resolved) {
                    Ok(paths) => {
                        let count = paths.len();
                        let out = paths
                            .into_iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n");
                        ToolResult::ok(format!("Found {count} matching files"), out)
                    }
                    Err(err) => ToolResult::err(err.to_string(), err.to_string()),
                }
            }
            "create_folder" => {
                let raw = str_arg(args, "path");
                let resolved = match resolve_under_home(ctx.home, raw) {
                    Ok(p) => p,
                    Err(err) => return ToolResult::err(err.to_string(), err.to_string()),
                };
                from_backend(
                    ctx.backend.create_folder(&resolved),
                    &format!("Created folder {raw}"),
                )
            }
            "rename_path" => {
                let raw_from = str_arg(args, "from");
                let raw_to = str_arg(args, "to");
                let from = match resolve_non_root_under_home(ctx.home, raw_from) {
                    Ok(p) => p,
                    Err(reason) => return ToolResult::err(reason.clone(), reason),
                };
                let to = match resolve_non_root_under_home(ctx.home, raw_to) {
                    Ok(p) => p,
                    Err(reason) => return ToolResult::err(reason.clone(), reason),
                };
                from_backend(
                    ctx.backend.rename_path(&from, &to),
                    &format!("Renamed {raw_from} to {raw_to}"),
                )
            }
            "move_to_trash" => {
                let raw = str_arg(args, "path");
                let resolved = match resolve_non_root_under_home(ctx.home, raw) {
                    Ok(p) => p,
                    Err(reason) => return ToolResult::err(reason.clone(), reason),
                };
                from_backend(
                    ctx.backend.move_to_trash(&resolved),
                    &format!("Moved {raw} to trash"),
                )
            }
            "vscode_open" => {
                let raw = str_arg(args, "path");
                let line = match args.get("line") {
                    None => None,
                    Some(v) => match json_as_u64_exact(v)
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|&n| n >= 1)
                    {
                        Some(n) => Some(n),
                        None => {
                            return ToolResult::err(
                                "Invalid line argument",
                                "line must be a positive integer",
                            );
                        }
                    },
                };
                let resolved = match resolve_under_home(ctx.home, raw) {
                    Ok(p) => p,
                    Err(err) => return ToolResult::err(err.to_string(), err.to_string()),
                };
                from_backend(
                    ctx.backend.vscode_open(&resolved, line),
                    &format!("Opened {raw} in VS Code"),
                )
            }
            "run_cli" => {
                let program = str_arg(args, "program");
                let cli_args: Vec<String> = args
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let raw_cwd = args.get("cwd").and_then(Value::as_str).unwrap_or(".");
                let cwd = match resolve_under_home(ctx.home, raw_cwd) {
                    Ok(p) => p,
                    Err(err) => return ToolResult::err(err.to_string(), err.to_string()),
                };
                let decision =
                    classify_cli_command(program, &cli_args, ctx.allowlist, ctx.home, Some(&cwd));
                if decision.risk == RiskLevel::Blocked {
                    return ToolResult::err(format!("Blocked command {program}"), decision.reason);
                }
                match ctx.backend.run_cli(program, &cli_args, &cwd) {
                    Ok(output) => {
                        let ok = output.exit_code == Some(0);
                        let combined = format!(
                            "exit_code={:?}\nstdout:\n{}\nstderr:\n{}",
                            output.exit_code, output.stdout, output.stderr
                        );
                        if ok {
                            ToolResult::ok(format!("Ran {program} successfully"), combined)
                        } else {
                            ToolResult::err(
                                format!("{program} exited with {:?}", output.exit_code),
                                combined,
                            )
                        }
                    }
                    Err(err) => ToolResult::err(err.to_string(), err.to_string()),
                }
            }
            other => ToolResult::err(
                format!("unknown tool: {other}"),
                format!("unknown tool: {other}"),
            ),
        }
    }
}

/// Validates that `url` uses `http://` or `https://` with a non-empty host and no control chars.
pub fn is_http_or_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_ascii_control())
    {
        return false;
    }

    let rest = if let Some(r) = strip_ascii_prefix(trimmed, "http://") {
        r
    } else if let Some(r) = strip_ascii_prefix(trimmed, "https://") {
        r
    } else {
        return false;
    };

    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    !rest[..host_end].is_empty()
}

fn strip_ascii_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() >= prefix.len()
        && input.is_char_boundary(prefix.len())
        && input[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&input[prefix.len()..])
    } else {
        None
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Truncates `text` to at most `max_bytes` bytes without splitting a UTF-8 code point.
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn resolve_non_root_under_home(home: &Path, raw: &str) -> Result<PathBuf, String> {
    let resolved = resolve_under_home(home, raw).map_err(|err| err.to_string())?;
    let canonical_home = std::fs::canonicalize(home).map_err(|err| err.to_string())?;
    if resolved == canonical_home {
        return Err("refusing to rename or trash the home directory root".to_string());
    }
    Ok(resolved)
}

fn json_as_u64_exact(value: &Value) -> Option<u64> {
    const MAX_U64_EXCLUSIVE_F64: f64 = 18_446_744_073_709_551_616.0; // 2^64
    if let Some(u) = value.as_u64() {
        return Some(u);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f.fract() == 0.0 && (0.0..MAX_U64_EXCLUSIVE_F64).contains(&f) {
        Some(f as u64)
    } else {
        None
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

fn from_backend(result: Result<String, BackendError>, summary: &str) -> ToolResult {
    match result {
        Ok(output) => ToolResult::ok(summary, output),
        Err(err) => ToolResult::err(err.to_string(), err.to_string()),
    }
}

fn media_player_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "player": {
                "type": "string",
                "enum": ["auto", "spotify", "browser", "ytmusic"]
            }
        },
        "additionalProperties": false
    })
}

fn tool_definitions() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "open_app",
            "Launch an installed desktop application by name.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        (
            "close_app",
            "Close a running application (force=true requires confirmation).",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "force": { "type": "boolean" }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        ),
        (
            "list_running_apps",
            "List currently running desktop applications.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        (
            "set_volume",
            "Set master system volume percentage (0-100).",
            json!({
                "type": "object",
                "properties": {
                    "level_pct": { "type": "integer", "minimum": 0, "maximum": 100 }
                },
                "required": ["level_pct"],
                "additionalProperties": false
            }),
        ),
        (
            "mute",
            "Mute or unmute master system audio.",
            json!({
                "type": "object",
                "properties": {
                    "muted": { "type": "boolean" }
                },
                "required": ["muted"],
                "additionalProperties": false
            }),
        ),
        (
            "open_url",
            "Open an http or https URL in the default browser.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "minLength": 1 }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
        ),
        (
            "web_search",
            "Search the web in the default browser.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        (
            "spotify_play_search",
            "Open a search query in Spotify.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        (
            "ytmusic_search",
            "Search YouTube Music in the default browser.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        (
            "media_play_pause",
            "Toggle play/pause on the active or selected media player.",
            media_player_schema(),
        ),
        (
            "media_next",
            "Skip to the next track on the active or selected media player.",
            media_player_schema(),
        ),
        (
            "media_previous",
            "Go to the previous track on the active or selected media player.",
            media_player_schema(),
        ),
        (
            "media_now_playing",
            "Report what is currently playing on the active or selected media player.",
            media_player_schema(),
        ),
        (
            "open_folder",
            "Open a folder inside the user's home directory.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1 }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        (
            "find_files",
            "Search for files by query inside a folder under home.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 },
                    "folder": { "type": "string", "minLength": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        (
            "create_folder",
            "Create a folder (and parents) inside the user's home directory.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1 }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        (
            "rename_path",
            "Rename a file or folder inside home (requires confirmation).",
            json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "minLength": 1 },
                    "to": { "type": "string", "minLength": 1 }
                },
                "required": ["from", "to"],
                "additionalProperties": false
            }),
        ),
        (
            "move_to_trash",
            "Move a file or folder inside home to the OS trash/recycle bin (requires confirmation).",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1 }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        (
            "vscode_open",
            "Open a file or folder inside home in VS Code, optionally at a line number.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1 },
                    "line": { "type": "integer", "minimum": 1 }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        (
            "run_cli",
            "Execute a command without a shell with cwd inside home (requires confirmation unless exact allowlist match).",
            json!({
                "type": "object",
                "properties": {
                    "program": { "type": "string", "minLength": 1 },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "cwd": { "type": "string", "minLength": 1 }
                },
                "required": ["program", "args"],
                "additionalProperties": false
            }),
        ),
    ]
}
