//! What the Machine page shows about a running machine: the numbers from the
//! guest service, the container's log, and the buttons that open the machine's
//! desktop (Remote Desktop) or its browser view.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::checks::{self, Launcher};
use crate::engine::Engine;
use crate::guest::{self, Metrics, WindowsInfo};
use crate::machine::{self, MachineConfig};
use crate::{applog, rdp_args, secret, winapps_conf};

/// The saved machine `id`, or why there is none.
pub(crate) fn saved(app: &AppHandle, id: &str) -> Result<MachineConfig, String> {
    machine::load(app, id)?.ok_or_else(|| {
        if crate::install::installing(id) {
            "Windows is being installed. Wait until that is done".to_string()
        } else {
            "There is no Windows machine yet".to_string()
        }
    })
}

#[derive(Debug, Serialize)]
pub struct MachineInfo {
    /// The version of Podman or Docker, e.g. "6.2.1".
    runtime: Option<String>,
    /// The guest service's version; none when it does not answer.
    guest_version: Option<String>,
    /// Whether the guest service is the program this app carries: false when
    /// it should be updated, none when that cannot be told.
    guest_current: Option<bool>,
    /// Which Windows runs; none when the guest service does not answer, or is too old to say.
    windows: Option<WindowsInfo>,
}

#[derive(Deserialize)]
struct VersionBody {
    version: String,
}

/// Facts that do not change while the machine runs: asked once when it comes up.
#[tauri::command]
pub async fn machine_info(app: AppHandle, machine: String) -> Result<MachineInfo, String> {
    let cfg = saved(&app, &machine)?;
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = Engine::for_config(&cfg).version();
        let guest_version = guest::json::<VersionBody>(cfg.guest_port, &cfg.guest_token, "/version").ok().flatten().map(|v| v.version);
        let windows = guest::json::<WindowsInfo>(cfg.guest_port, &cfg.guest_token, "/windows").ok().flatten();
        let guest_current = crate::guest_update::is_current(&app, &cfg);
        MachineInfo { runtime, guest_version, guest_current, windows }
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
pub async fn machine_live(app: AppHandle, machine: String) -> Result<Live, String> {
    let cfg = saved(&app, &machine)?;
    let monitor_rdp = crate::settings::get_settings(app.clone()).rdp_monitoring;
    tauri::async_runtime::spawn_blocking(move || {
        if !guest::healthy(cfg.guest_port, &cfg.guest_token) {
            return Live { guest_online: false, metrics: None, rdp_connected: None };
        }
        #[derive(Deserialize)]
        struct Rdp {
            connected: bool,
        }
        let metrics = guest::json::<Metrics>(cfg.guest_port, &cfg.guest_token, "/metrics").ok().flatten();
        let rdp_connected = if monitor_rdp {
            guest::json::<Rdp>(cfg.guest_port, &cfg.guest_token, "/rdp/status").ok().flatten().map(|r| r.connected)
        } else {
            None
        };
        Live { guest_online: true, metrics, rdp_connected }
    })
    .await
    .map_err(|e| e.to_string())
}

/// The last lines the container printed (Windows setup and boot messages).
#[tauri::command]
pub async fn container_log(app: AppHandle, machine: String, lines: Option<usize>) -> Result<String, String> {
    let n = lines.unwrap_or(400).clamp(1, 5000);
    tauri::async_runtime::spawn_blocking(move || Engine::for_machine(&app, &machine).logs_tail(n)).await.map_err(|e| e.to_string())
}

/// Sets Windows' clock to this computer's time. A Windows machine that was
/// paused or whose host slept keeps the old time. `Ok(false)` for a guest
/// service from before this existed.
#[tauri::command]
pub async fn sync_clock(app: AppHandle, machine: String) -> Result<bool, String> {
    let cfg = saved(&app, &machine)?;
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

/// The first FreeRDP arguments of every window: where Windows is and who signs
/// in. They go to FreeRDP on its standard input, so the password is on no
/// command line.
pub(crate) fn connection_arguments(cfg: &MachineConfig, password: &str) -> Result<Vec<String>, String> {
    if password.contains(['\n', '\r']) {
        return Err("The Windows password has a line break in it, which Remote Desktop cannot take".to_string());
    }
    Ok(vec![
        format!("/v:127.0.0.1:{}", cfg.rdp_port),
        format!("/u:{}", cfg.username),
        format!("/p:{password}"),
        // Trust the machine's certificate the first time and remember it.
        "/cert:tofu".to_string(),
    ])
}

/// The folders where FreeRDP keeps the certificates it has trusted, one file per
/// `<address>_<port>.pem`: its own (`$XDG_CONFIG_HOME/freerdp/server`, else
/// `~/.config/freerdp/server`) and the Flatpak one's.
fn certificate_dirs(config_home: Option<PathBuf>, home: Option<PathBuf>) -> Vec<PathBuf> {
    let config = config_home.filter(|d| d.is_absolute()).or_else(|| home.as_ref().map(|h| h.join(".config")));
    let flatpak = home.map(|h| h.join(".var/app").join(checks::FREERDP_FLATPAK).join("config"));
    config.into_iter().chain(flatpak).map(|d| d.join("freerdp/server")).collect()
}

/// Deletes the certificate FreeRDP saved for the machine on `port` of this
/// computer, so the next connection trusts whatever Windows has now. `/cert:tofu`
/// asks before accepting a different certificate, and a window started by this
/// app has no terminal to ask in: it would wait for ever, showing nothing. A new
/// Windows on a port an earlier machine used has a different certificate. Only
/// the one file of this machine's own address and port is deleted.
fn forget_certificate_in(dirs: &[PathBuf], port: u16) -> Result<(), String> {
    for dir in dirs {
        let file = dir.join(format!("127.0.0.1_{port}.pem"));
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not delete the saved certificate of Windows ({}): {e}", file.display())),
        }
    }
    Ok(())
}

/// `forget_certificate_in` for FreeRDP's folders on this computer.
pub(crate) fn forget_certificate(port: u16) -> Result<(), String> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    forget_certificate_in(&certificate_dirs(var("XDG_CONFIG_HOME"), var("HOME")), port)
}

