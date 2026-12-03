//! What the Machine page shows about a running machine: the numbers from the
//! guest service, the container's log, and the buttons that open the machine's
//! desktop (Remote Desktop) or its browser view.

use std::io::Write;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::checks::{self, Launcher};
use crate::guest::{self, Metrics, WindowsInfo};
use crate::machine::{self, MachineConfig};
use crate::podman::Podman;
use crate::{applog, secret, winapps_conf};

/// The machine whose settings are saved, or why there is none.
fn saved(app: &AppHandle) -> Result<MachineConfig, String> {
    machine::load(app)?.ok_or_else(|| "There is no Windows machine yet".to_string())
}

#[derive(Debug, Serialize)]
pub struct MachineInfo {
    /// Podman's version, e.g. "6.2.1".
    runtime: Option<String>,
    /// The guest service's version; none when it does not answer.
    guest_version: Option<String>,
    /// Which Windows runs; none when the guest service does not answer, or is too old to say.
    windows: Option<WindowsInfo>,
}

#[derive(Deserialize)]
struct VersionBody {
    version: String,
}

/// Facts that do not change while the machine runs: asked once when it comes up.
#[tauri::command]
pub async fn machine_info(app: AppHandle) -> Result<MachineInfo, String> {
    let cfg = saved(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = Podman::new().version();
        let guest_version = guest::json::<VersionBody>(cfg.guest_port, &cfg.guest_token, "/version").ok().flatten().map(|v| v.version);
        let windows = guest::json::<WindowsInfo>(cfg.guest_port, &cfg.guest_token, "/windows").ok().flatten();
        MachineInfo { runtime, guest_version, windows }
    })
    .await
    .map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
pub struct Live {
    /// The guest service answers with this machine's token.
    guest_online: bool,
    metrics: Option<Metrics>,
    /// Whether someone is signed in over Remote Desktop.
    rdp_connected: Option<bool>,
}

/// The numbers that change: asked every few seconds while the machine runs.
#[tauri::command]
pub async fn machine_live(app: AppHandle) -> Result<Live, String> {
    let cfg = saved(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        if !guest::healthy(cfg.guest_port, &cfg.guest_token) {
            return Live { guest_online: false, metrics: None, rdp_connected: None };
        }
        #[derive(Deserialize)]
        struct Rdp {
            connected: bool,
        }
        let metrics = guest::json::<Metrics>(cfg.guest_port, &cfg.guest_token, "/metrics").ok().flatten();
        let rdp_connected = guest::json::<Rdp>(cfg.guest_port, &cfg.guest_token, "/rdp/status").ok().flatten().map(|r| r.connected);
        Live { guest_online: true, metrics, rdp_connected }
    })
    .await
    .map_err(|e| e.to_string())
}

/// The last lines the container printed (Windows setup and boot messages).
#[tauri::command]
pub async fn container_log(lines: Option<usize>) -> Result<String, String> {
    let n = lines.unwrap_or(400).clamp(1, 5000);
    tauri::async_runtime::spawn_blocking(move || Podman::new().logs_tail(n)).await.map_err(|e| e.to_string())
}

/// Sets Windows' clock to this computer's time. A Windows machine that was
/// paused or whose host slept keeps the old time. `Ok(false)` for a guest
/// service from before this existed.
#[tauri::command]
pub async fn sync_clock(app: AppHandle) -> Result<bool, String> {
    let cfg = saved(&app)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
        guest::post(cfg.guest_port, &cfg.guest_token, "/time/sync", &format!("{{\"unix\": {now}}}"))
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(e) = &result {
        applog::record(&app, &format!("Clock sync failed: {e}"));
    }
    result
}

/// What FreeRDP is given on its standard input (so the password is on no
/// command line): one argument per line.
fn desktop_arguments(cfg: &MachineConfig, password: &str) -> Result<String, String> {
    if password.contains(['\n', '\r']) {
        return Err("The Windows password has a line break in it, which Remote Desktop cannot take".to_string());
    }
    let lines = [
        format!("/v:127.0.0.1:{}", cfg.rdp_port),
        format!("/u:{}", cfg.username),
        format!("/p:{password}"),
        // Trust the machine's certificate the first time and remember it.
        "/cert:tofu".to_string(),
        "/dynamic-resolution".to_string(),
        "+clipboard".to_string(),
        "/sound".to_string(),
        "+auto-reconnect".to_string(),
        "/title:Windows (WinApps-Manager)".to_string(),
    ];
    Ok(lines.join("\n") + "\n")
}

