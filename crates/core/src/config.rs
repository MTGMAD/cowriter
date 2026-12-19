//! User configuration, stored as TOML in the platform config directory
//! (`~/Library/Application Support/cowriter/config.toml` on macOS,
//! `%APPDATA%\cowriter\config.toml` on Windows, `~/.config/cowriter/config.toml` on Linux).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Master switch.
    pub enabled: bool,
    /// Wait this long after the last keystroke before asking the model.
    pub debounce_ms: u64,
    /// Longest suggestion, in words.
    pub max_words: usize,
    /// Do not suggest until the field holds at least this many characters.
    pub min_context_chars: usize,
    /// How many characters before the caret are sent to the model.
    pub context_chars: usize,
    pub backend: BackendConfig,
    pub apps: AppRules,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            debounce_ms: 150,
            max_words: 8,
            min_context_chars: 3,
            context_chars: 1500,
            backend: BackendConfig::default(),
            apps: AppRules::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// The model runs inside Cowriter (llama.cpp). Nothing else to install.
    BuiltIn,
    /// Optional: a local Ollama server (`ollama serve`).
    Ollama,
    /// Optional: any OpenAI-compatible chat endpoint, such as LM Studio or llama.cpp's `llama-server`.
    OpenAi,
}

/// Which built-in model to use: `"standard"`, `"light"`, or a path to any `.gguf` file.
pub const DEFAULT_BUILT_IN_MODEL: &str = "standard";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BackendConfig {
    pub kind: BackendKind,
    /// For `built_in`: `"standard"`, `"light"` or a path to a `.gguf` file.
    pub built_in_model: String,
    /// For `ollama` and `open_ai`: the server address and model name.
    pub url: String,
    pub model: String,
    /// Only needed for remote OpenAI-compatible endpoints.
    pub api_key: Option<String>,
    pub timeout_ms: u64,
}

impl Default for BackendConfig {
    fn default() -> Self {
        Self {
            kind: BackendKind::BuiltIn,
            built_in_model: DEFAULT_BUILT_IN_MODEL.into(),
            url: "http://127.0.0.1:11434".into(),
            model: "gemma3:1b".into(),
            api_key: None,
            timeout_ms: 4000,
        }
    }
}

/// Which apps Cowriter runs in. Apps are matched by macOS bundle id,
/// Windows executable name or Linux application name, case-insensitively.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRules {
    /// Never suggest in these apps.
    pub disabled: Vec<String>,
    /// Apps that are off by default (code editors, terminals) but that the user turned on.
    pub enabled: Vec<String>,
}

/// Password managers: always off, cannot be enabled.
pub const ALWAYS_DISABLED: &[&str] = &[
    "com.1password.1password",
    "com.agilebits.onepassword7",
    "com.bitwarden.desktop",
    "com.lastpass.lastpassmacdesktop",
    "org.keepassxc.keepassxc",
    "com.apple.keychainaccess",
    "com.apple.passwords",
    "1password.exe",
    "bitwarden.exe",
    "keepassxc.exe",
    "keepassxc",
    "bitwarden",
    "1password",
];

/// Code editors and terminals: off unless the user enables them.
pub const OFF_BY_DEFAULT: &[&str] = &[
    "com.microsoft.vscode",
    "com.todesktop.230313mzl4w4u92", // Cursor
    "com.apple.dt.xcode",
    "dev.zed.zed",
    "com.jetbrains.intellij",
    "com.apple.terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "dev.warp.warp-stable",
    "code.exe",
    "cursor.exe",
    "windowsterminal.exe",
    "code",
    "gnome-terminal-server",
    "konsole",
];

impl AppRules {
    pub fn allows(&self, app_id: &str) -> bool {
        let id = app_id.to_ascii_lowercase();
        let has = |list: &[&str]| list.iter().any(|a| a.eq_ignore_ascii_case(&id));
        let has_owned = |list: &[String]| list.iter().any(|a| a.eq_ignore_ascii_case(&id));
        if has(ALWAYS_DISABLED) || has_owned(&self.disabled) {
            return false;
        }
        if has(OFF_BY_DEFAULT) {
            return has_owned(&self.enabled);
        }
        true
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("cowriter").join("config.toml"))
    }

    /// Loads the config file, writing the defaults there first if it does not exist.
    pub fn load_or_create() -> Result<Self, String> {
        let Some(path) = Self::path() else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut cfg: Self =
                    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
                // Files written by the first prototype defaulted to Ollama; move them to the built-in model.
                if !text.contains("built_in_model")
                    && cfg.backend.kind == BackendKind::Ollama
                    && cfg.backend.model == "gemma3:1b"
                {
                    cfg.backend.kind = BackendKind::BuiltIn;
                    let _ = std::fs::write(&path, toml::to_string_pretty(&cfg).unwrap_or_default());
                }
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Self::default();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&path, toml::to_string_pretty(&cfg).unwrap_or_default());
                Ok(cfg)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_rules() {
        let mut rules = AppRules::default();
        assert!(rules.allows("com.apple.Notes"));
        assert!(!rules.allows("com.1password.1password"));
        assert!(!rules.allows("com.microsoft.VSCode"));
        rules.enabled.push("com.microsoft.vscode".into());
        assert!(rules.allows("com.microsoft.VSCode"));
        rules.disabled.push("com.apple.notes".into());
        assert!(!rules.allows("com.apple.Notes"));
        rules.enabled.push("com.1password.1password".into());
        assert!(!rules.allows("com.1password.1password"));
    }

    #[test]
    fn config_round_trips() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.backend.kind, BackendKind::BuiltIn);
        assert_eq!(back.backend.built_in_model, "standard");
        let partial: Config = toml::from_str("max_words = 3\n[backend]\nmodel = \"x\"").unwrap();
        assert_eq!(partial.max_words, 3);
        assert_eq!(partial.backend.url, "http://127.0.0.1:11434");
    }
}
