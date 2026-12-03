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
    /// How large app windows are drawn, in percent of normal.
    #[serde(default = "default_app_scale")]
    pub(crate) app_scale: u32,
}

/// Application scaling can be anything FreeRDP takes for `/scale-desktop`.
const APP_SCALES: std::ops::RangeInclusive<u32> = 100..=500;

fn default_theme() -> String {
    "system".to_string()
}

fn default_app_scale() -> u32 {
    100
}

impl Default for Settings {
    fn default() -> Self {
        Settings { theme: default_theme(), app_scale: default_app_scale() }
    }
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if !THEMES.contains(&self.theme.as_str()) {
            return Err(format!("Unknown theme: {}", self.theme));
        }
        if !APP_SCALES.contains(&self.app_scale) {
            return Err(format!("Application scaling has to be between {} and {} percent", APP_SCALES.start(), APP_SCALES.end()));
        }
        Ok(())
    }
}

pub(crate) fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_config_dir().map_err(|e| format!("No app config directory: {e}"))
}

/// Writes `text` to `path` through a temporary file, so a crash never leaves
/// half a file behind.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    write_with_mode(path, text, 0o666)
}

/// Like `write_atomic`, but the file is readable by its owner only, from the
/// moment it exists (for files that hold a password).
pub(crate) fn write_private(path: &Path, text: &str) -> Result<(), String> {
    write_with_mode(path, text, 0o600)
}

fn write_with_mode(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()))
        .and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("Could not write {}: {e}", path.display()))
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
            assert!(Settings { theme: theme.into(), ..Settings::default() }.validate().is_ok(), "{theme}");
        }
    }

    #[test]
    fn rejects_unknown_theme() {
        assert!(Settings { theme: "blue".into(), ..Settings::default() }.validate().is_err());
        assert!(Settings { theme: String::new(), ..Settings::default() }.validate().is_err());
    }

    #[test]
    fn application_scaling_is_a_percentage_freerdp_takes() {
        for good in [100, 140, 175, 500] {
            assert!(Settings { app_scale: good, ..Settings::default() }.validate().is_ok(), "{good}");
        }
        for bad in [0, 99, 501, 10_000] {
            assert!(Settings { app_scale: bad, ..Settings::default() }.validate().is_err(), "{bad}");
        }
        assert_eq!(Settings::default().app_scale, 100);
        assert_eq!(parse(r#"{"theme": "dark"}"#).app_scale, 100, "a file from before this setting");
        assert_eq!(parse(r#"{"app_scale": 150}"#).app_scale, 150);
        assert_eq!(parse(r#"{"app_scale": 50}"#), Settings::default(), "a value out of range is not kept");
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
        let s = Settings { theme: "dark".into(), app_scale: 150 };
        assert_eq!(parse(&serde_json::to_string_pretty(&s).unwrap()), s);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        assert_eq!(parse(r#"{"theme": "light", "later": 1}"#), Settings { theme: "light".into(), ..Settings::default() });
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

    #[test]
    fn write_private_is_owner_only_from_the_start() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wam-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("secret.conf");
        write_private(&file, "RDP_PASS=\"x\"\n").unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        write_private(&file, "again").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "again");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