/// Starts FreeRDP with `stdin_text` as its arguments, and returns at once.
/// `on_exit` is told how it ended.
fn spawn_freerdp(launcher: &Launcher, stdin_text: &str, on_exit: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    let mut child = Command::new(&launcher.program)
        .args(&launcher.args)
        .arg("/args-from:stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start FreeRDP ({}): {e}", launcher.program))?;
    child
        .stdin
        .take()
        .ok_or("No input for FreeRDP")?
        .write_all(stdin_text.as_bytes())
        .map_err(|e| format!("Could not give FreeRDP its arguments: {e}"))?;
    std::thread::spawn(move || {
        let end = match child.wait() {
            Ok(s) if s.success() => "Remote Desktop window closed".to_string(),
            Ok(s) => format!("Remote Desktop ended with {s}"),
            Err(e) => format!("Remote Desktop ended: {e}"),
        };
        on_exit(end);
    });
    Ok(())
}

/// The Windows password for signing in: from the keyring, or winapps.conf.
fn password_for(cfg: &MachineConfig) -> Result<String, String> {
    if cfg.keyring {
        secret::lookup(&cfg.username)
    } else {
        winapps_conf::password()
    }
}

/// Opens the whole Windows desktop in a Remote Desktop window.
#[tauri::command]
pub async fn open_desktop(app: AppHandle) -> Result<(), String> {
    let cfg = saved(&app)?;
    let result = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            let launcher = checks::find_freerdp()?;
            let text = desktop_arguments(&cfg, &password_for(&cfg)?)?;
            spawn_freerdp(&launcher, &text, move |end| applog::record(&app, &end))
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(()) => applog::record(&app, "Opened the Windows desktop"),
        Err(e) => applog::record(&app, &format!("Could not open the Windows desktop: {e}")),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MachineConfig {
        MachineConfig { username: "nick".into(), rdp_port: 47400, ..MachineConfig::default_for("/x") }
    }

    #[test]
    fn the_desktop_arguments_name_the_local_machine_and_hold_the_password() {
        let text = desktop_arguments(&cfg(), "p@ss w\"rd$1").unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "/v:127.0.0.1:47400");
        assert_eq!(lines[1], "/u:nick");
        assert_eq!(lines[2], "/p:p@ss w\"rd$1");
        assert!(lines.contains(&"/cert:tofu") && lines.contains(&"/sound") && lines.contains(&"+clipboard"));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn a_password_with_a_line_break_is_refused() {
        assert!(desktop_arguments(&cfg(), "a\nb").is_err());
        assert!(desktop_arguments(&cfg(), "a\rb").is_err());
    }

    #[test]
    fn freerdp_gets_its_arguments_on_stdin_only() {
        let dir = std::env::temp_dir().join(format!("wam-rdp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("fake-freerdp");
        crate::test_support::write_script(&program, &format!("echo \"$*\" > {d}/argv\ncat > {d}/stdin\nexit 3\n", d = dir.display()));
        let launcher = Launcher { program: program.display().to_string(), args: vec!["--first".into()] };
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_freerdp(&launcher, "/v:127.0.0.1:1\n/p:secret\n", move |end| tx.send(end).unwrap()).unwrap();
        let end = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(end.contains("exit status: 3"), "{end}");
        assert_eq!(std::fs::read_to_string(dir.join("argv")).unwrap().trim(), "--first /args-from:stdin");
        assert_eq!(std::fs::read_to_string(dir.join("stdin")).unwrap(), "/v:127.0.0.1:1\n/p:secret\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_freerdp_is_reported() {
        let launcher = Launcher { program: "/nonexistent/xfreerdp".into(), args: vec![] };
        assert!(spawn_freerdp(&launcher, "", |_| {}).unwrap_err().contains("Could not start FreeRDP"));
    }
}
