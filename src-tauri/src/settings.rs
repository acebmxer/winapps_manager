//! The app's own settings, kept in `settings.json` in the app config
//! directory (`~/.config/io.github.acebmxer.winapps-manager/`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

const THEMES: [&str; 3] = ["system", "light", "dark"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// "system" follows the desktop's light or dark setting.
    #[serde(default = "default_theme")]
    theme: String,
    /// How large app windows are drawn, in percent of normal.
    #[serde(default = "default_app_scale")]
    pub(crate) app_scale: u32,
    /// How large Windows draws the whole desktop (FreeRDP `/scale`): 100, 140 or 180.
    #[serde(default = "default_app_scale")]
    pub(crate) display_scale: u32,
    /// Screens used by the whole desktop: "none" (one), "multi" or "span".
    #[serde(default = "default_monitors")]
    pub(crate) multi_monitor: String,
    /// Pass smart card readers on to Windows.
    #[serde(default)]
    pub(crate) smartcard: bool,
    /// The user's own FreeRDP arguments, one per line (see `rdp_args`).
    #[serde(default)]
    pub(crate) freerdp_args: String,
    /// Ask Windows now and then whether someone is signed in over Remote Desktop.
    #[serde(default = "yes")]
    pub(crate) rdp_monitoring: bool,
    /// Show the settings that most people never need.
    #[serde(default)]
    pub(crate) advanced: bool,
    /// Offer the features that are new and less proven (USB devices).
    #[serde(default)]
    pub(crate) experimental: bool,
    /// Draw this app's own pages without movement.
    #[serde(default)]
    pub(crate) reduce_motion: bool,
    /// Look for a newer version of this app (on GitHub) when it starts.
    #[serde(default = "yes")]
    pub(crate) check_updates: bool,
    /// Also offer beta versions (test builds from the dev branch) as updates.
    #[serde(default)]
    pub(crate) beta_updates: bool,
    /// The id of the Windows machine the pages work with, and the one that
    /// starts at sign-in. Empty until the person picks one (the first is used).
    #[serde(default)]
    pub(crate) machine: String,
    /// The container program ("podman" or "docker") a new Windows machine is
    /// made with. Empty until the person picks one (Settings → Machine).
    #[serde(default)]
    pub(crate) engine: String,
}

/// Application scaling can be anything FreeRDP takes for `/scale-desktop`.
const APP_SCALES: std::ops::RangeInclusive<u32> = 100..=500;

fn default_theme() -> String {
    "system".to_string()
}

fn default_app_scale() -> u32 {
    100
}

fn default_monitors() -> String {
    "none".to_string()
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: default_theme(),
            app_scale: default_app_scale(),
            display_scale: default_app_scale(),
            multi_monitor: default_monitors(),
            smartcard: false,
            freerdp_args: String::new(),
            rdp_monitoring: true,
            advanced: false,
            experimental: false,
            reduce_motion: false,
            check_updates: true,
            beta_updates: false,
            machine: String::new(),
            engine: String::new(),
        }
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
        if !crate::rdp_args::DISPLAY_SCALES.contains(&self.display_scale) {
            return Err("Display scaling has to be 100, 140 or 180 percent".to_string());
        }
        if !crate::rdp_args::MONITOR_MODES.contains(&self.multi_monitor.as_str()) {
            return Err(format!("Unknown monitor setting: {}", self.multi_monitor));
        }
        if !self.machine.is_empty() && !crate::machine::is_valid_id(&self.machine) {
            return Err(format!("Not a valid machine id: {}", self.machine));
        }
        if !self.engine.is_empty() && !crate::engine::EngineKind::ALL.iter().any(|k| k.program() == self.engine) {
            return Err(format!("Unknown container program: {}", self.engine));
        }
        crate::rdp_args::parse_extra(&self.freerdp_args)?;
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

/// Whether updates also come from the beta channel.
pub(crate) fn beta_updates(app: &AppHandle) -> bool {
    get_settings(app.clone()).beta_updates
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
    fn container_program_is_empty_podman_or_docker() {
        for good in ["", "podman", "docker"] {
            assert!(Settings { engine: good.into(), ..Settings::default() }.validate().is_ok(), "{good}");
        }
        for bad in ["Podman", "lxc", "podman "] {
            assert!(Settings { engine: bad.into(), ..Settings::default() }.validate().is_err(), "{bad}");
        }
        assert_eq!(parse(r#"{"theme": "dark"}"#).engine, "", "a file from before this setting");
        assert_eq!(parse(r#"{"engine": "docker"}"#).engine, "docker");
        assert_eq!(parse(r#"{"engine": "lxc"}"#), Settings::default(), "an unknown program is not kept");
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
    fn the_remote_settings_are_checked_and_old_files_get_defaults() {
        let d = Settings::default();
        assert_eq!((d.display_scale, d.multi_monitor.as_str(), d.smartcard, d.rdp_monitoring), (100, "none", false, true));
        assert!(!d.advanced && !d.experimental && !d.reduce_motion && d.freerdp_args.is_empty());
        assert!(d.check_updates, "on unless the person turns it off");
        assert!(parse(r#"{"theme": "dark"}"#).check_updates, "a file from before this setting");
        assert!(!parse(r#"{"check_updates": false}"#).check_updates);
        assert!(!d.beta_updates, "betas only when the person asks for them");
        assert!(!parse(r#"{"theme": "dark"}"#).beta_updates, "a file from before this setting");
        assert!(parse(r#"{"beta_updates": true}"#).beta_updates);
        for good in [100, 140, 180] {
            assert!(Settings { display_scale: good, ..Settings::default() }.validate().is_ok(), "{good}");
        }
        for bad in [0, 120, 200] {
            assert!(Settings { display_scale: bad, ..Settings::default() }.validate().is_err(), "{bad}");
        }
        assert!(Settings { multi_monitor: "span".into(), ..Settings::default() }.validate().is_ok());
        assert!(Settings { multi_monitor: "three".into(), ..Settings::default() }.validate().is_err());
        assert!(Settings { freerdp_args: "/sound:rate:44100".into(), ..Settings::default() }.validate().is_ok());
        assert!(Settings { freerdp_args: "/v:elsewhere".into(), ..Settings::default() }.validate().is_err());
        assert_eq!(parse(r#"{"theme": "dark", "app_scale": 150}"#).display_scale, 100, "a file from before these settings");
        assert!(parse(r#"{"smartcard": true, "advanced": true}"#).smartcard);
        assert_eq!(parse(r#"{"freerdp_args": "/v:x"}"#), Settings::default(), "a bad argument is not kept");
    }

    #[test]
    fn the_chosen_machine_is_empty_or_a_valid_id() {
        assert_eq!(Settings::default().machine, "");
        assert_eq!(parse(r#"{"theme": "dark"}"#).machine, "", "a file from before there were several machines");
        assert_eq!(parse(r#"{"machine": "m1a2b3c"}"#).machine, "m1a2b3c");
        assert_eq!(parse(r#"{"machine": "../x"}"#), Settings::default(), "an id that is no id is not kept");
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
        let s = Settings { theme: "dark".into(), app_scale: 150, ..Settings::default() };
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
