//! Remembers the window size between runs, in `window.json` in the app
//! config directory. Kept apart from `settings.json` so saving settings never
//! overwrites it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, LogicalSize, Manager, WebviewWindow};

// Same as minWidth / minHeight in tauri.conf.json.
const MIN_WIDTH: f64 = 960.0;
const MIN_HEIGHT: f64 = 560.0;
const MAX_SIZE: f64 = 10000.0;

#[derive(Default, Serialize, Deserialize)]
struct State {
    width: Option<f64>,
    height: Option<f64>,
    #[serde(default)]
    maximized: bool,
}

impl State {
    /// The size to open at: the remembered one, kept within the window's
    /// limits, or `None` when there is none or it is not a usable number.
    fn size(&self) -> Option<(f64, f64)> {
        let (w, h) = (self.width?, self.height?);
        (w.is_finite() && h.is_finite()).then(|| (w.clamp(MIN_WIDTH, MAX_SIZE), h.clamp(MIN_HEIGHT, MAX_SIZE)))
    }
}

fn path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("window.json"))
}

fn load(app: &AppHandle) -> State {
    path(app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(app: &AppHandle, state: &State) -> Result<(), String> {
    let path = path(app).ok_or("No app config directory")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    crate::settings::write_atomic(&path, &json)
}

/// Applies the remembered size to the main window. Called once at startup.
pub(crate) fn restore(window: &WebviewWindow) {
    let state = load(window.app_handle());
    if let Some((w, h)) = state.size() {
        let _ = window.set_size(LogicalSize::new(w, h));
    }
    if state.maximized {
        let _ = window.maximize();
    }
}

/// Records the window's size. While maximized or fullscreen the earlier
/// normal size is kept, so un-maximizing after a restart gives it back.
pub(crate) fn save(window: &WebviewWindow) {
    let app = window.app_handle();
    let mut state = load(app);
    state.maximized = window.is_maximized().unwrap_or(false);
    if !state.maximized && !window.is_fullscreen().unwrap_or(false) {
        if let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
            let logical = size.to_logical::<f64>(scale);
            state.width = Some(logical.width);
            state.height = Some(logical.height);
        }
    }
    let _ = store(app, &state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(width: Option<f64>, height: Option<f64>) -> State {
        State { width, height, maximized: false }
    }

    #[test]
    fn remembered_size_is_kept_within_limits() {
        assert_eq!(state(Some(1300.0), Some(800.0)).size(), Some((1300.0, 800.0)));
        assert_eq!(state(Some(100.0), Some(100.0)).size(), Some((MIN_WIDTH, MIN_HEIGHT)));
        assert_eq!(state(Some(1e9), Some(1e9)).size(), Some((MAX_SIZE, MAX_SIZE)));
    }

    #[test]
    fn missing_or_broken_size_is_ignored() {
        assert_eq!(state(None, Some(800.0)).size(), None);
        assert_eq!(state(Some(f64::NAN), Some(800.0)).size(), None);
        assert_eq!(state(Some(1200.0), Some(f64::INFINITY)).size(), None);
    }

    #[test]
    fn old_or_partial_files_load() {
        let s: State = serde_json::from_str(r#"{"width": 1000.0, "height": 700.0}"#).unwrap();
        assert!(!s.maximized);
        assert_eq!(s.size(), Some((1000.0, 700.0)));
    }
}
