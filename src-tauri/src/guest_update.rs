//! Keeps the guest service in Windows the same as the copy this app carries.
//!
//! The app bundles `guest-service.exe`. Each time the machine comes up the
//! window asks whether the one in Windows is that very file (the guest service
//! reports the SHA-256 of its own program, which also tells apart two builds of
//! one version number). If not, the app sends the bundled file to the guest
//! service's `/update` route and waits for the new one to answer. A guest
//! service from before that route existed cannot take it: then the app puts the
//! program and a small script into the folder shared with Windows, and the
//! person runs the script once.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::guest;
use crate::live::saved;
use crate::machine::MachineConfig;
use crate::settings::write_atomic;

/// How long the new guest service gets to answer after the program was sent.
const WAIT: Duration = Duration::from_secs(45);
/// Sending the program to the guest service (a few megabytes over this computer's own network).
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
const SCRIPT: &str = include_str!("../oem/update-guest.ps1");
/// What Windows calls the shared folder.
const SHARE_PATH: &str = r"\\host.lan\Data";

#[derive(Deserialize)]
struct VersionBody {
    #[serde(default)]
    sha256: Option<String>,
}

/// The SHA-256 of a file, as lower-case hex.
pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The guest service program the app carries, if this build has one.
fn bundled(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().resource_dir().map_err(|e| format!("No resource folder: {e}"))?;
    let path = crate::oem::guest_exe_path(&dir);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("This copy of the app carries no guest service ({})", path.display()))
    }
}

/// The hash the running guest service reports. `Ok(None)`: it answers but does
/// not say (a copy from before it did), or not at all.
fn running_hash(cfg: &MachineConfig) -> Option<Option<String>> {
    let body: Option<VersionBody> = guest::json(cfg.guest_port, &cfg.guest_token, "/version").ok()?;
    body.map(|b| b.sha256)
}

