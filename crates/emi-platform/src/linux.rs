//! Linux desktop backend: MPRIS2 (`zbus`), `.desktop` entries, `wpctl`/`pactl`, `open`, `/proc`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use emi_core::{
    BackendError, CliOutput, DesktopBackend, InstalledApp, MediaAction, MediaPlayerTarget,
    RunningApp,
};
use freedesktop_desktop_entry::{default_paths, get_languages_from_env, DesktopEntry, Iter};
use zbus::fdo::DBusProxy;
use zbus::proxy::{Builder as ProxyBuilder, CacheProperties};
use zbus::{Connection, OwnedVariant};

use crate::cli_exec::{probe_path, run_cli_direct};
use crate::mpris::{select_mpris_player, MprisPlayerInfo};
use crate::trash::move_to_trash_native;
use crate::{find_files_bounded, is_allowed_open_url, spawn_detached};

const AUDIO_CMD_TIMEOUT: Duration = Duration::from_secs(5);
const CLI_CMD_TIMEOUT: Duration = Duration::from_secs(30);
const GRACEFUL_CLOSE_WAIT: Duration = Duration::from_millis(1500);
const MAX_RUNNING_APPS: usize = 200;
const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_IFACE: &str = "org.mpris.MediaPlayer2";
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

/// Native Linux implementation of [`DesktopBackend`].
#[derive(Debug, Default)]
pub struct LinuxPlatform;

impl LinuxPlatform {
    pub fn new() -> Self {
        Self
    }
}

impl DesktopBackend for LinuxPlatform {
    fn open_app(&self, name: &str) -> Result<String, BackendError> {
        let query = name.trim();
        if query.is_empty() {
            return Err(BackendError::new("application name must not be empty"));
        }

        let locales = get_languages_from_env();
        let entry = find_desktop_entry(query, &locales).ok_or_else(|| {
            BackendError::new(format!(
                "no installed .desktop application matched '{query}'"
            ))
        })?;
        let display_name = entry
            .name(&locales)
            .map(|c| c.into_owned())
            .unwrap_or_else(|| entry.appid.clone());

        launch_desktop_entry(&entry)?;
        Ok(format!("Launched {display_name} ({})", entry.appid))
    }

