//! Tauri 2 listener daemon, single-instance router, tray controller, and IPC bridge.

pub mod agent_runner;
pub mod commands;
pub mod downloader;
pub mod i18n;
pub mod tray;

use emi_core::{AppConfig, Language};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use crate::commands::{AppPaths, DaemonState, StateEventPayload, EVENT_STATE};
use crate::i18n::tray_labels;
use crate::tray::{setup_tray, update_tray, TrayState};

/// Parsed startup or secondary-instance CLI flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CliFlags {
    pub mute: bool,
    pub kill: bool,
    pub settings: bool,
    pub simulate: bool,
}

/// Parses recognized daemon flags without echoing unknown arguments.
pub fn parse_cli_flags(args: &[String]) -> CliFlags {
    let mut flags = CliFlags::default();
    for arg in args {
        match arg.as_str() {
            "--mute" => flags.mute = true,
            "--kill" => flags.kill = true,
            "--settings" => flags.settings = true,
            "--simulate" => flags.simulate = true,
            _ => {}
        }
    }
    flags
}

/// Shows and focuses the main settings/wizard window.
pub fn show_settings_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Sets mute state explicitly, updating tray icon/menu and emitting `emi:state`.
pub fn apply_mute(app: &AppHandle, muted: bool) -> bool {
    let state = app.state::<DaemonState>();
    apply_mute_with_state(app, &state, muted)
}

pub(crate) fn apply_mute_with_state(app: &AppHandle, state: &DaemonState, muted: bool) -> bool {
    let (lang, tray_state, simulate) = {
        let Ok(mut inner) = state.inner.lock() else {
            return muted;
        };
        inner.muted = muted;
        inner.tray_state = if muted {
            TrayState::Muted
        } else if inner.active_agent.is_some() {
            TrayState::Acting
        } else {
            TrayState::Idle
        };
        (inner.language, inner.tray_state, inner.simulate)
    };
    update_tray(app, lang, tray_state, muted);
    let _ = app.emit(
        EVENT_STATE,
        StateEventPayload {
            state: tray_state,
            muted,
            simulate,
        },
    );
    muted
}

/// Toggles microphone mute state and emits `emi:state`.
pub fn toggle_mute(app: &AppHandle) -> bool {
    let current = {
        let state = app.state::<DaemonState>();
        state.inner.lock().map(|g| g.muted).unwrap_or(false)
    };
    apply_mute(app, !current)
}

/// Kills and reaps any active `emi-agent` sidecar process outside the state mutex.
pub fn kill_agent(app: &AppHandle) -> bool {
    let state = app.state::<DaemonState>();
    kill_agent_with_state(app, &state)
}

pub(crate) fn kill_agent_with_state(app: &AppHandle, state: &DaemonState) -> bool {
    let (runner, lang, tray_state, muted, simulate) = {
        let Ok(mut inner) = state.inner.lock() else {
            return false;
        };
        let runner = inner.active_agent.take();
        inner.pending_confirm = None;
        inner.tray_state = if inner.muted {
            TrayState::Muted
        } else {
            TrayState::Idle
        };
        (
            runner,
            inner.language,
            inner.tray_state,
            inner.muted,
            inner.simulate,
        )
    };

    let killed = if let Some(mut child) = runner {
        child.kill_and_reap();
        true
    } else {
        false
    };

    update_tray(app, lang, tray_state, muted);
    let _ = app.emit(
        EVENT_STATE,
        StateEventPayload {
            state: tray_state,
            muted,
            simulate,
        },
    );
    killed
}

fn handle_secondary_args(app: &AppHandle, args: &[String]) {
    let flags = parse_cli_flags(args);
    if flags.mute {
        let _ = toggle_mute(app);
    }
    if flags.kill {
        let _ = kill_agent(app);
    }
    if flags.settings {
        show_settings_window(app);
    }
}

fn mute_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyM)
}

fn kill_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyK)
}

fn register_global_shortcuts(app: &AppHandle, lang: Language) {
    let manager = app.global_shortcut();
    let mut failed = false;

    if let Err(err) = manager.register(mute_shortcut()) {
        eprintln!("warning: failed to register Ctrl+Alt+M global shortcut: {err}");
        failed = true;
    }
    if let Err(err) = manager.register(kill_shortcut()) {
        eprintln!("warning: failed to register Ctrl+Alt+K global shortcut: {err}");
        failed = true;
    }

    if failed {
        eprintln!("info: {}", tray_labels(lang).wayland_shortcut_notice);
    }
}

/// Builds and runs the Tauri 2 listener daemon.
pub fn run() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let startup_flags = parse_cli_flags(&raw_args);
    let paths = AppPaths::from_env();
    let config_exists = paths.config_path.exists();
    let initial_cfg = AppConfig::load(&paths.config_path).unwrap_or_default();
    let initial_lang = initial_cfg.language;
    let is_first_run = !config_exists || !initial_cfg.onboarding_complete;

    let mute_key = mute_shortcut();
    let kill_key = kill_shortcut();

    let builder = tauri::Builder::default()
        // Single-instance MUST be registered first so secondary invocations forward flags cleanly.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            handle_secondary_args(app, &args);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut == &mute_key {
                        let _ = toggle_mute(app);
                    } else if shortcut == &kill_key {
                        let _ = kill_agent(app);
                    }
                })
                .build(),
        )
        .manage(DaemonState::new(
            paths,
            initial_lang,
            startup_flags.simulate,
        ))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle();
            setup_tray(handle, initial_lang)?;
            register_global_shortcuts(handle, initial_lang);
            let _ = handle.emit(
                EVENT_STATE,
                StateEventPayload {
                    state: TrayState::Idle,
                    muted: false,
                    simulate: startup_flags.simulate,
                },
            );
            if startup_flags.simulate {
                eprintln!("info: starting Agemir Assistant in offline --simulate mode");
            }
            if startup_flags.settings || is_first_run {
                show_settings_window(handle);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::set_api_key,
            commands::run_benchmark,
            commands::download_model,
            commands::import_local_gguf,
            commands::list_audio_devices,
            commands::start_wake_enrollment,
            commands::test_tts,
            commands::submit_confirmation,
            commands::read_audit_log,
            commands::read_memory_file,
            commands::save_memory_file,
            commands::set_mute,
            commands::kill_active_agent,
            commands::test_provider_connection,
        ]);

    if let Err(err) = builder.run(tauri::generate_context!()) {
        eprintln!("fatal: error running Agemir Assistant daemon: {err}");
        std::process::exit(1);
    }
}
