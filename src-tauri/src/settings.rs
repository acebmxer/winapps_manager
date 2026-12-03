//! The app's own settings, kept in `settings.json` in the app config
//! directory (`~/.config/io.github.acebmxer.winapps-manager/`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

const THEMES: [&str; 3] = ["system", "light", "dark"];

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// "system" follows the desktop's light or dark setting.
    #[serde(default = "default_theme")]
    theme: String,
}

fn default_theme() -> String {
    "system".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings { theme: default_theme() }
    }
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if !THEMES.contains(&self.theme.as_str()) {
            return Err(format!("Unknown theme: {}", self.theme));
        }
        Ok(())
    }
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map_err(|e| format!("No app config directory: {e}"))
}

/// Writes `text` to `path` through a temporary file, so a crash never leaves
/// half a file behind.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// The settings in `text`, or the defaults when it is not a valid settings file.
fn parse(text: &str) -> Settings {
    serde_json::from_str::<Settings>(text).ok().filter(|s| s.validate().is_ok()).unwrap_or_default()
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    let Ok(dir) = config_dir(&app) else { return Settings::default() };
    std::fs::read_to_string(dir.join("settings.json")).map(|text| parse(&text)).unwrap_or_default()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    settings.validate()?;
    let dir = config_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("settings.json"), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_known_themes() {
        for theme in THEMES {
            assert!(Settings { theme: theme.into() }.validate().is_ok(), "{theme}");
        }
    }

    #[test]
    fn rejects_unknown_theme() {
        assert!(Settings { theme: "blue".into() }.validate().is_err());
        assert!(Settings { theme: String::new() }.validate().is_err());
    }

    #[test]
    fn bad_files_give_defaults() {
        assert_eq!(parse(""), Settings::default());
        assert_eq!(parse("not json"), Settings::default());
        assert_eq!(parse(r#"{"theme": "blue"}"#), Settings::default());
        assert_eq!(parse("{}"), Settings::default());
    }

    #[test]
    fn saved_file_loads_back() {
        let s = Settings { theme: "dark".into() };
        assert_eq!(parse(&serde_json::to_string_pretty(&s).unwrap()), s);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        assert_eq!(parse(r#"{"theme": "light", "later": 1}"#), Settings { theme: "light".into() });
    }

    #[test]
    fn write_atomic_replaces_the_file() {
        let dir = std::env::temp_dir().join(format!("wam-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        write_atomic(&file, "one").unwrap();
        write_atomic(&file, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        assert!(!file.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