/// Whether the guest service in Windows is the program this app carries:
/// `Some(false)` when it differs, `None` when that cannot be told (no answer,
/// or this build has no program).
pub(crate) fn is_current(app: &AppHandle, cfg: &MachineConfig) -> Option<bool> {
    let want = sha256_file(&bundled(app).ok()?).ok()?;
    match running_hash(cfg)? {
        Some(have) => Some(have == want),
        // Answers, but without a hash: older than this check, so different.
        None => Some(false),
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub struct UpdateResult {
    /// `current` (nothing to do), `updated`, or `manual` (the person has to do it).
    outcome: &'static str,
    /// Why it has to be done by hand.
    detail: String,
}

fn result(outcome: &'static str, detail: impl Into<String>) -> UpdateResult {
    UpdateResult { outcome, detail: detail.into() }
}

/// Sends `exe` to the guest service and waits up to `wait` for it to answer
/// as the new program.
fn apply(cfg: &MachineConfig, exe: &Path, wait: Duration) -> Result<UpdateResult, String> {
    let want = sha256_file(exe)?;
    match running_hash(cfg) {
        None => return Err("The WinApps service in Windows does not answer".to_string()),
        Some(Some(have)) if have == want => return Ok(result("current", "")),
        Some(_) => {}
    }
    let program = std::fs::read(exe).map_err(|e| format!("Could not read {}: {e}", exe.display()))?;
    let sent = guest::post_bytes(cfg.guest_port, &cfg.guest_token, "/update", &[("X-Sha256", &want)], &program, SEND_TIMEOUT);
    match sent {
        Ok((200, _)) => {}
        Ok((404 | 405, _)) => return Ok(result("manual", "The WinApps service in Windows is too old to update itself.")),
        Ok((401, _)) => return Err("The WinApps service does not accept this machine's token".to_string()),
        Ok((code, text)) => return Ok(result("manual", format!("The WinApps service refused the update ({code}): {}", text.trim()))),
        Err(e) => return Ok(result("manual", format!("The new program could not be sent: {e}"))),
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        if running_hash(cfg) == Some(Some(want.clone())) {
            return Ok(result("updated", ""));
        }
    }
    Ok(result("manual", format!("The new WinApps service did not answer within {} seconds.", wait.as_secs())))
}

/// Updates the guest service in Windows to the program this app carries.
#[tauri::command]
pub async fn guest_update(app: AppHandle, machine: String) -> Result<UpdateResult, String> {
    let cfg = saved(&app, &machine)?;
    let exe = bundled(&app)?;
    let outcome = tauri::async_runtime::spawn_blocking(move || apply(&cfg, &exe, WAIT)).await.map_err(|e| e.to_string())?;
    match &outcome {
        Ok(r) if r.outcome == "updated" => crate::applog::record(&app, "WinApps service in Windows updated"),
        Ok(r) if r.outcome == "manual" => {
            crate::applog::record(&app, &format!("WinApps service could not be updated by the app: {}", r.detail))
        }
        Err(e) => crate::applog::record(&app, &format!("WinApps service update failed: {e}")),
        _ => {}
    }
    outcome
}

#[derive(Debug, Serialize)]
pub struct ManualUpdate {
    /// Where Windows sees the two files.
    folder: String,
    /// What to type in a PowerShell window opened as administrator.
    command: String,
    /// The folder on this computer that holds them.
    host_folder: String,
}

/// Puts the guest service program and the update script into the folder shared
/// with Windows, for an update the person runs by hand.
fn write_manual(share: &Path, exe: &Path) -> Result<ManualUpdate, String> {
    if !share.is_dir() {
        return Err(format!("The shared folder {} does not exist", share.display()));
    }
    std::fs::copy(exe, share.join("guest-service.exe")).map_err(|e| format!("Could not copy the program into {}: {e}", share.display()))?;
    write_atomic(&share.join("update-guest.ps1"), &SCRIPT.replace("\r\n", "\n").replace('\n', "\r\n"))?;
    Ok(ManualUpdate {
        folder: SHARE_PATH.to_string(),
        command: format!("powershell -ExecutionPolicy Bypass -File {SHARE_PATH}\\update-guest.ps1"),
        host_folder: share.display().to_string(),
    })
}

/// Prepares the by-hand update. Fails, saying what to do, when no folder is
/// shared with Windows.
#[tauri::command]
pub async fn guest_update_files(app: AppHandle, machine: String) -> Result<ManualUpdate, String> {
    let cfg = saved(&app, &machine)?;
    let exe = bundled(&app)?;
    let share = cfg.share_dir.ok_or("No folder is shared with Windows yet. Choose one on the Devices page, then try again.")?;
    let out = write_manual(Path::new(&share), &exe)?;
    crate::applog::record(&app, &format!("Prepared the WinApps service update in {}", out.host_folder));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-gu-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash_of(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The programs a fake guest service was sent, each with the hash sent beside it.
    type Updates = Arc<Mutex<Vec<(Vec<u8>, String)>>>;

    /// What a fake guest service is told, and what it says.
    struct Fake {
        /// The hash `/version` reports now; none for a guest from before hashes.
        hash: Arc<Mutex<Option<String>>>,
        /// Answer to POST /update: the status line; on 200 the hash becomes the sent program's.
        update_status: &'static str,
        /// Whether the new program takes over after a 200 (else the old one keeps answering).
        adopt: bool,
        updates: Updates,
    }

    fn config(port: u16) -> MachineConfig {
        let mut cfg = MachineConfig::default_for("/tmp/x");
        cfg.guest_port = port;
        cfg.guest_token = "t".repeat(32);
        cfg
    }

    /// Serves requests until the test ends. A request is read whole (headers, then
    /// Content-Length bytes) before it is answered.
    fn serve(fake: Fake) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { return };
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                let (head_end, length) = loop {
                    let n = conn.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break (0, 0);
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0usize);
                        if raw.len() >= pos + 4 + length {
                            break (pos + 4, length);
                        }
                    }
                };
                let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let first = head.lines().next().unwrap_or("").to_string();
                let reply = if first.starts_with("GET /version") {
                    let body = match fake.hash.lock().unwrap().clone() {
                        Some(h) => format!("{{\"version\":\"0.0.0\",\"sha256\":\"{h}\"}}"),
                        None => "{\"version\":\"0.0.0\"}".to_string(),
                    };
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                } else if first.starts_with("POST /update") {
                    let sent = raw[head_end..head_end + length].to_vec();
                    let sum = head.lines().find_map(|l| l.strip_prefix("X-Sha256: ")).unwrap_or("").to_string();
                    fake.updates.lock().unwrap().push((sent.clone(), sum));
                    if fake.update_status.starts_with("200") && fake.adopt {
                        *fake.hash.lock().unwrap() = Some(hash_of(&sent));
                    }
                    format!("HTTP/1.1 {}\r\nContent-Length: 2\r\n\r\n{{}}", fake.update_status)
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
                };
                let _ = conn.write_all(reply.as_bytes());
            }
        });
        port
    }

    fn fake(hash: Option<&str>, update_status: &'static str) -> (Fake, Updates) {
        let updates = Arc::new(Mutex::new(Vec::new()));
        (Fake { hash: Arc::new(Mutex::new(hash.map(String::from))), update_status, adopt: true, updates: updates.clone() }, updates)
    }

    fn program(dir: &Path) -> (PathBuf, String) {
        let path = dir.join("guest-service.exe");
        std::fs::write(&path, b"MZ the new program").unwrap();
        (path, hash_of(b"MZ the new program"))
    }

    #[test]
    fn a_guest_that_is_current_is_left_alone() {
        let dir = temp("current");
        let (exe, hash) = program(&dir);
        let (f, updates) = fake(Some(&hash), "200 OK");
        let port = serve(f);
        assert_eq!(apply(&config(port), &exe, Duration::from_secs(1)).unwrap(), result("current", ""));
        assert!(updates.lock().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_different_guest_gets_the_program_and_is_waited_for() {
        let dir = temp("update");
        let (exe, hash) = program(&dir);
        let (f, updates) = fake(Some("0".repeat(64).as_str()), "200 OK");
        let port = serve(f);
        assert_eq!(apply(&config(port), &exe, Duration::from_secs(5)).unwrap(), result("updated", ""));
        let seen = updates.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, b"MZ the new program");
        assert_eq!(seen[0].1, hash, "the hash header names the program sent");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_guest_without_a_hash_counts_as_different() {
        let dir = temp("nohash");
        let (exe, _) = program(&dir);
        let (f, updates) = fake(None, "200 OK");
        let port = serve(f);
        assert_eq!(apply(&config(port), &exe, Duration::from_secs(5)).unwrap().outcome, "updated");
        assert_eq!(updates.lock().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_guest_that_cannot_take_updates_means_doing_it_by_hand() {
        let dir = temp("old");
        let (exe, _) = program(&dir);
        let (f, _) = fake(None, "404 Not Found");
        let port = serve(f);
        let r = apply(&config(port), &exe, Duration::from_secs(1)).unwrap();
        assert_eq!(r.outcome, "manual");
        assert!(r.detail.contains("too old"), "{}", r.detail);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refused_update_says_why() {
        let dir = temp("refused");
        let (exe, _) = program(&dir);
        let (f, _) = fake(Some("0".repeat(64).as_str()), "500 Internal Server Error");
        let port = serve(f);
        let r = apply(&config(port), &exe, Duration::from_secs(1)).unwrap();
        assert_eq!(r.outcome, "manual");
        assert!(r.detail.contains("500"), "{}", r.detail);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_guest_that_never_comes_back_with_the_new_program_is_given_up_on() {
        let dir = temp("silent");
        let (exe, _) = program(&dir);
        // Takes the update (200) but keeps reporting the old hash.
        let (mut f, _) = fake(Some("0".repeat(64).as_str()), "200 OK");
        f.adopt = false;
        let port = serve(f);
        let started = Instant::now();
        let r = apply(&config(port), &exe, Duration::from_secs(1)).unwrap();
        assert_eq!(r.outcome, "manual");
        assert!(r.detail.contains("did not answer"), "{}", r.detail);
        assert!(started.elapsed() >= Duration::from_secs(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_answer_at_all_is_an_error_not_a_manual_update() {
        let dir = temp("offline");
        let (exe, _) = program(&dir);
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        assert!(apply(&config(port), &exe, Duration::from_secs(1)).unwrap_err().contains("does not answer"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_by_hand_files_go_into_the_shared_folder() {
        let dir = temp("manual");
        let (exe, _) = program(&dir);
        let share = dir.join("share");
        std::fs::create_dir_all(&share).unwrap();
        let out = write_manual(&share, &exe).unwrap();
        assert_eq!(std::fs::read(share.join("guest-service.exe")).unwrap(), b"MZ the new program");
        let script = std::fs::read_to_string(share.join("update-guest.ps1")).unwrap();
        assert!(script.contains("Stop-ScheduledTask") && script.contains("\r\n") && !script.replace("\r\n", "").contains('\n'));
        assert!(out.command.ends_with("update-guest.ps1") && out.command.contains(r"\\host.lan\Data"), "{}", out.command);
        assert!(write_manual(&dir.join("missing"), &exe).unwrap_err().contains("does not exist"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_are_hashed() {
        let dir = temp("hash");
        let (exe, hash) = program(&dir);
        assert_eq!(sha256_file(&exe).unwrap(), hash);
        assert!(sha256_file(&dir.join("none")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
