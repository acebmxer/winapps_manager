//! The app's own log: what it did and what went wrong, one line each, in
//! `app.log` in the app config directory (shown on the Logs page).

use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::AppHandle;

use crate::settings::config_dir;

/// The file is cut down to its newer half when it grows past this.
const MAX_BYTES: u64 = 512 * 1024;

fn file(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("app.log"))
}

/// `UTC time` as `YYYY-MM-DD HH:MM:SS` from seconds since 1970 (no time zone data needed).
fn timestamp(unix: u64) -> String {
    let (days, rest) = (unix / 86_400, unix % 86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

fn now() -> String {
    timestamp(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// One line, without line breaks inside it.
fn line(message: &str) -> String {
    format!("{} UTC  {}\n", now(), message.trim().replace(['\n', '\r'], " "))
}

fn append_to(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let keep = old.get(old.len() / 2..).and_then(|t| t.split_once('\n').map(|(_, rest)| rest)).unwrap_or("");
        std::fs::write(path, keep)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(text.as_bytes())
}

/// Adds a line to the log. A log that cannot be written never stops the app.
pub fn record(app: &AppHandle, message: &str) {
    if let Ok(path) = file(app) {
        let _ = append_to(&path, &line(message));
    }
}

/// The last `lines` lines of the log.
fn tail(path: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[tauri::command]
pub fn get_app_log(app: AppHandle) -> Result<String, String> {
    Ok(tail(&file(&app)?, 500))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_calendar_dates() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(timestamp(951_782_400 + 3661), "2000-02-29 01:01:01");
        assert_eq!(timestamp(1_796_267_972), "2026-12-03 03:19:32");
    }

    #[test]
    fn lines_stay_on_one_line() {
        let l = line("first\nsecond\r\n");
        assert_eq!(l.matches('\n').count(), 1);
        assert!(l.ends_with("first second\n"));
    }

    #[test]
    fn the_log_appends_and_keeps_the_tail() {
        let dir = std::env::temp_dir().join(format!("wam-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.log");
        for i in 0..5 {
            append_to(&path, &format!("line {i}\n")).unwrap();
        }
        assert_eq!(tail(&path, 2), "line 3\nline 4");
        assert_eq!(tail(&path, 99).lines().count(), 5);
        assert_eq!(tail(&dir.join("missing.log"), 3), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_big_log_is_cut_to_its_newer_half() {
        let dir = std::env::temp_dir().join(format!("wam-biglog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.log");
        let chunk = "x".repeat(99) + "\n";
        for _ in 0..6000 {
            append_to(&path, &chunk).unwrap();
        }
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size < MAX_BYTES + 100_000 && size > 100_000, "{size}");
        assert!(std::fs::read_to_string(&path).unwrap().lines().all(|l| l.len() == 99));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