/// What FreeRDP is given for the whole desktop: one argument per line.
fn desktop_arguments(cfg: &MachineConfig, password: &str) -> Result<String, String> {
    let mut lines = connection_arguments(cfg, password)?;
    lines.extend(["/dynamic-resolution", "+clipboard", "/sound", "+auto-reconnect", "/title:Windows (WinApps-Manager)"].map(String::from));
    Ok(lines.join("\n") + "\n")
}

/// Starts FreeRDP with `stdin_text` as its arguments, and returns at once.
/// `on_exit` is told how it ended.
fn spawn_freerdp(launcher: &Launcher, stdin_text: &str, on_exit: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    spawn_freerdp_status(launcher, stdin_text, move |end, why| {
        let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
        on_exit(match end {
            Ok(s) if s.success() => "Remote Desktop window closed".to_string(),
            Ok(s) => format!("Remote Desktop ended with {s}{why}"),
            Err(e) => format!("Remote Desktop ended: {e}"),
        })
    })
}

/// How many of FreeRDP's last complaints are kept to say why it ended.
const KEPT_COMPLAINTS: usize = 3;

/// What FreeRDP's error output says went wrong: the last few lines that are
/// complaints about this connection, without its log prefix. FreeRDP also
/// prints errors that mean nothing here (no Kerberos realm, no FUSE device),
/// and a banner of `@` signs around the certificate warnings.
fn complaints(output: &str) -> String {
    const NOISE: [&str; 7] = ["Kerberos", "kerberos", "TODO", "fuse", "rdpsnd", "x509_utils_from_pem", "[WARN]"];
    let lines: Vec<&str> = output
        .lines()
        .filter(|l| l.contains("[ERROR]") && !NOISE.iter().any(|n| l.contains(n)))
        .filter_map(|l| l.rsplit_once("]: ").map(|(_, message)| message.trim()))
        .filter(|m| m.chars().any(|c| c.is_alphanumeric()))
        .collect();
    let start = lines.len().saturating_sub(KEPT_COMPLAINTS);
    lines[start..].iter().map(|l| l.chars().take(200).collect::<String>()).collect::<Vec<_>>().join("; ")
}

/// Like `spawn_freerdp`, but `on_exit` gets the exit status itself and what
/// FreeRDP complained about (empty when it said nothing that matters).
pub(crate) fn spawn_freerdp_status(
    launcher: &Launcher,
    stdin_text: &str,
    on_exit: impl FnOnce(std::io::Result<std::process::ExitStatus>, String) + Send + 'static,
) -> Result<(), String> {
    let mut child = Command::new(&launcher.program)
        .args(&launcher.args)
        .arg("/args-from:stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start FreeRDP ({}): {e}", launcher.program))?;
    child
        .stdin
        .take()
        .ok_or("No input for FreeRDP")?
        .write_all(stdin_text.as_bytes())
        .map_err(|e| format!("Could not give FreeRDP its arguments: {e}"))?;
    let stderr = child.stderr.take();
    std::thread::spawn(move || {
        // Read to the end whatever it says, so FreeRDP never waits on a full pipe.
        let mut output = String::new();
        if let Some(mut stderr) = stderr {
            let mut raw = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stderr, &mut raw);
            output = String::from_utf8_lossy(&raw).into_owned();
        }
        on_exit(child.wait(), complaints(&output));
    });
    Ok(())
}

