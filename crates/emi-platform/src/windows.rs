//! Windows desktop backend: GSMTC on MTA thread, Start Menu `.lnk` + AppX, `ShellExecuteW`,
//! `EnumWindows` + `WM_CLOSE` -> `TerminateProcess`, and `IAudioEndpointVolume`.

#![allow(unsafe_code)]

use std::collections::HashSet;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use emi_core::{
    BackendError, CliOutput, DesktopBackend, InstalledApp, MediaAction, MediaPlayerTarget,
    RunningApp,
};
use windows::core::{Interface, PCWSTR};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_ALL,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL, WM_CLOSE,
};

use crate::cli_exec::{probe_path, run_cli_direct, run_cli_direct_capped};
use crate::mpris::{select_mpris_player, MprisPlayerInfo};
use crate::trash::move_to_trash_native;
use crate::{find_files_bounded, is_allowed_open_url, spawn_detached};

const CLI_CMD_TIMEOUT: Duration = Duration::from_secs(30);
const START_APPS_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_CLOSE_WAIT: Duration = Duration::from_millis(1500);
const MAX_RUNNING_APPS: usize = 200;

/// Native Windows implementation of [`DesktopBackend`].
#[derive(Debug, Default)]
pub struct WindowsPlatform;

impl WindowsPlatform {
    pub fn new() -> Self {
        Self
    }
}

struct ComGuard(bool);

