//! Application configuration, provider scoping, and atomic TOML persistence.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const APP_DIR_NAME: &str = "AgemirAssistant";
const CONFIG_DIR_ENV: &str = "AGEMIR_CONFIG_DIR";
const DEFAULT_WAKE_PHRASE: &str = "ok emi";
const DEFAULT_WAKE_THRESHOLD: f32 = 0.80;

/// Supported assistant UI and speech languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Es,
}

impl Language {
    /// Returns the lowercase ISO 639-1 code (`"en"` or `"es"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }
}

/// Supported LLM backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    #[default]
    Llama,
    Ollama,
    OpenAi,
    Gemini,
    Anthropic,
}

impl ProviderKind {
    /// Returns the stable lowercase key used for config maps and `credentials.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Llama => "llama",
            Self::Ollama => "ollama",
            Self::OpenAi => "openai",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
        }
    }
}

/// Recommended or user-selected local GGUF model tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelTier {
    #[default]
    Tier1,
    Tier2,
    Tier3,
}

/// Whisper int8 ONNX command ASR model size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AsrSize {
    #[default]
    Tiny,
    Base,
    Small,
}

/// Exact `(program, args)` CLI allowlist entry used by the safety policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowlistEntry {
    pub program: String,
    pub args: Vec<String>,
}

/// Persistent user configuration stored in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub language: Language,
    pub wake_phrase: String,
    pub wake_variants: Vec<String>,
    pub wake_device: Option<String>,
    pub wake_threshold: f32,
    pub selected_tier: ModelTier,
    pub selected_asr: AsrSize,
    pub provider: ProviderKind,
    pub provider_models: BTreeMap<String, String>,
    pub provider_base_urls: BTreeMap<String, String>,
    pub cloud_consent_given: bool,
    pub tts_voice: Option<String>,
    pub autostart: bool,
    pub allowlist: Vec<AllowlistEntry>,
    #[serde(default)]
    pub onboarding_complete: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: Language::En,
            wake_phrase: DEFAULT_WAKE_PHRASE.to_string(),
            wake_variants: Vec::new(),
            wake_device: None,
            wake_threshold: DEFAULT_WAKE_THRESHOLD,
            selected_tier: ModelTier::Tier1,
            selected_asr: AsrSize::Tiny,
            provider: ProviderKind::Llama,
            provider_models: BTreeMap::new(),
            provider_base_urls: BTreeMap::new(),
            cloud_consent_given: false,
            tts_voice: None,
            autostart: false,
            allowlist: Vec::new(),
            onboarding_complete: false,
        }
    }
}

impl AppConfig {
    /// Loads configuration from `path`, returning defaults if the file does not exist.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(contents) => {
                toml::from_str(&contents).map_err(|err| io::Error::new(ErrorKind::InvalidData, err))
            }
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Saves configuration atomically via a sibling `.tmp` file and rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let encoded = toml::to_string_pretty(self)
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
        atomic_write(path, encoded.as_bytes(), false)
    }

    /// Returns the configured model name scoped strictly to `kind`.
    pub fn model_for(&self, kind: ProviderKind) -> Option<&str> {
        self.provider_models.get(kind.as_str()).map(String::as_str)
    }

    /// Sets the model name scoped strictly to `kind`.
    pub fn set_model_for(&mut self, kind: ProviderKind, model: impl Into<String>) {
        self.provider_models
            .insert(kind.as_str().to_string(), model.into());
    }

    /// Returns the configured base URL scoped strictly to `kind`.
    pub fn base_url_for(&self, kind: ProviderKind) -> Option<&str> {
        self.provider_base_urls
            .get(kind.as_str())
            .map(String::as_str)
    }

    /// Sets the base URL scoped strictly to `kind`.
    pub fn set_base_url_for(&mut self, kind: ProviderKind, url: impl Into<String>) {
        self.provider_base_urls
            .insert(kind.as_str().to_string(), url.into());
    }

    /// Returns the model name for the currently active `provider`.
    pub fn active_model(&self) -> Option<&str> {
        self.model_for(self.provider)
    }

    /// Returns the base URL for the currently active `provider`.
    pub fn active_base_url(&self) -> Option<&str> {
        self.base_url_for(self.provider)
    }
}

/// Returns the application configuration directory, honoring `AGEMIR_CONFIG_DIR` when set.
pub fn config_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os(CONFIG_DIR_ENV) {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

/// Returns the default path to `config.toml`.
pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// Returns the default path to `credentials.toml`.
pub fn credentials_path() -> PathBuf {
    config_dir().join("credentials.toml")
}

/// Writes `content` to a sibling `.tmp` file, fsyncs it, and renames it over `path`.
/// When `mode_0600` is true on Unix, the file is created and explicitly chmodded to `0600`.
pub(crate) fn atomic_write(path: &Path, content: &[u8], mode_0600: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp_path = PathBuf::from(tmp_os);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if mode_0600 {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&tmp_path)?;
    let result = (|| {
        #[cfg(unix)]
        if mode_0600 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(not(unix))]
        let _ = mode_0600;

        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}
