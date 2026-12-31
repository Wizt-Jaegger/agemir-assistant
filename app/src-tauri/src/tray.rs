//! System tray icon states, menu construction, and runtime updates.

use emi_core::Language;
use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::AppHandle;

use crate::i18n::tray_labels;

pub const TRAY_ID: &str = "main-tray";
pub const MENU_STATUS: &str = "status";
pub const MENU_OPEN_SETTINGS: &str = "open_settings";
pub const MENU_TOGGLE_MUTE: &str = "toggle_mute";
pub const MENU_KILL_AGENT: &str = "kill_agent";
pub const MENU_QUIT: &str = "quit";

/// Visual state represented by the tray icon, tray status line, and orb overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayState {
    #[default]
    Idle,
    Listening,
    Thinking,
    Acting,
    Muted,
}

/// Returns the localized display label for a [`TrayState`].
pub fn tray_state_label(lang: Language, state: TrayState) -> &'static str {
    let labels = tray_labels(lang);
    match state {
        TrayState::Idle => labels.idle,
        TrayState::Listening => labels.listening,
        TrayState::Thinking => labels.thinking,
        TrayState::Acting => labels.acting,
        TrayState::Muted => labels.muted,
    }
}

/// Returns the embedded RGBA tray icon image for `state`.
pub fn tray_icon_image(state: TrayState) -> Image<'static> {
    match state {
        TrayState::Idle => tauri::include_image!("icons/idle.png"),
        TrayState::Listening => tauri::include_image!("icons/listening.png"),
        TrayState::Thinking => tauri::include_image!("icons/thinking.png"),
        TrayState::Acting => tauri::include_image!("icons/acting.png"),
        TrayState::Muted => tauri::include_image!("icons/muted.png"),
    }
}

/// Builds the localized tray menu reflecting the current `state` and `muted` flag.
pub fn build_tray_menu(
    app: &AppHandle,
    lang: Language,
    state: TrayState,
    muted: bool,
) -> tauri::Result<Menu<tauri::Wry>> {
    let labels = tray_labels(lang);
    let status_text = format!("Agemir Assistant — {}", tray_state_label(lang, state));
    let mute_label = if muted { labels.unmute } else { labels.mute };

    let status_item = MenuItem::with_id(app, MENU_STATUS, status_text, false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let settings_item = MenuItem::with_id(
        app,
        MENU_OPEN_SETTINGS,
        labels.open_settings,
        true,
        None::<&str>,
    )?;
    let mute_item = MenuItem::with_id(app, MENU_TOGGLE_MUTE, mute_label, true, None::<&str>)?;
    let kill_item = MenuItem::with_id(app, MENU_KILL_AGENT, labels.kill_agent, true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, labels.quit, true, None::<&str>)?;

    Menu::with_items(
        app,
        &[
            &status_item,
            &sep1,
            &settings_item,
            &mute_item,
            &kill_item,
            &sep2,
            &quit_item,
        ],
    )
}

/// Creates and installs the main system tray icon and menu.
pub fn setup_tray(app: &AppHandle, lang: Language) -> tauri::Result<TrayIcon> {
    let menu = build_tray_menu(app, lang, TrayState::Idle, false)?;
    let tooltip = format!(
        "Agemir Assistant — {}",
        tray_state_label(lang, TrayState::Idle)
    );

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(tray_icon_image(TrayState::Idle))
        .tooltip(tooltip)
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN_SETTINGS => crate::show_settings_window(app),
            MENU_TOGGLE_MUTE => {
                let _ = crate::toggle_mute(app);
            }
            MENU_KILL_AGENT => {
                let _ = crate::kill_agent(app);
            }
            MENU_QUIT => {
                let _ = crate::kill_agent(app);
                app.exit(0);
            }
            _ => {}
        })
        .build(app)
}

/// Updates the existing tray icon, tooltip, and localized menu best-effort.
pub fn update_tray(app: &AppHandle, lang: Language, state: TrayState, muted: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let _ = tray.set_icon(Some(tray_icon_image(state)));
    let tooltip = format!("Agemir Assistant — {}", tray_state_label(lang, state));
    let _ = tray.set_tooltip(Some(tooltip));
    if let Ok(menu) = build_tray_menu(app, lang, state, muted) {
        let _ = tray.set_menu(Some(menu));
    }
}
