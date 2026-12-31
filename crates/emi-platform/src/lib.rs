//! Cross-platform desktop control backends for Agemir Assistant ("Emi").

pub mod cli_exec;
pub mod mock;
pub mod mpris;
pub mod trash;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub mod windows;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use emi_core::{is_http_or_https_url, BackendError, DesktopBackend};

pub use cli_exec::{probe_path, run_cli_direct};
pub use mock::{MockCall, MockPlatform};
pub use mpris::{select_mpris_player, select_mpris_player_index, MprisPlayerInfo};
pub use trash::move_to_trash_native;

#[cfg(target_os = "linux")]
pub use trash::move_to_trash_in;

/// Error returned by platform backend helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformError(pub String);

impl PlatformError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PlatformError {}

impl From<PlatformError> for BackendError {
    fn from(err: PlatformError) -> Self {
        BackendError::new(err.0)
    }
}

impl From<String> for PlatformError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for PlatformError {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

/// Returns the native [`DesktopBackend`] for the current operating system.
pub fn native_platform() -> Box<dyn DesktopBackend> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxPlatform::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Box::new(UnsupportedPlatform)
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn is_allowed_open_url(url: &str) -> bool {
    if is_http_or_https_url(url) {
        return true;
    }
    let trimmed = url.trim();
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_ascii_control())
    {
        return false;
    }
    trimmed.len() > "spotify:".len()
        && trimmed.is_char_boundary("spotify:".len())
        && trimmed[.."spotify:".len()].eq_ignore_ascii_case("spotify:")
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn find_files_bounded(query: &str, folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
    const MAX_DEPTH: usize = 6;
    const MAX_VISITED: usize = 10_000;
    const MAX_RESULTS: usize = 50;

    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Err(BackendError::new("search query must not be empty"));
    }

    let mut results = Vec::new();
    let mut visited = 0usize;
    let mut stack = vec![(folder.to_path_buf(), 0usize)];

    while let Some((dir, depth)) = stack.pop() {
        if results.len() >= MAX_RESULTS || visited >= MAX_VISITED {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if results.len() >= MAX_RESULTS || visited >= MAX_VISITED {
                break;
            }
            visited += 1;

            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }

            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.contains(&needle) {
                results.push(path.clone());
            }
            if file_type.is_dir() && depth < MAX_DEPTH {
                stack.push((path, depth + 1));
            }
        }
    }

    results.sort();
    Ok(results)
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn spawn_detached(program: &Path, args: &[String]) -> Result<(), BackendError> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| BackendError::new(format!("failed to launch {}: {err}", program.display())))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
struct UnsupportedPlatform;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
impl DesktopBackend for UnsupportedPlatform {
    fn open_app(&self, _name: &str) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn close_app(&self, _name: &str, _force: bool) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn list_running_apps(&self) -> Result<Vec<emi_core::RunningApp>, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn list_installed_apps(&self) -> Result<Vec<emi_core::InstalledApp>, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn set_volume(&self, _level_pct: u8) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn set_mute(&self, _muted: bool) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn open_url(&self, _url: &str) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn media_control(
        &self,
        _action: emi_core::MediaAction,
        _player: emi_core::MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn open_folder(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn find_files(&self, _query: &str, _folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn create_folder(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn rename_path(&self, _from: &Path, _to: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn move_to_trash(&self, _path: &Path) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn vscode_open(&self, _path: &Path, _line: Option<u32>) -> Result<String, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
    fn run_cli(
        &self,
        _program: &str,
        _args: &[String],
        _cwd: &Path,
    ) -> Result<emi_core::CliOutput, BackendError> {
        Err(BackendError::new("unsupported platform"))
    }
}
