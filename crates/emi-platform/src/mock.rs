//! In-memory recording [`DesktopBackend`] for unit and integration tests.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use emi_core::{
    BackendError, CliOutput, DesktopBackend, InstalledApp, MediaAction, MediaPlayerTarget,
    RunningApp,
};

/// Recorded invocation made against [`MockPlatform`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockCall {
    OpenApp {
        name: String,
    },
    CloseApp {
        name: String,
        force: bool,
    },
    ListRunningApps,
    ListInstalledApps,
    SetVolume {
        level_pct: u8,
    },
    SetMute {
        muted: bool,
    },
    OpenUrl {
        url: String,
    },
    MediaControl {
        action: MediaAction,
        player: MediaPlayerTarget,
    },
    OpenFolder {
        path: PathBuf,
    },
    FindFiles {
        query: String,
        folder: PathBuf,
    },
    CreateFolder {
        path: PathBuf,
    },
    RenamePath {
        from: PathBuf,
        to: PathBuf,
    },
    MoveToTrash {
        path: PathBuf,
    },
    VscodeOpen {
        path: PathBuf,
        line: Option<u32>,
    },
    RunCli {
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
}

#[derive(Debug)]
struct MockState {
    calls: Vec<MockCall>,
    installed_apps: Vec<InstalledApp>,
    running_apps: Vec<RunningApp>,
    media_status: String,
    found_files: Vec<PathBuf>,
    cli_output: CliOutput,
    volume: Option<u8>,
    muted: Option<bool>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            calls: Vec::new(),
            installed_apps: Vec::new(),
            running_apps: Vec::new(),
            media_status: "Stopped".to_string(),
            found_files: Vec::new(),
            cli_output: CliOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            },
            volume: None,
            muted: None,
        }
    }
}

/// Scriptable mock [`DesktopBackend`] that records every call for assertions.
#[derive(Debug, Default)]
pub struct MockPlatform {
    state: Mutex<MockState>,
}

impl MockPlatform {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_installed_apps(self, apps: Vec<InstalledApp>) -> Self {
        self.lock().installed_apps = apps;
        self
    }

    pub fn with_running_apps(self, apps: Vec<RunningApp>) -> Self {
        self.lock().running_apps = apps;
        self
    }

    pub fn with_media_status(self, status: impl Into<String>) -> Self {
        self.lock().media_status = status.into();
        self
    }

    pub fn with_found_files(self, files: Vec<PathBuf>) -> Self {
        self.lock().found_files = files;
        self
    }

    pub fn with_cli_output(self, output: CliOutput) -> Self {
        self.lock().cli_output = output;
        self
    }

    pub fn calls(&self) -> Vec<MockCall> {
        self.lock().calls.clone()
    }

    pub fn clear_calls(&self) {
        self.lock().calls.clear();
    }

    pub fn volume(&self) -> Option<u8> {
        self.lock().volume
    }

    pub fn muted(&self) -> Option<bool> {
        self.lock().muted
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MockState> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }
}

impl DesktopBackend for MockPlatform {
    fn open_app(&self, name: &str) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::OpenApp {
            name: name.to_string(),
        });
        Ok(format!("Opened {name}"))
    }

    fn close_app(&self, name: &str, force: bool) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::CloseApp {
            name: name.to_string(),
            force,
        });
        Ok(format!("Closed {name} (force={force})"))
    }

    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::ListRunningApps);
        Ok(state.running_apps.clone())
    }

    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::ListInstalledApps);
        Ok(state.installed_apps.clone())
    }

    fn set_volume(&self, level_pct: u8) -> Result<String, BackendError> {
        if level_pct > 100 {
            return Err(BackendError::new("volume must be between 0 and 100"));
        }
        let mut state = self.lock();
        state.calls.push(MockCall::SetVolume { level_pct });
        state.volume = Some(level_pct);
        Ok(format!("Volume set to {level_pct}%"))
    }

    fn set_mute(&self, muted: bool) -> Result<String, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::SetMute { muted });
        state.muted = Some(muted);
        Ok(if muted {
            "Audio muted".to_string()
        } else {
            "Audio unmuted".to_string()
        })
    }

    fn open_url(&self, url: &str) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::OpenUrl {
            url: url.to_string(),
        });
        Ok(format!("Opened {url}"))
    }

    fn media_control(
        &self,
        action: MediaAction,
        player: MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::MediaControl { action, player });
        match action {
            MediaAction::NowPlaying => Ok(state.media_status.clone()),
            MediaAction::PlayPause => Ok("Toggled play/pause".to_string()),
            MediaAction::Next => Ok("Skipped to next track".to_string()),
            MediaAction::Previous => Ok("Went to previous track".to_string()),
        }
    }

    fn open_folder(&self, path: &Path) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::OpenFolder {
            path: path.to_path_buf(),
        });
        Ok(format!("Opened folder {}", path.display()))
    }

    fn find_files(&self, query: &str, folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::FindFiles {
            query: query.to_string(),
            folder: folder.to_path_buf(),
        });
        Ok(state.found_files.clone())
    }

    fn create_folder(&self, path: &Path) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::CreateFolder {
            path: path.to_path_buf(),
        });
        Ok(format!("Created folder {}", path.display()))
    }

    fn rename_path(&self, from: &Path, to: &Path) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::RenamePath {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        });
        Ok(format!("Renamed {} to {}", from.display(), to.display()))
    }

    fn move_to_trash(&self, path: &Path) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::MoveToTrash {
            path: path.to_path_buf(),
        });
        Ok(format!("Trashed {}", path.display()))
    }

    fn vscode_open(&self, path: &Path, line: Option<u32>) -> Result<String, BackendError> {
        self.lock().calls.push(MockCall::VscodeOpen {
            path: path.to_path_buf(),
            line,
        });
        Ok(format!("Opened {} in VS Code", path.display()))
    }

    fn run_cli(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CliOutput, BackendError> {
        let mut state = self.lock();
        state.calls.push(MockCall::RunCli {
            program: program.to_string(),
            args: args.to_vec(),
            cwd: cwd.to_path_buf(),
        });
        Ok(state.cli_output.clone())
    }
}