    fn close_app(&self, name: &str, force: bool) -> Result<String, BackendError> {
        let target = name.trim().to_ascii_lowercase();
        if target.is_empty() {
            return Err(BackendError::new("application name must not be empty"));
        }

        let self_pid = std::process::id();
        let pids = find_matching_pids(&target, self_pid);
        if pids.is_empty() {
            return Err(BackendError::new(format!(
                "no running process matched '{name}'"
            )));
        }

        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        let mut signaled = 0usize;
        for pid in &pids {
            if send_signal(*pid, signal) {
                signaled += 1;
            }
        }
        if signaled == 0 {
            return Err(BackendError::new(format!(
                "failed to send signal to '{name}'"
            )));
        }

        if !force {
            let deadline = Instant::now() + GRACEFUL_CLOSE_WAIT;
            while Instant::now() < deadline {
                if pids.iter().all(|pid| !proc_exists(*pid)) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let remaining = pids.iter().filter(|pid| proc_exists(**pid)).count();
            if remaining > 0 {
                return Ok(format!(
                    "Sent SIGTERM to {signaled} process(es) for '{name}' ({remaining} still exiting)"
                ));
            }
        }

        let kind = if force { "SIGKILL" } else { "SIGTERM" };
        Ok(format!(
            "Sent {kind} to {signaled} process(es) for '{name}'"
        ))
    }

    fn list_running_apps(&self) -> Result<Vec<RunningApp>, BackendError> {
        let mut apps = scan_proc_entries()
            .into_iter()
            .map(|(pid, name, _)| RunningApp {
                name,
                pid: Some(pid),
            })
            .collect::<Vec<_>>();
        apps.sort_by_key(|a| a.name.to_lowercase());
        apps.truncate(MAX_RUNNING_APPS);
        Ok(apps)
    }

    fn list_installed_apps(&self) -> Result<Vec<InstalledApp>, BackendError> {
        let locales = get_languages_from_env();
        let mut seen = HashSet::new();
        let mut apps = Vec::new();

        for path in Iter::new(default_paths()) {
            let Ok(entry) = DesktopEntry::from_path(&path, Some(&locales)) else {
                continue;
            };
            if !is_launchable_app(&entry) {
                continue;
            }
            let id = entry.appid.clone();
            if !seen.insert(id.clone()) {
                continue;
            }
            let name = entry
                .name(&locales)
                .map(|c| c.into_owned())
                .unwrap_or_else(|| id.clone());
            apps.push(InstalledApp { name, id });
        }

        apps.sort_by_key(|a| a.name.to_lowercase());
        Ok(apps)
    }

    fn set_volume(&self, level_pct: u8) -> Result<String, BackendError> {
        if level_pct > 100 {
            return Err(BackendError::new("volume must be between 0 and 100"));
        }
        let pct_arg = format!("{level_pct}%");
        run_audio_command(
            &["set-volume", "@DEFAULT_AUDIO_SINK@", &pct_arg],
            &["set-sink-volume", "@DEFAULT_SINK@", &pct_arg],
        )?;
        Ok(format!("Volume set to {level_pct}%"))
    }

    fn set_mute(&self, muted: bool) -> Result<String, BackendError> {
        let flag = if muted { "1" } else { "0" };
        run_audio_command(
            &["set-mute", "@DEFAULT_AUDIO_SINK@", flag],
            &["set-sink-mute", "@DEFAULT_SINK@", flag],
        )?;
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
        open::that_detached(url)
            .map_err(|err| BackendError::new(format!("failed to open '{url}': {err}")))?;
        Ok(format!("Opened {url}"))
    }

    fn media_control(
        &self,
        action: MediaAction,
        player: MediaPlayerTarget,
    ) -> Result<String, BackendError> {
        zbus::block_on(mpris_media_control(action, player))
    }

    fn open_folder(&self, path: &Path) -> Result<String, BackendError> {
        if !path.is_dir() {
            return Err(BackendError::new(format!(
                "path is not a directory: {}",
                path.display()
            )));
        }
        open::that_detached(path).map_err(|err| {
            BackendError::new(format!("failed to open folder '{}': {err}", path.display()))
        })?;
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
        let trashed = move_to_trash_native(path)?;
        Ok(format!(
            "Moved '{}' to '{}'",
            path.display(),
            trashed.display()
        ))
    }

    fn vscode_open(&self, path: &Path, line: Option<u32>) -> Result<String, BackendError> {
        let code_bin = probe_path("code")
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

fn is_launchable_app(entry: &DesktopEntry) -> bool {
    if entry.no_display() || entry.hidden() {
        return false;
    }
    matches!(entry.type_(), Some("Application") | None)
}

fn find_desktop_entry(query: &str, locales: &[String]) -> Option<DesktopEntry> {
    let needle = query.to_ascii_lowercase();
    let needle_stem = needle.strip_suffix(".desktop").unwrap_or(&needle);
    let mut best: Option<(u8, DesktopEntry)> = None;

    for path in Iter::new(default_paths()) {
        let Ok(entry) = DesktopEntry::from_path(&path, Some(locales)) else {
            continue;
        };
        if !is_launchable_app(&entry) {
            continue;
        }
        let id_lower = entry.appid.to_ascii_lowercase();
        let id_stem = id_lower.strip_suffix(".desktop").unwrap_or(&id_lower);
        let name_lower = entry
            .name(locales)
            .map(|c| c.to_ascii_lowercase())
            .unwrap_or_default();
        let wm_lower = entry
            .startup_wm_class()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        let score = if id_lower == needle || id_stem == needle_stem || name_lower == needle {
            3
        } else if wm_lower == needle_stem {
            2
        } else if name_lower.contains(&needle) || id_stem.contains(needle_stem) {
            1
        } else {
            0
        };

        if score == 0 {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, entry));
            if score == 3 {
                break;
            }
        }
    }

    best.map(|(_, entry)| entry)
}

/// Launches a `.desktop` entry via `gtk-launch` or `gio launch` with zero manual `Exec=` parsing.
fn launch_desktop_entry(entry: &DesktopEntry) -> Result<(), BackendError> {
    if let Some(gtk_launch) = probe_path("gtk-launch") {
        let id = entry.appid.trim();
        let args = vec![id.to_string()];
        if spawn_detached(&gtk_launch, &args).is_ok() {
            return Ok(());
        }
    }

    if let Some(gio) = probe_path("gio") {
        let args = vec!["launch".to_string(), entry.path.display().to_string()];
        return spawn_detached(&gio, &args);
    }

    Err(BackendError::new(
        "neither 'gtk-launch' nor 'gio' is available to launch .desktop entries",
    ))
}

fn run_audio_command(wpctl_args: &[&str], pactl_args: &[&str]) -> Result<(), BackendError> {
    let mut errors = Vec::new();
    if probe_path("wpctl").is_some() {
        let owned: Vec<String> = wpctl_args.iter().map(|s| (*s).to_string()).collect();
        match run_cli_direct("wpctl", &owned, Path::new("/"), AUDIO_CMD_TIMEOUT) {
            Ok(out) if out.exit_code == Some(0) => return Ok(()),
            Ok(out) => errors.push(format!("wpctl exited {:?}: {}", out.exit_code, out.stderr)),
            Err(err) => errors.push(err.to_string()),
        }
    }
    if probe_path("pactl").is_some() {
        let owned: Vec<String> = pactl_args.iter().map(|s| (*s).to_string()).collect();
        match run_cli_direct("pactl", &owned, Path::new("/"), AUDIO_CMD_TIMEOUT) {
            Ok(out) if out.exit_code == Some(0) => return Ok(()),
            Ok(out) => errors.push(format!("pactl exited {:?}: {}", out.exit_code, out.stderr)),
            Err(err) => errors.push(err.to_string()),
        }
    }
    if errors.is_empty() {
        Err(BackendError::new(
            "neither 'wpctl' nor 'pactl' was found on PATH",
        ))
    } else {
        Err(BackendError::new(errors.join("; ")))
    }
}

fn scan_proc_entries() -> Vec<(u32, String, Option<String>)> {
    let Ok(read_dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read_dir.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let proc_dir = entry.path();
        let Ok(cmdline) = fs::read(proc_dir.join("cmdline")) else {
            continue;
        };
        if cmdline.is_empty() {
            // Skip kernel threads.
            continue;
        }
        let comm = fs::read_to_string(proc_dir.join("comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if comm.is_empty() {
            continue;
        }
        let exe_name = cmdline
            .split(|b| *b == 0)
            .next()
            .filter(|slice| !slice.is_empty())
            .and_then(|slice| {
                let first = String::from_utf8_lossy(slice);
                Path::new(first.as_ref())
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            });
        out.push((pid, comm, exe_name));
    }
    out
}

fn find_matching_pids(target_lower: &str, self_pid: u32) -> Vec<u32> {
    scan_proc_entries()
        .into_iter()
        .filter(|(pid, comm, exe_name)| {
            if *pid == self_pid {
                return false;
            }
            comm.eq_ignore_ascii_case(target_lower)
                || exe_name
                    .as_deref()
                    .is_some_and(|exe| exe.eq_ignore_ascii_case(target_lower))
        })
        .map(|(pid, _, _)| pid)
        .collect()
}

fn proc_exists(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[allow(unsafe_code)]
fn send_signal(pid: u32, signal: i32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    // SAFETY: `raw_pid` is strictly positive (never 0 or -1 process-group broadcast), and `signal` is SIGTERM or SIGKILL.
    unsafe { libc::kill(raw_pid, signal) == 0 }
}

async fn mpris_media_control(
    action: MediaAction,
    target: MediaPlayerTarget,
) -> Result<String, BackendError> {
    let conn = Connection::session()
        .await
        .map_err(|err| BackendError::new(format!("failed to connect to session D-Bus: {err}")))?;
    let dbus = DBusProxy::new(&conn)
        .await
        .map_err(|err| BackendError::new(format!("failed to create DBusProxy: {err}")))?;
    let names = dbus
        .list_names()
        .await
        .map_err(|err| BackendError::new(format!("failed to list D-Bus names: {err}")))?;

    let mut players = Vec::new();
    for owned_name in names {
        let bus_name = owned_name.as_str().to_string();
        if !bus_name.starts_with(MPRIS_PREFIX) {
            continue;
        }
        if let Some(info) = query_mpris_player(&conn, &bus_name).await {
            players.push(info);
        }
    }

    let Some(selected) = select_mpris_player(&players, target) else {
        return Err(BackendError::new("no active MPRIS2 media player found"));
    };

    if action == MediaAction::NowPlaying {
        return Ok(selected.format_now_playing());
    }

    let method = match action {
        MediaAction::PlayPause => "PlayPause",
        MediaAction::Next => "Next",
        MediaAction::Previous => "Previous",
        MediaAction::NowPlaying => unreachable!(),
    };

    let proxy: zbus::Proxy<'_> = ProxyBuilder::new(&conn)
        .destination(selected.bus_name.clone())
        .path(MPRIS_PATH)
        .interface(MPRIS_PLAYER_IFACE)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|err| BackendError::new(format!("failed to bind MPRIS player proxy: {err}")))?;

    proxy
        .call_method(method, &())
        .await
        .map_err(|err| BackendError::new(format!("MPRIS {method} failed: {err}")))?;
    Ok(format!("{method} sent to {}", selected.bus_name))
}

async fn query_mpris_player(conn: &Connection, bus_name: &str) -> Option<MprisPlayerInfo> {
    let root_proxy: zbus::Proxy<'_> = ProxyBuilder::new(conn)
        .destination(bus_name.to_string())
        .path(MPRIS_PATH)
        .interface(MPRIS_IFACE)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    let identity: String = root_proxy
        .get_property("Identity")
        .await
        .unwrap_or_default();

    let player_proxy: zbus::Proxy<'_> = ProxyBuilder::new(conn)
        .destination(bus_name.to_string())
        .path(MPRIS_PATH)
        .interface(MPRIS_PLAYER_IFACE)
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;

    let playback_status: String = player_proxy
        .get_property("PlaybackStatus")
        .await
        .unwrap_or_default();
    let mut metadata: HashMap<String, OwnedVariant> = player_proxy
        .get_property("Metadata")
        .await
        .unwrap_or_default();

    let title = metadata
        .remove("xesam:title")
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default();
    let artist = metadata
        .remove("xesam:artist")
        .and_then(|v| {
            Vec::<String>::try_from(v.try_clone().ok()?)
                .ok()
                .map(|items| items.join(", "))
                .or_else(|| String::try_from(v).ok())
        })
        .unwrap_or_default();

    Some(MprisPlayerInfo {
        bus_name: bus_name.to_string(),
        identity,
        playback_status,
        title,
        artist,
    })
}