impl ComGuard {
    fn init_mta() -> Self {
        // SAFETY: Initializing COM MTA for the current worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // `CoUninitialize` must be called only if `CoInitializeEx` returned S_OK or S_FALSE.
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Paired with a successful `CoInitializeEx` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn path_to_wide_null(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

impl DesktopBackend for WindowsPlatform {
    fn open_app(&self, name: &str) -> Result<String, BackendError> {
        let query = name.trim();
        if query.is_empty() {
            return Err(BackendError::new("application name must not be empty"));
        }

        let needle = query.to_ascii_lowercase();
        if let Some(lnk) = find_start_menu_shortcut(&needle) {
            let target = resolve_shortcut_target(&lnk).unwrap_or(lnk);
            shell_execute_open(&target.display().to_string())?;
            return Ok(format!("Launched {}", target.display()));
        }

        if let Some(aumid) = find_appx_aumid(&needle) {
            let explorer = probe_path("explorer.exe")
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\explorer.exe"));
            let shell_target = format!(r"shell:AppsFolder\{aumid}");
            spawn_detached(&explorer, &[shell_target])?;
            return Ok(format!("Launched AppX {aumid}"));
        }

        Err(BackendError::new(format!(
            "no Start Menu shortcut or AppX app matched '{query}'"
        )))
    }

    fn close_app(&self, name: &str, force: bool) -> Result<String, BackendError> {
        let target = name.trim().to_ascii_lowercase();
        if target.is_empty() {
            return Err(BackendError::new("application name must not be empty"));
        }
        let target_exe = if target.ends_with(".exe") {
            target.clone()
        } else {
            format!("{target}.exe")
        };

        let self_pid = std::process::id();
        let pids: Vec<u32> = list_win32_processes()?
            .into_iter()
            .filter(|(pid, exe)| {
                if *pid == self_pid {
                    return false;
                }
                let lower = exe.to_ascii_lowercase();
                lower == target || lower == target_exe
            })
            .map(|(pid, _)| pid)
            .collect();

        if pids.is_empty() {
            return Err(BackendError::new(format!(
                "no running process matched '{name}'"
            )));
        }

        for pid in &pids {
            post_wm_close_to_pid(*pid);
        }

        if !force {
            let deadline = Instant::now() + GRACEFUL_CLOSE_WAIT;
            while Instant::now() < deadline {
                if pids.iter().all(|pid| !is_pid_running(*pid)) {
                    return Ok(format!("Closed {} process(es) for '{name}'", pids.len()));
                }
                thread::sleep(Duration::from_millis(50));
            }
            return Ok(format!(
                "Sent WM_CLOSE to {} process(es) for '{name}'",
                pids.len()
            ));
        }

        let mut terminated = 0usize;
        for pid in &pids {
            if terminate_pid(*pid) {
                terminated += 1;
            }
        }
        Ok(format!(
            "Force-closed {terminated}/{} process(es) for '{name}'",
            pids.len()
        ))
    }

    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError> {
        let mut apps: Vec<RunningApp> = list_win32_processes()?
            .into_iter()
            .map(|(pid, name)| RunningApp {
                name,
                pid: Some(pid),
            })
            .collect();
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps.truncate(MAX_RUNNING_APPS);
        Ok(apps)
    }

    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError> {
        let mut seen = HashSet::new();
        let mut apps = Vec::new();

        for lnk in collect_start_menu_shortcuts() {
            let name = lnk
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let id = lnk.display().to_string();
            if seen.insert(name.to_ascii_lowercase()) {
                apps.push(InstalledApp { name, id });
            }
        }

        for app in list_appx_apps() {
            if seen.insert(app.name.to_ascii_lowercase()) {
                apps.push(app);
            }
        }

        apps.sort_by_key(|a| a.name.to_lowercase());
        Ok(apps)
    }

    fn set_volume(&self, level_pct: u8) -> Result<String, BackendError> {
        if level_pct > 100 {
            return Err(BackendError::new("volume must be between 0 and 100"));
        }
        let scalar = f32::from(level_pct) / 100.0;
        with_endpoint_volume(|endpoint| {
            // SAFETY: Valid COM interface pointer on MTA thread; null event context pointer is permitted.
            unsafe { endpoint.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) }
                .map_err(|err| BackendError::new(format!("SetMasterVolumeLevelScalar: {err}")))
        })?;
        Ok(format!("Volume set to {level_pct}%"))
    }

    fn set_mute(&self, muted: bool) -> Result<String, BackendError> {
        with_endpoint_volume(|endpoint| {
            // SAFETY: Valid COM interface pointer on MTA thread; null event context pointer is permitted.
            unsafe { endpoint.SetMute(muted, std::ptr::null()) }
                .map_err(|err| BackendError::new(format!("SetMute: {err}")))
        })?;
        Ok(if muted {
            "Audio muted".to_string()
        } else {
            "Audio unmuted".to_string()
        })
    }

    fn open_url(&self, url: &str) -> Result<String, BackendError> {
        if !is_allowed_open_url(url) {
            return Err(BackendError::new(
                "only http, https, and spotify: URLs are allowed",
            ));
        }
        shell_execute_open(url)?;
        Ok(format!("Opened {url}"))
    }

    fn media_control(
        &self,
        action: MediaAction,
        player: MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        // Execute WinRT GSMTC on a dedicated MTA worker thread to avoid STA deadlocks.
        thread::spawn(move || gsmtc_media_control(action, player))
            .join()
            .map_err(|_| BackendError::new("GSMTC worker thread panicked"))?
    }

    fn open_folder(&self, path: &Path) -> Result<String, BackendError> {
        let wide = path_to_wide_null(path);
        let op = to_wide_null("open");
        // SAFETY: Null-terminated UTF-16 buffers live for the duration of ShellExecuteW.
        let rc = unsafe {
            ShellExecuteW(
                None,
                PCWSTR::from_raw(op.as_ptr()),
                PCWSTR::from_raw(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (rc.0 as isize) <= 32 {
            return Err(BackendError::new(format!(
                "ShellExecuteW failed for folder '{}' (code {})",
                path.display(),
                rc.0 as isize
            )));
        }
        Ok(format!("Opened folder {}", path.display()))
    }

    fn find_files(&self, query: &str, folder: &Path) -> Result<Vec<PathBuf>, BackendError> {
        find_files_bounded(query, folder)
    }

    fn create_folder(&self, path: &Path) -> Result<String, BackendError> {
        fs::create_dir_all(path).map_err(|err| {
            BackendError::new(format!(
                "failed to create folder '{}': {err}",
                path.display()
            ))
        })?;
        Ok(format!("Created folder {}", path.display()))
    }

    fn rename_path(&self, from: &Path, to: &Path) -> Result<String, BackendError> {
        fs::rename(from, to).map_err(|err| {
            BackendError::new(format!(
                "failed to rename '{}' to '{}': {err}",
                from.display(),
                to.display()
            ))
        })?;
        Ok(format!("Renamed {} to {}", from.display(), to.display()))
    }

    fn move_to_trash(&self, path: &Path) -> Result<String, BackendError> {
        move_to_trash_native(path)?;
        Ok(format!("Moved '{}' to Recycle Bin", path.display()))
    }

    fn vscode_open(&self, path: &Path, line: Option<u32>) -> Result<String, BackendError> {
        let code_bin = probe_path("code")
            .or_else(|| probe_path("code.cmd"))
            .ok_or_else(|| BackendError::new("VS Code CLI ('code') was not found on PATH"))?;
        let args = match line {
            Some(line_no) => vec![
                "--goto".to_string(),
                format!("{}:{line_no}", path.display()),
            ],
            None => vec![path.display().to_string()],
        };
        spawn_detached(&code_bin, &args)?;
        Ok(format!("Opened {} in VS Code", path.display()))
    }

    fn run_cli(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CliOutput, BackendError> {
        run_cli_direct(program, args, cwd, CLI_CMD_TIMEOUT).map_err(Into::into)
    }
}

fn shell_execute_open(target: &str) -> Result<(), BackendError> {
    let op = to_wide_null("open");
    let file = to_wide_null(target);
    // SAFETY: Null-terminated UTF-16 buffers outlive ShellExecuteW.
    let rc = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::from_raw(op.as_ptr()),
            PCWSTR::from_raw(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (rc.0 as isize) <= 32 {
        return Err(BackendError::new(format!(
            "ShellExecuteW failed for '{target}' (code {})",
            rc.0 as isize
        )));
    }
    Ok(())
}

fn with_endpoint_volume<F, T>(f: F) -> Result<T, BackendError>
where
    F: FnOnce(&IAudioEndpointVolume) -> Result<T, BackendError>,
{
    let _com = ComGuard::init_mta();
    // SAFETY: COM is initialized on the current thread; standard MMDeviceEnumerator activation.
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
    .map_err(|err| BackendError::new(format!("CoCreateInstance MMDeviceEnumerator: {err}")))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|err| BackendError::new(format!("GetDefaultAudioEndpoint: {err}")))?;
    let endpoint: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|err| BackendError::new(format!("Activate IAudioEndpointVolume: {err}")))?;
    f(&endpoint)
}

fn gsmtc_media_control(
    action: MediaAction,
    target: MediaPlayerTarget,
) -> Result<String, BackendError> {
    let _com = ComGuard::init_mta();
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .map_err(|err| BackendError::new(format!("GSMTC RequestAsync failed: {err}")))?
        .join()
        .map_err(|err| BackendError::new(format!("GSMTC RequestAsync join failed: {err}")))?;

    let sessions = manager
        .GetSessions()
        .map_err(|err| BackendError::new(format!("GSMTC GetSessions failed: {err}")))?;
    let count = sessions
        .Size()
        .map_err(|err| BackendError::new(format!("GSMTC Size failed: {err}")))?;

    let mut infos = Vec::new();
    let mut handle_list = Vec::new();
    for idx in 0..count {
        let Ok(session) = sessions.GetAt(idx) else {
            continue;
        };
        let bus_name = session
            .SourceAppUserModelId()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let playback_status = session
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map(|st| match st {
                GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => "Playing",
                GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => "Paused",
                GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped => "Stopped",
                _ => "Unknown",
            })
            .unwrap_or("Unknown")
            .to_string();
        let (title, artist) = session
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.join())
            .map(|props| {
                let t = props
                    .Title()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                let a = props
                    .Artist()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                (t, a)
            })
            .unwrap_or_default();
        infos.push(MprisPlayerInfo {
            bus_name: bus_name.clone(),
            identity: bus_name,
            playback_status,
            title,
            artist,
        });
        handle_list.push(session);
    }

    let Some(selected) = select_mpris_player(&infos, target) else {
        return Err(BackendError::new("no active Windows media session found"));
    };
    if action == MediaAction::NowPlaying {
        return Ok(selected.format_now_playing());
    }

    let idx = infos
        .iter()
        .position(|p| {
            p.bus_name == selected.bus_name
                && p.playback_status == selected.playback_status
                && p.title == selected.title
                && p.artist == selected.artist
        })
        .ok_or_else(|| BackendError::new("selected GSMTC session disappeared"))?;
    let session = &handle_list[idx];
    let ok = match action {
        MediaAction::PlayPause => session.TryTogglePlayPauseAsync().and_then(|op| op.join()),
        MediaAction::Next => session.TrySkipNextAsync().and_then(|op| op.join()),
        MediaAction::Previous => session.TrySkipPreviousAsync().and_then(|op| op.join()),
        MediaAction::NowPlaying => unreachable!(),
    }
    .map_err(|err| BackendError::new(format!("GSMTC action failed: {err}")))?;

    if ok {
        Ok(format!("Sent {action:?} to {}", selected.bus_name))
    } else {
        Err(BackendError::new(format!(
            "GSMTC rejected {action:?} for {}",
            selected.bus_name
        )))
    }
}

fn collect_start_menu_shortcuts() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(app_data) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(app_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
        roots.push(PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    let mut out = Vec::new();
    for root in roots {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                {
                    out.push(path);
                }
            }
        }
    }
    out
}

fn find_start_menu_shortcut(needle_lower: &str) -> Option<PathBuf> {
    let mut partial = None;
    for path in collect_start_menu_shortcuts() {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if stem == needle_lower {
            return Some(path);
        }
        if partial.is_none() && stem.contains(needle_lower) {
            partial = Some(path);
        }
    }
    partial
}

fn resolve_shortcut_target(lnk_path: &Path) -> Option<PathBuf> {
    let _com = ComGuard::init_mta();
    // SAFETY: COM is initialized; ShellLink implements IShellLinkW and IPersistFile.
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let persist: IPersistFile = link.cast().ok()?;
    let wide = path_to_wide_null(lnk_path);
    unsafe { persist.Load(PCWSTR::from_raw(wide.as_ptr()), STGM_READ) }.ok()?;

    let mut buf = [0u16; 260];
    unsafe { link.GetPath(&mut buf, std::ptr::null_mut(), 0) }.ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
}

fn list_appx_apps() -> Vec<InstalledApp> {
    let args = vec![
        "-NoProfile".to_string(),
        "-Command".to_string(),
        "Get-StartApps | ForEach-Object { \"$($_.Name)`t$($_.AppID)\" }".to_string(),
    ];
    let Ok(out) = run_cli_direct_capped(
        "powershell",
        &args,
        Path::new(r"C:\"),
        START_APPS_TIMEOUT,
        64 * 1024,
    ) else {
        return Vec::new();
    };
    if out.exit_code != Some(0) {
        return Vec::new();
    }
    out.stdout
        .lines()
        .filter_map(|line| {
            let (name, id) = line.split_once('\t')?;
            let name = name.trim();
            let id = id.trim();
            (!name.is_empty() && !id.is_empty()).then(|| InstalledApp {
                name: name.to_string(),
                id: id.to_string(),
            })
        })
        .collect()
}

fn find_appx_aumid(needle_lower: &str) -> Option<String> {
    let mut partial = None;
    for app in list_appx_apps() {
        let name = app.name.to_ascii_lowercase();
        let id = app.id.to_ascii_lowercase();
        if name == needle_lower || id == needle_lower {
            return Some(app.id);
        }
        if partial.is_none() && name.contains(needle_lower) {
            partial = Some(app.id);
        }
    }
    partial
}

fn list_win32_processes() -> Result<Vec<(u32, String)>, BackendError> {
    // SAFETY: Standard Toolhelp32 process snapshot; handle is closed before returning.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|err| BackendError::new(format!("CreateToolhelp32Snapshot failed: {err}")))?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    let mut out = Vec::new();
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while has_entry {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if !name.is_empty() {
            out.push((entry.th32ProcessID, name));
        }
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    Ok(out)
}

fn post_wm_close_to_pid(target_pid: u32) {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let target = lparam.0 as u32;
        let mut window_pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut window_pid)) };
        if window_pid == target {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        true.into()
    }

    // SAFETY: `target_pid` fits in `LPARAM`; callback only inspects PID and posts `WM_CLOSE`.
    let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM(target_pid as isize)) };
}

fn is_pid_running(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return false;
    };
    let wait = unsafe { WaitForSingleObject(handle, 0) };
    let _ = unsafe { CloseHandle(handle) };
    wait != WAIT_OBJECT_0
}

fn terminate_pid(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }) else {
        return false;
    };
    let ok = unsafe { TerminateProcess(handle, 1) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    ok
}
