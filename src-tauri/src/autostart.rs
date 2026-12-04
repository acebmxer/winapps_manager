//! Starting the Windows machine when the user signs in to their desktop.
//!
//! A desktop entry in `~/.config/autostart` runs this app with `--autostart`.
//! It starts the machine that is picked in the window (the first one when none
//! is) and ends without leaving a window behind. The other machines stay off.

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use crate::engine::{self, Engine};
use crate::{applog, machine, secret, usb};

/// The argument the autostart entry gives the app.
pub const FLAG: &str = "--autostart";

const ENTRY: &str = "io.github.acebmxer.winapps-manager.desktop";

fn autostart_file() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        .ok_or("Cannot find your configuration folder")?;
    Ok(base.join("autostart").join(ENTRY))
}

/// A program path as one argument of a desktop entry's Exec line.
fn exec_quote(program: &str) -> String {
    let mut out = String::from("\"");
    for c in program.chars() {
        match c {
            // Reserved characters get a backslash, and each backslash is doubled again in the file.
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry_text(program: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=WinApps-Manager\nComment=Start the Windows machine\nExec={} {FLAG}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec_quote(program)
    )
}

#[tauri::command]
pub fn get_autostart() -> bool {
    autostart_file().is_ok_and(|f| f.is_file())
}

#[tauri::command]
pub fn set_autostart(on: bool) -> Result<(), String> {
    let program = secret::own_program();
    let program = program.to_str().ok_or("The app's path is not plain text")?;
    set_entry(&autostart_file()?, on, program)
}

/// Writes the autostart entry `file` for `program`, or removes it.
fn set_entry(file: &Path, on: bool, program: &str) -> Result<(), String> {
    if !on {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not remove {}: {e}", file.display())),
            _ => Ok(()),
        };
    }
    let dir = file.parent().ok_or("Bad autostart path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    crate::settings::write_atomic(file, &entry_text(program))
}

/// Whether the app was started by the autostart entry.
pub fn requested() -> bool {
    in_args(std::env::args().skip(1))
}

/// Whether `args` hold the autostart flag.
pub fn in_args(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|a| a == FLAG)
}

/// Starts the machine if it is stopped, gives it the kept USB devices, and
/// ends the app: it was started only for this.
pub fn run(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(cfg) = machine::selected(&app).ok().flatten() else {
            app.exit(0);
            return;
        };
        let engine = Engine::for_config(&cfg);
        match engine::status(&engine).state {
            "created" | "stopped" | "failed" => match engine::act(&engine, "start") {
                Ok(()) => {
                    applog::record(&app, &format!("Machine {}: started at sign-in", cfg.name));
                    usb::attach_saved(&app, &cfg.id);
                }
                Err(e) => applog::record(&app, &format!("Machine {}: could not start at sign-in: {e}", cfg.name)),
            },
            "paused" => {
                let _ = engine::act(&engine, "unpause");
            }
            _ => {}
        }
        app.exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_the_app_with_the_flag() {
        let text = entry_text("/opt/winapps-manager/winapps-manager");
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
        assert!(text.contains("Exec=\"/opt/winapps-manager/winapps-manager\" --autostart\n"), "{text}");
        assert!(text.contains("Terminal=false"));
    }

    #[test]
    fn the_entry_is_written_replaced_and_removed() {
        let dir = std::env::temp_dir().join(format!("wam-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("autostart").join(ENTRY);
        set_entry(&file, true, "/opt/a").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("Exec=\"/opt/a\" --autostart"));
        set_entry(&file, true, "/opt/b").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("Exec=\"/opt/b\" --autostart"));
        set_entry(&file, false, "/opt/b").unwrap();
        assert!(!file.exists());
        set_entry(&file, false, "/opt/b").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn odd_characters_in_the_path_are_quoted_for_the_desktop_file() {
        assert_eq!(exec_quote("/home/a b/app"), "\"/home/a b/app\"");
        assert_eq!(exec_quote("/x/$y"), "\"/x/\\\\$y\"");
        assert_eq!(exec_quote("/x/a\"b"), "\"/x/a\\\\\"b\"");
        assert_eq!(exec_quote("/x/100%"), "\"/x/100%%\"");
        assert_eq!(exec_quote("/x\\y"), "\"/x\\\\\\\\y\"");
    }
}