/// The Windows password for signing in: from the keyring, or from the private
/// file kept for the machine, or (for the first machine, which an earlier
/// version made without such a file) from winapps.conf.
pub(crate) fn password_for(app: &AppHandle, cfg: &MachineConfig) -> Result<String, String> {
    if cfg.keyring {
        return secret::lookup(&cfg.keyring_account());
    }
    if let Some(password) = secret::file_lookup(&machine::machine_dir(app, &cfg.id)?) {
        return Ok(password);
    }
    if cfg.id == machine::FIRST_ID {
        return winapps_conf::password();
    }
    Err("No Windows password is saved for this machine".to_string())
}

/// Opens the whole Windows desktop in a Remote Desktop window.
#[tauri::command]
pub async fn open_desktop(app: AppHandle, machine: String) -> Result<(), String> {
    let cfg = saved(&app, &machine)?;
    let name = cfg.name.clone();
    let settings = crate::settings::get_settings(app.clone());
    let result = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            let launcher = checks::find_freerdp()?;
            let flags = winapps_conf::launch_flags(true)?;
            let text = rdp_args::apply(&desktop_arguments(&cfg, &password_for(&app, &cfg)?)?, &settings, &flags, true);
            spawn_freerdp(&launcher, &text, move |end| applog::record(&app, &end))
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(()) => applog::record(&app, &format!("Opened the desktop of {name}")),
        Err(e) => applog::record(&app, &format!("Could not open the desktop of {name}: {e}")),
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
    fn only_the_certificate_of_this_machines_own_address_and_port_is_forgotten() {
        let root = std::env::temp_dir().join(format!("wam-cert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("freerdp/server");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["127.0.0.1_47400.pem", "127.0.0.1_47403.pem", "127.0.0.1_3389.pem", "10.0.0.5_47400.pem"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        forget_certificate_in(&[dir.clone(), root.join("not-there")], 47400).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["10.0.0.5_47400.pem", "127.0.0.1_3389.pem", "127.0.0.1_47403.pem"]);
        // A second time, with the file already gone, is not an error.
        forget_certificate_in(&[dir], 47400).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_certificates_are_looked_for_where_freerdp_keeps_them() {
        let home = || Some(PathBuf::from("/home/u"));
        assert_eq!(
            certificate_dirs(None, home()),
            [PathBuf::from("/home/u/.config/freerdp/server"), PathBuf::from("/home/u/.var/app/com.freerdp.FreeRDP/config/freerdp/server")]
        );
        assert_eq!(certificate_dirs(Some(PathBuf::from("/cfg")), home())[0], PathBuf::from("/cfg/freerdp/server"));
        // A relative XDG_CONFIG_HOME is ignored, as the rest of the app does.
        assert_eq!(certificate_dirs(Some(PathBuf::from("cfg")), home())[0], PathBuf::from("/home/u/.config/freerdp/server"));
        assert!(certificate_dirs(None, None).is_empty());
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

    #[test]
    fn the_complaints_are_the_last_lines_that_matter() {
        let output = "[11:45:59:515] [14:0000000f] [ERROR][com.winpr.sspi.Kerberos] - [kerberos_AcquireCredentialsHandleA]: krb5_parse_name (no realm)\n\
            [11:45:59:515] [14:0000000f] [ERROR][com.freerdp.crypto] - [tls_print_certificate_name_mismatch_error]: @@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
            [11:45:59:515] [14:0000000f] [ERROR][com.freerdp.crypto] - [tls_print_new_certificate_warn]: The host key for 127.0.0.1:48400 has changed\n\
            [11:45:59:515] [14:0000000f] [ERROR][com.freerdp.crypto] - [tls_print_new_certificate_warn]: Host key verification failed.\n\
            [11:45:59:541] [14:0000000f] [ERROR][com.freerdp.channels.rdpsnd.client] - [rdpsnd_load_device_plugin]: pulse entry returns error 12\n\
            [11:45:59:541] [14:0000000f] [WARN][com.freerdp.client.x11] - [xf_Pointer_get_window]: Invalid appWindow\n\
            fuse: device not found, try 'modprobe fuse' first\n";
        assert_eq!(complaints(output), "The host key for 127.0.0.1:48400 has changed; Host key verification failed.");
        assert_eq!(complaints(""), "");
        assert_eq!(complaints("[x] [y] [ERROR][a] - [b]: one\n[x] [y] [ERROR][a] - [b]: two\n[x] [y] [ERROR][a] - [b]: three\n[x] [y] [ERROR][a] - [b]: four\n"), "two; three; four");
    }

    #[test]
    fn what_freerdp_complained_about_comes_with_how_it_ended() {
        let dir = std::env::temp_dir().join(format!("wam-rdp-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("fake-freerdp");
        crate::test_support::write_script(
            &program,
            "cat > /dev/null\necho '[1] [2] [ERROR][c] - [f]: Host key verification failed.' >&2\nexit 1\n",
        );
        let launcher = Launcher { program: program.display().to_string(), args: vec![] };
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_freerdp(&launcher, "/v:x\n", move |end| tx.send(end).unwrap()).unwrap();
        let end = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(end.contains("exit status: 1") && end.ends_with("(Host key verification failed.)"), "{end}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
