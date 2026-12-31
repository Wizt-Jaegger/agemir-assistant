//! Localized EN/ES strings for the system tray menu and status notices.

use emi_core::Language;

/// Localized strings for all tray states, menu actions, and Wayland notices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayLabels {
    pub idle: &'static str,
    pub listening: &'static str,
    pub thinking: &'static str,
    pub acting: &'static str,
    pub muted: &'static str,
    pub open_settings: &'static str,
    pub mute: &'static str,
    pub unmute: &'static str,
    pub kill_agent: &'static str,
    pub quit: &'static str,
    pub wayland_shortcut_notice: &'static str,
}

const EN_LABELS: TrayLabels = TrayLabels {
    idle: "Idle",
    listening: "Listening...",
    thinking: "Thinking...",
    acting: "Acting...",
    muted: "Muted",
    open_settings: "Open Settings",
    mute: "Mute Microphone",
    unmute: "Unmute Microphone",
    kill_agent: "Kill Active Agent",
    quit: "Quit",
    wayland_shortcut_notice: "Global shortcuts unavailable on this compositor; bind compositor hotkeys to `agemir-assistant --mute` and `agemir-assistant --kill` or use the tray menu.",
};

const ES_LABELS: TrayLabels = TrayLabels {
    idle: "Inactivo",
    listening: "Escuchando...",
    thinking: "Pensando...",
    acting: "Ejecutando...",
    muted: "Silenciado",
    open_settings: "Abrir ajustes",
    mute: "Silenciar micrófono",
    unmute: "Activar micrófono",
    kill_agent: "Detener agente activo",
    quit: "Salir",
    wayland_shortcut_notice: "Los atajos globales no están disponibles en este compositor; asigna atajos del compositor a `agemir-assistant --mute` y `agemir-assistant --kill` o usa el menú de la bandeja.",
};

/// Returns the localized [`TrayLabels`] bundle for `lang`.
pub fn tray_labels(lang: Language) -> TrayLabels {
    match lang {
        Language::En => EN_LABELS,
        Language::Es => ES_LABELS,
    }
}
