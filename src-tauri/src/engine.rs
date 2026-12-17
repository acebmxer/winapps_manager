//! Runs the Windows machine's container with Podman or Docker (whichever was
//! chosen when the machine was made): create, start, stop, restart, pause,
//! resume, remove, and read its state.
//!
//! Everything goes through the `podman` or `docker` program with fixed argument
//! lists (no shell). The app only ever touches the container of a machine it
//! knows (`winapps-manager`, or `winapps-manager-<id>` for the others) when it
//! carries the app's own label; a container with that name from anywhere else
//! is reported and left alone.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::machine::{self, MachineConfig, CONTAINER, IMAGE, LABEL};

/// The programs that can run the Windows machine's container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    /// What every machine made before the choice existed uses.
    #[default]
    Podman,
    Docker,
}

impl EngineKind {
    pub const ALL: [EngineKind; 2] = [EngineKind::Podman, EngineKind::Docker];

    /// The program's name on the PATH, and the `WAFLAVOR` value WinApps uses for it.
    pub fn program(self) -> &'static str {
        match self {
            EngineKind::Podman => "podman",
            EngineKind::Docker => "docker",
        }
    }

    /// The name the window shows.
    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Podman => "Podman",
            EngineKind::Docker => "Docker",
        }
    }
}

/// Podman or Docker, found on the PATH (or another program in tests), working
/// on the container of one machine.
pub struct Engine {
    kind: EngineKind,
    program: OsString,
    /// The container this engine acts on.
    pub(crate) container: String,
}

impl Engine {
    /// The program, acting on the first machine's container.
    pub fn new(kind: EngineKind) -> Self {
        Engine { kind, program: OsString::from(kind.program()), container: CONTAINER.to_string() }
    }

    /// The program and the container of this machine.
    pub fn for_config(cfg: &MachineConfig) -> Self {
        Engine { container: cfg.container.clone(), ..Engine::new(cfg.engine) }
    }

    /// The program and container of the saved machine `id`; Podman when there is no such machine.
    pub fn for_machine(app: &AppHandle, id: &str) -> Self {
        machine::load(app, id).ok().flatten().map_or_else(|| Engine::new(EngineKind::default()), |cfg| Engine::for_config(&cfg))
    }

    #[cfg(test)]
    pub(crate) fn with_program(kind: EngineKind, program: impl AsRef<std::ffi::OsStr>) -> Self {
        Engine { kind, program: program.as_ref().to_os_string(), container: CONTAINER.to_string() }
    }

    /// What is said when the program is not on this computer.
    fn missing(&self) -> String {
        format!("{} is not installed", self.kind.name())
    }

    fn spawn_failed(&self, e: &std::io::Error) -> String {
        if e.kind() == std::io::ErrorKind::NotFound {
            self.missing()
        } else {
            format!("Could not run {}: {e}", self.kind.program())
        }
    }

    /// Runs `<program> <args>`. `password` goes into the `PASSWORD` environment
    /// variable of that one process, for `-e PASSWORD` to pick up.
    pub(crate) fn run(&self, args: &[&str], password: Option<&str>) -> Result<Output, String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args).stdin(Stdio::null());
        if let Some(p) = password {
            cmd.env("PASSWORD", p);
        }
        cmd.output().map_err(|e| self.spawn_failed(&e))
    }

    /// Runs `<program> <args>` with `input` on its standard input.
    pub(crate) fn run_with_input(&self, args: &[&str], input: &str) -> Result<Output, String> {
        use std::io::Write;
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| self.spawn_failed(&e))?;
        if let Some(mut stdin) = child.stdin.take() {
            // The program may end before reading everything; its output says why.
            let _ = stdin.write_all(input.as_bytes());
        }
        child.wait_with_output().map_err(|e| format!("Could not run {}: {e}", self.kind.program()))
    }

    /// Whether the image is already in the program's storage.
    pub fn image_exists(&self, image: &str) -> bool {
        // Docker has no `image exists`; inspecting the image answers the same question.
        let args: [&str; 3] = match self.kind {
            EngineKind::Podman => ["image", "exists", image],
            EngineKind::Docker => ["image", "inspect", image],
        };
        self.run(&args, None).is_ok_and(|o| o.status.success())
    }

    /// The program's own version, e.g. "6.2.1".
    pub fn version(&self) -> Option<String> {
        let out = self.run_ok(&["version", "--format", "{{.Client.Version}}"], None).ok()?;
        Some(out.trim().to_string()).filter(|v| !v.is_empty())
    }

    /// `pull`, passing each line of its progress to `on_line`.
    pub fn pull(&self, image: &str, on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
        use std::io::{BufRead, BufReader};
        use std::sync::mpsc;
        let mut child = Command::new(&self.program)
            .args(["pull", image])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| self.spawn_failed(&e))?;
        // Podman prints its progress on standard error, Docker on standard
        // output (and its errors on standard error). Both are read at once so
        // neither pipe fills up and stops the program.
        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let _ = tx.send((false, line));
                }
            }));
        }
        if let Some(err) = child.stderr.take() {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let _ = tx.send((true, line));
                }
            }));
        }
        drop(tx);
        let mut last_error = String::new();
        for (is_error, line) in rx {
            if is_error {
                last_error.clone_from(&line);
            }
            if is_error == (self.kind == EngineKind::Podman) {
                on_line(&line);
            }
        }
        for reader in readers {
            let _ = reader.join();
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(complaint(self.kind, last_error.as_bytes()))
        }
    }

    /// The last `lines` lines the container printed, colours removed.
    pub fn logs_tail(&self, lines: usize) -> String {
        let n = lines.to_string();
        match self.run(&["logs", "--tail", &n, &self.container], None) {
            Ok(out) => strip_ansi(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))),
            Err(_) => String::new(),
        }
    }

    /// Runs `<program> <args>` and returns its output, or what it complained about.
    fn run_ok(&self, args: &[&str], password: Option<&str>) -> Result<String, String> {
        let out = self.run(args, password)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(complaint(self.kind, &out.stderr))
        }
    }

    /// Whether the machine's container exists.
    fn container_exists(&self) -> Result<bool, String> {
        match self.kind {
            EngineKind::Podman => {
                let out = self.run(&["container", "exists", &self.container], None)?;
                match out.status.code() {
                    Some(0) => Ok(true),
                    Some(1) => Ok(false),
                    _ => Err(complaint(self.kind, &out.stderr)),
                }
            }
            // Docker has no `container exists`: inspecting says "No such container".
            EngineKind::Docker => {
                let out = self.run(&["container", "inspect", "--format", "{{.Id}}", &self.container], None)?;
                if out.status.success() {
                    Ok(true)
                } else if String::from_utf8_lossy(&out.stderr).contains("No such container") {
                    Ok(false)
                } else {
                    Err(complaint(self.kind, &out.stderr))
                }
            }
        }
    }

    /// Whether Docker runs as root (the usual install). Podman here always runs
    /// as the person, so it is never "rootful" in this sense.
    pub fn is_rootful_docker(&self) -> bool {
        self.kind == EngineKind::Docker
            && self.run_ok(&["info", "--format", "{{.SecurityOptions}}"], None).is_ok_and(|options| !options.contains("rootless"))
    }

    /// Deletes `dir` with the rights the container's files were written with:
    /// they can belong to a user this person's account cannot delete. Podman
    /// maps them back with `unshare`; Docker's files belong to root, so a
    /// throwaway container that has the folder deletes them.
    pub(crate) fn remove_as_container_user(&self, dir: &Path) -> Result<(), String> {
        let target = dir.display().to_string();
        match self.kind {
            EngineKind::Podman => self.run_ok(&["unshare", "rm", "-rf", "--", &target], None).map(|_| ()),
            EngineKind::Docker => {
                let parent = dir.parent().ok_or("The folder has no parent folder")?;
                let name = dir.file_name().ok_or("The folder has no name")?.to_string_lossy().into_owned();
                let mount = format!("{}:/mnt", parent.display());
                let inside = format!("/mnt/{name}");
                self.run_ok(
                    &["run", "--rm", "--security-opt", "label=disable", "-v", &mount, "--entrypoint", "rm", IMAGE, "-rf", "--", &inside],
                    None,
                )
                .map(|_| ())
            }
        }
    }
}

/// `text` without terminal colour codes (`ESC [ ... m`).
pub(crate) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The program's error text, trimmed to something readable.
fn complaint(kind: EngineKind, stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    let text = text.strip_prefix("Error: ").unwrap_or(text);
    if text.is_empty() {
        return format!("{} failed without a message", kind.name());
    }
    let cut: String = text.chars().take(600).collect();
    if cut.len() < text.len() {
        format!("{cut}...")
    } else {
        cut
    }
}

/// Where the machine stands, as the window shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MachineStatus {
    /// `none` (no container yet), `created`, `running`, `paused`, `stopped`,
    /// `failed` (ended with an error), `busy` (stopping or removing),
    /// `foreign` (a container of that name that this app did not create) or
    /// `no-engine` (the program that runs it, Podman or Docker, is not installed).
    pub state: &'static str,
    pub exit_code: Option<i64>,
    /// What the program reported, for `failed` and `foreign`.
    pub detail: String,
}

impl MachineStatus {
    fn new(state: &'static str) -> Self {
        MachineStatus { state, exit_code: None, detail: String::new() }
    }
}

/// Exit code of a container that ended after a normal stop (128 + SIGTERM).
const EXIT_STOPPED: i64 = 143;

/// The status in the output of `container inspect` (the same list in Podman and Docker).
fn parse_status(json: &str, container: &str) -> Result<MachineStatus, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Unreadable container information: {e}"))?;
    let item = value.get(0).ok_or("No information came back for the container")?;
    let label = LABEL.split_once('=').unwrap_or((LABEL, ""));
    let ours = item.pointer("/Config/Labels").and_then(|l| l.get(label.0)).and_then(|v| v.as_str()) == Some(label.1);
    if !ours {
        return Ok(MachineStatus {
            detail: format!("A container named {container} already exists and was not created by WinApps-Manager"),
            ..MachineStatus::new("foreign")
        });
    }
    let state = item.get("State").ok_or("The container information has no state")?;
    let exit_code = state.get("ExitCode").and_then(|c| c.as_i64());
    let error = state.get("Error").and_then(|e| e.as_str()).unwrap_or("").to_string();
    let mut status = MachineStatus { exit_code, detail: error, ..MachineStatus::new("created") };
    status.state = match state.get("Status").and_then(|s| s.as_str()).unwrap_or("") {
        "running" => "running",
        "paused" => "paused",
        "created" | "configured" | "initialized" => "created",
        // 143 is 128 + SIGTERM: how Docker and Podman report a container that ended
        // after the normal stop signal, which is what the Stop button sends.
        "exited" | "stopped" if matches!(exit_code.unwrap_or(0), 0 | EXIT_STOPPED) => "stopped",
        "exited" | "stopped" | "dead" => "failed",
        "stopping" | "removing" | "restarting" => "busy",
        other => return Err(format!("Unknown container state: {other}")),
    };
    Ok(status)
}

pub(crate) fn status(engine: &Engine) -> MachineStatus {
    match engine.container_exists() {
        Ok(true) => {}
        Ok(false) => return MachineStatus::new("none"),
        Err(e) if e.contains("not installed") => return MachineStatus::new("no-engine"),
        Err(e) => return MachineStatus { detail: e, ..MachineStatus::new("failed") },
    }
    // Podman needs `--format json` for JSON; Docker's plain output already is.
    let name = engine.container.as_str();
    let args: &[&str] = match engine.kind {
        EngineKind::Podman => &["container", "inspect", "--format", "json", name],
        EngineKind::Docker => &["container", "inspect", name],
    };
    match engine.run_ok(args, None).and_then(|json| parse_status(&json, name)) {
        Ok(status) => status,
        Err(e) => MachineStatus { detail: e, ..MachineStatus::new("failed") },
    }
}

/// Fails unless the machine's container is this app's own.
fn require_ours(engine: &Engine) -> Result<MachineStatus, String> {
    let status = status(engine);
    match status.state {
        "no-engine" => Err(engine.missing()),
        "none" => Err("There is no Windows machine yet".to_string()),
        // `foreign`, or the program itself failing (no exit code): nothing to act on.
        // A machine that ended with an error has an exit code and can be started again.
        "foreign" | "failed" if status.exit_code.is_none() => Err(status.detail),
        _ => Ok(status),
    }
}

/// Creates the container (not started). Fails if a container of that name exists.
pub(crate) fn create(engine: &Engine, cfg: &MachineConfig, password: &str, iso: Option<&std::path::Path>) -> Result<(), String> {
    cfg.validate()?;
    if password.is_empty() {
        return Err("The Windows password cannot be empty".to_string());
    }
    if engine.container != cfg.container {
        return Err(format!("The engine works on {}, not on {}", engine.container, cfg.container));
    }
    match status(engine).state {
        "none" => {}
        "no-engine" => return Err(engine.missing()),
        _ => return Err(format!("A container named {} already exists", cfg.container)),
    }
    cfg.create_dirs()?;
    let mut args: Vec<&str> = vec!["create"];
    let own = cfg.create_args(iso);
    args.extend(own.iter().map(String::as_str));
    engine.run_ok(&args, Some(password)).map(|_| ())
}

/// Docker cannot shut down a paused container: `stop` waits the whole time
/// limit and then kills it. So a paused machine is resumed first.
fn resume_if_docker_paused(engine: &Engine, status: &MachineStatus) -> Result<(), String> {
    if engine.kind == EngineKind::Docker && status.state == "paused" {
        engine.run_ok(&["unpause", &engine.container], None)?;
    }
    Ok(())
}

/// `<program> <verb> <container>`, after checking the container is ours.
pub(crate) fn act(engine: &Engine, verb: &str) -> Result<(), String> {
    let status = require_ours(engine)?;
    if matches!(verb, "stop" | "restart") {
        resume_if_docker_paused(engine, &status)?;
    }
    engine.run_ok(&[verb, &engine.container], None).map(|_| ())
}

pub(crate) fn remove(engine: &Engine) -> Result<(), String> {
    let status = require_ours(engine)?;
    resume_if_docker_paused(engine, &status)?;
    // A running machine is stopped first (Windows gets up to two minutes to shut
    // down). The install folder is not touched.
    match engine.kind {
        EngineKind::Podman => engine.run_ok(&["rm", "--force", "--time", "120", &engine.container], None).map(|_| ()),
        // Docker's `rm --force` kills the container at once and has no time limit option.
        EngineKind::Docker => {
            engine.run_ok(&["stop", "-t", "120", &engine.container], None)?;
            engine.run_ok(&["rm", "--force", &engine.container], None).map(|_| ())
        }
    }
}

/// Runs a blocking container job off the window's thread.
async fn background<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn machine_status(app: AppHandle, machine: String) -> MachineStatus {
    tauri::async_runtime::spawn_blocking(move || {
        let saved = machine::load(&app, &machine).ok().flatten();
        let state = status(&saved.as_ref().map_or_else(|| Engine::new(EngineKind::default()), Engine::for_config));
        // With no machine yet, a missing Podman says nothing: Docker may be the one to use.
        if saved.is_none() && state.state == "no-engine" {
            MachineStatus::new("none")
        } else {
            state
        }
    })
    .await
    .unwrap_or_else(|e| MachineStatus { detail: e.to_string(), ..MachineStatus::new("failed") })
}

/// Runs one container action off the window's thread and notes how it went in the log.
async fn logged(app: AppHandle, id: String, verb: &'static str) -> Result<(), String> {
    let saved = machine::load(&app, &id).ok().flatten();
    let name = saved.as_ref().map_or_else(|| id.clone(), |cfg| cfg.name.clone());
    // Windows may have been made again since the last time: Remote Desktop must not
    // find a certificate saved for another one on this port (see `forget_certificate`).
    // Only when Windows starts, never when an app is opened.
    if let (Some(cfg), "start" | "restart") = (&saved, verb) {
        if let Err(e) = crate::live::forget_certificate(cfg.rdp_port) {
            crate::applog::record(&app, &format!("Machine {name}: {e}"));
        }
    }
    let result = background({
        let (app, id) = (app.clone(), id.clone());
        move || act(&Engine::for_machine(&app, &id), verb)
    })
    .await;
    // The kept USB devices go into a machine that has just started.
    if result.is_ok() && matches!(verb, "start" | "restart") {
        let app = app.clone();
        std::thread::spawn(move || crate::usb::attach_saved(&app, &id));
    }
    match &result {
        Ok(()) => crate::applog::record(&app, &format!("Machine {name}: {verb} done")),
        Err(e) => crate::applog::record(&app, &format!("Machine {name}: {verb} failed: {e}")),
    }
    result
}

#[tauri::command]
pub async fn machine_start(app: AppHandle, machine: String) -> Result<(), String> {
    logged(app, machine, "start").await
}

/// Stops Windows cleanly; this can take up to two minutes.
#[tauri::command]
pub async fn machine_stop(app: AppHandle, machine: String) -> Result<(), String> {
    logged(app, machine, "stop").await
}

#[tauri::command]
pub async fn machine_restart(app: AppHandle, machine: String) -> Result<(), String> {
    logged(app, machine, "restart").await
}

#[tauri::command]
pub async fn machine_pause(app: AppHandle, machine: String) -> Result<(), String> {
    logged(app, machine, "pause").await
}

#[tauri::command]
pub async fn machine_unpause(app: AppHandle, machine: String) -> Result<(), String> {
    logged(app, machine, "unpause").await
}

/// The container and, when asked, the Windows disk and setup files of the
/// machine described by `saved`. A machine whose container is already gone is
/// not an error, so a removal that stopped halfway can be run again.
fn take_away(engine: &Engine, saved: Option<&MachineConfig>, delete_data: bool) -> Result<(), String> {
    if status(engine).state != "none" {
        remove(engine)?;
    }
    match saved {
        Some(cfg) if delete_data => crate::maintenance::delete_data(engine, Path::new(&cfg.install_dir)),
        _ => Ok(()),
    }
}

/// Removes the machine `id`: its container, its saved settings, its password
/// (in the keyring, or in the file kept for it), the certificate Remote Desktop
/// saved for it and the list of apps read from Windows. With `delete_data` the Windows disk and setup files in the install
/// folder go too; without it they stay, and a new machine set up in the same
/// folder starts from them. The other machines, `winapps.conf`, the favourites
/// and custom apps, and the shared folder are never touched.
#[tauri::command]
pub async fn machine_remove(app: AppHandle, machine: String, delete_data: bool) -> Result<(), String> {
    let name = machine::load(&app, &machine).ok().flatten().map_or_else(|| machine.clone(), |cfg| cfg.name);
    let result = background({
        let app = app.clone();
        move || {
            let saved = machine::load(&app, &machine)?.ok_or("There is no such Windows machine")?;
            take_away(&Engine::for_config(&saved), Some(&saved), delete_data)?;
            if saved.keyring {
                crate::secret::forget(&saved.keyring_account())?;
            }
            // The certificate Remote Desktop saved for it must not stay for the next machine on this port.
            crate::live::forget_certificate(saved.rdp_port)?;
            // Its folder holds the settings, the list of apps and the password file.
            machine::forget(&app, &saved.id)
        }
    })
    .await;
    match &result {
        Ok(()) => crate::applog::record(
            &app,
            &format!("Machine {name}: removed, {}", if delete_data { "with its Windows disk" } else { "Windows disk kept" }),
        ),
        Err(e) => crate::applog::record(&app, &format!("Machine {name}: remove failed: {e}")),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn inspect(status: &str, exit: i64, labelled: bool) -> String {
        let labels = if labelled { r#"{"io.github.acebmxer.winapps-manager": "1"}"# } else { "{}" };
        format!(r#"[{{"Config": {{"Labels": {labels}}}, "State": {{"Status": "{status}", "ExitCode": {exit}, "Error": ""}}}}]"#)
    }

    #[test]
    fn states_are_read_from_podman() {
        let cases = [
            ("running", 0, "running"),
            ("paused", 0, "paused"),
            ("created", 0, "created"),
            ("configured", 0, "created"),
            ("exited", 0, "stopped"),
            ("stopped", 0, "stopped"),
            ("exited", 143, "stopped"),
            ("stopped", 143, "stopped"),
            ("exited", 137, "failed"),
            ("exited", 1, "failed"),
            ("dead", 0, "failed"),
            ("stopping", 0, "busy"),
            ("removing", 0, "busy"),
        ];
        for (podman, exit, ours) in cases {
            let s = parse_status(&inspect(podman, exit, true), CONTAINER).unwrap();
            assert_eq!((s.state, s.exit_code), (ours, Some(exit)), "{podman}");
        }
    }

    #[test]
    fn a_container_without_our_label_is_foreign() {
        let s = parse_status(&inspect("running", 0, false), "winapps-manager-m1a2b3c").unwrap();
        assert_eq!(s.state, "foreign");
        assert!(s.detail.contains("winapps-manager-m1a2b3c"));
    }

    #[test]
    fn odd_output_is_an_error_not_a_guess() {
        assert!(parse_status("not json", CONTAINER).is_err());
        assert!(parse_status("[]", CONTAINER).is_err());
        assert!(parse_status(&inspect("teleporting", 0, true), CONTAINER).is_err());
    }

    #[test]
    fn colour_codes_are_removed() {
        assert_eq!(strip_ansi("\u{1b}[1;34m❯ \u{1b}[1;36mStarting Windows\u{1b}[0m"), "❯ Starting Windows");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn podman_errors_are_tidied() {
        assert_eq!(complaint(EngineKind::Podman, b"Error: no such container\n"), "no such container");
        assert_eq!(complaint(EngineKind::Podman, b""), "Podman failed without a message");
        assert_eq!(complaint(EngineKind::Docker, b""), "Docker failed without a message");
        assert!(complaint(EngineKind::Docker, "x".repeat(2000).as_bytes()).len() < 700);
    }

    /// A stand-in `podman` or `docker`: logs each call, and answers from files
    /// in `dir`: `exists` (exit code for `container exists`; for Docker, 0 for
    /// a container that is there and anything else for "No such container"),
    /// `inspect` (its output), `fail` (when present, `create` and the verbs
    /// exit 125 with a message).
    struct Fake {
        dir: PathBuf,
        podman: Engine,
    }

    impl Fake {
        fn new(name: &str) -> Fake {
            Fake::of(EngineKind::Podman, name)
        }

        fn of(kind: EngineKind, name: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("wam-fake-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let script = format!(
                "echo \"$*\" >> {d}/calls\n[ -n \"$PASSWORD\" ] && echo seen >> {d}/password\n\
                 case \"$1 $2\" in\n\
                 \"container exists\") exit \"$(cat {d}/exists)\" ;;\n\
                 \"container inspect\")\n\
                 if [ \"$3\" = \"--format\" ] && [ \"$4\" = \"{{{{.Id}}}}\" ]; then\n\
                 [ \"$(cat {d}/exists)\" = 0 ] && exit 0\n\
                 echo 'Error response from daemon: No such container: winapps-manager' >&2; exit 1\n\
                 fi\n\
                 cat {d}/inspect ;;\n\
                 *) if [ -f {d}/fail ]; then echo 'Error: it broke' >&2; exit 125; fi ;;\n\
                 esac\n",
                d = dir.display()
            );
            let path = dir.join(kind.program());
            crate::test_support::write_script(&path, &script);
            let f = Fake { podman: Engine::with_program(kind, &path), dir };
            f.set("exists", "1");
            f
        }

        fn set(&self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default().lines().map(String::from).collect()
        }

        fn has(&self, file: &str) -> bool {
            self.dir.join(file).exists()
        }

        fn running(&self, labelled: bool) {
            self.set("exists", "0");
            self.set("inspect", &inspect("running", 0, labelled));
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn cfg(dir: &Path) -> MachineConfig {
        MachineConfig { install_dir: dir.display().to_string(), ..MachineConfig::default_for("/x") }
    }

    #[test]
    fn no_podman_program_is_reported() {
        let p = Engine::with_program(EngineKind::Podman, "/nonexistent/podman");
        assert_eq!(status(&p).state, "no-engine");
        assert_eq!(act(&p, "start"), Err("Podman is not installed".to_string()));
        let d = Engine::with_program(EngineKind::Docker, "/nonexistent/docker");
        assert_eq!(status(&d).state, "no-engine");
        assert_eq!(act(&d, "start"), Err("Docker is not installed".to_string()));
    }

    #[test]
    fn no_container_means_none() {
        let f = Fake::new("none");
        assert_eq!(status(&f.podman).state, "none");
        assert_eq!(act(&f.podman, "start"), Err("There is no Windows machine yet".to_string()));
        assert_eq!(f.calls(), ["container exists winapps-manager", "container exists winapps-manager"]);
    }

    #[test]
    fn verbs_reach_podman_for_our_container() {
        let f = Fake::new("verbs");
        f.running(true);
        for verb in ["start", "stop", "restart", "pause", "unpause"] {
            act(&f.podman, verb).unwrap();
            assert_eq!(f.calls().last().map(String::as_str), Some(format!("{verb} winapps-manager").as_str()));
        }
        remove(&f.podman).unwrap();
        assert_eq!(f.calls().last().map(String::as_str), Some("rm --force --time 120 winapps-manager"));
    }

    fn install_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-take-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("winapps/storage")).unwrap();
        std::fs::create_dir_all(dir.join("winapps/oem")).unwrap();
        std::fs::write(dir.join("winapps/storage/data.img"), "disk").unwrap();
        dir.join("winapps")
    }

    #[test]
    fn removing_the_machine_removes_the_container_and_keeps_the_disk_unless_asked() {
        let f = Fake::new("take-keep");
        f.running(true);
        let install = install_folder("keep");
        take_away(&f.podman, Some(&cfg(&install)), false).unwrap();
        assert_eq!(f.calls().last().map(String::as_str), Some("rm --force --time 120 winapps-manager"));
        assert!(install.join("storage/data.img").exists(), "the disk stays");
        take_away(&f.podman, Some(&cfg(&install)), true).unwrap();
        assert!(!install.exists(), "the disk goes when asked");
        std::fs::remove_dir_all(install.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_machine_whose_container_is_gone_can_still_have_its_disk_deleted() {
        let f = Fake::new("take-gone");
        let install = install_folder("gone");
        take_away(&f.podman, Some(&cfg(&install)), true).unwrap();
        assert!(f.calls().iter().all(|c| c.starts_with("container ")), "{:?}", f.calls());
        assert!(!install.exists());
        // Nothing saved and nothing in Podman: nothing to do, and no error.
        take_away(&f.podman, None, true).unwrap();
        std::fs::remove_dir_all(install.parent().unwrap()).unwrap();
    }

    #[test]
    fn nothing_is_deleted_when_the_container_cannot_be_removed() {
        let f = Fake::new("take-fail");
        f.running(true);
        f.set("fail", "");
        let install = install_folder("fail");
        assert_eq!(take_away(&f.podman, Some(&cfg(&install)), true), Err("it broke".to_string()));
        assert!(install.join("storage/data.img").exists());
        // A container this app did not create is left alone, and so is the disk.
        f.running(false);
        assert!(take_away(&f.podman, Some(&cfg(&install)), true).is_err());
        assert!(install.join("storage/data.img").exists());
        std::fs::remove_dir_all(install.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_foreign_container_is_never_touched() {
        let f = Fake::new("foreign");
        f.running(false);
        assert!(act(&f.podman, "stop").unwrap_err().contains("not created by WinApps-Manager"));
        assert!(remove(&f.podman).is_err());
        assert!(f.calls().iter().all(|c| c.starts_with("container ")), "{:?}", f.calls());
    }

    #[test]
    fn podman_failures_come_back_as_text() {
        let f = Fake::new("fail");
        f.running(true);
        f.set("fail", "");
        assert_eq!(act(&f.podman, "start"), Err("it broke".to_string()));
    }

    #[test]
    fn create_gives_podman_the_password_by_environment_only() {
        let f = Fake::new("create");
        let dir = f.dir.join("data");
        create(&f.podman, &cfg(&dir), "s3cret pass", None).unwrap();
        let call = f.calls().into_iter().find(|c| c.starts_with("create ")).unwrap();
        assert!(call.contains("--name winapps-manager") && call.contains("-e PASSWORD ") && !call.contains("s3cret"));
        assert!(f.has("password"));
        assert!(dir.join("storage").is_dir() && dir.join("oem").is_dir());
    }

    #[test]
    fn create_refuses_an_existing_container_an_empty_password_and_bad_settings() {
        let f = Fake::new("refuse");
        let dir = f.dir.join("data");
        assert!(create(&f.podman, &cfg(&dir), "", None).is_err());
        assert!(create(&f.podman, &MachineConfig { edition: "7".into(), ..cfg(&dir) }, "pw", None).is_err());
        f.running(true);
        assert!(create(&f.podman, &cfg(&dir), "pw", None).unwrap_err().contains("already exists"));
        assert!(f.calls().iter().all(|c| !c.starts_with("create ")));
        assert!(!dir.exists());
    }

    #[test]
    fn a_failed_create_is_an_error() {
        let f = Fake::new("createfail");
        f.set("fail", "");
        let dir = f.dir.join("data");
        assert_eq!(create(&f.podman, &cfg(&dir), "pw", None), Err("it broke".to_string()));
    }

    #[test]
    fn each_machine_acts_on_its_own_container_only() {
        let f = Fake::new("second");
        f.running(true);
        let second = MachineConfig { id: "m1a2b3c".into(), container: machine::container_name("m1a2b3c"), ..cfg(&f.dir.join("data2")) };
        let other = Engine { container: second.container.clone(), ..Engine::with_program(EngineKind::Podman, f.dir.join("podman")) };
        act(&other, "start").unwrap();
        assert_eq!(f.calls().last().map(String::as_str), Some("start winapps-manager-m1a2b3c"));
        remove(&other).unwrap();
        assert_eq!(f.calls().last().map(String::as_str), Some("rm --force --time 120 winapps-manager-m1a2b3c"));
        assert!(f.calls().iter().all(|c| !c.ends_with(" winapps-manager")), "the first machine is not touched: {:?}", f.calls());

        f.set("exists", "1");
        let dir = f.dir.join("data2");
        create(&other, &second, "pw", None).unwrap();
        let call = f.calls().into_iter().find(|c| c.starts_with("create ")).unwrap();
        assert!(call.contains("--name winapps-manager-m1a2b3c"), "{call}");
        // An engine for one machine never creates another machine's container.
        assert!(create(&f.podman, &second, "pw", None).unwrap_err().contains("not on winapps-manager-m1a2b3c"));
        assert!(dir.join("storage").is_dir());
    }

    // ---- Docker -------------------------------------------------------------

    #[test]
    fn docker_finds_no_container_by_its_no_such_container_answer() {
        let f = Fake::of(EngineKind::Docker, "docker-none");
        assert_eq!(status(&f.podman).state, "none");
        assert_eq!(act(&f.podman, "start"), Err("There is no Windows machine yet".to_string()));
        assert_eq!(f.calls(), ["container inspect --format {{.Id}} winapps-manager", "container inspect --format {{.Id}} winapps-manager"]);
    }

    #[test]
    fn docker_reads_the_state_from_its_plain_inspect_output() {
        let f = Fake::of(EngineKind::Docker, "docker-state");
        f.running(true);
        assert_eq!(status(&f.podman).state, "running");
        assert!(f.calls().contains(&"container inspect winapps-manager".to_string()), "{:?}", f.calls());
        f.running(false);
        assert_eq!(status(&f.podman).state, "foreign");
    }

    #[test]
    fn docker_stops_the_machine_cleanly_before_removing_it() {
        let f = Fake::of(EngineKind::Docker, "docker-remove");
        f.running(true);
        for verb in ["start", "stop", "restart", "pause", "unpause"] {
            act(&f.podman, verb).unwrap();
            assert_eq!(f.calls().last().map(String::as_str), Some(format!("{verb} winapps-manager").as_str()));
        }
        remove(&f.podman).unwrap();
        let calls = f.calls();
        assert_eq!(&calls[calls.len() - 2..], ["stop -t 120 winapps-manager", "rm --force winapps-manager"]);
    }

    #[test]
    fn docker_resumes_a_paused_machine_before_stopping_it() {
        let f = Fake::of(EngineKind::Docker, "docker-paused");
        f.set("exists", "0");
        f.set("inspect", &inspect("paused", 0, true));
        act(&f.podman, "stop").unwrap();
        let calls = f.calls();
        assert_eq!(&calls[calls.len() - 2..], ["unpause winapps-manager", "stop winapps-manager"]);
        remove(&f.podman).unwrap();
        let calls = f.calls();
        assert_eq!(&calls[calls.len() - 3..], ["unpause winapps-manager", "stop -t 120 winapps-manager", "rm --force winapps-manager"]);
        // Pausing and resuming are left as they are, and Podman is not asked to resume first.
        act(&f.podman, "unpause").unwrap();
        assert_eq!(f.calls().last().map(String::as_str), Some("unpause winapps-manager"));
        let p = Fake::new("podman-paused");
        p.set("exists", "0");
        p.set("inspect", &inspect("paused", 0, true));
        act(&p.podman, "stop").unwrap();
        assert!(!p.calls().iter().any(|c| c.starts_with("unpause")), "{:?}", p.calls());
    }

    #[test]
    fn docker_asks_whether_an_image_exists_by_inspecting_it() {
        let f = Fake::of(EngineKind::Docker, "docker-image");
        assert!(f.podman.image_exists(IMAGE));
        assert_eq!(f.calls(), [format!("image inspect {IMAGE}")]);
        let p = Fake::new("podman-image");
        assert!(p.podman.image_exists(IMAGE));
        assert_eq!(p.calls(), [format!("image exists {IMAGE}")]);
    }

    #[test]
    fn a_container_made_for_docker_is_made_with_the_same_arguments() {
        let f = Fake::of(EngineKind::Docker, "docker-create");
        let dir = f.dir.join("data");
        create(&f.podman, &cfg(&dir), "s3cret pass", None).unwrap();
        let call = f.calls().into_iter().find(|c| c.starts_with("create ")).unwrap();
        assert!(call.contains("--name winapps-manager") && call.contains("-e PASSWORD ") && !call.contains("s3cret"));
        assert!(f.has("password"));
    }

    #[test]
    fn docker_deletes_files_through_a_throwaway_container_and_podman_through_unshare() {
        let d = Fake::of(EngineKind::Docker, "docker-files");
        d.podman.remove_as_container_user(Path::new("/data/wam/storage")).unwrap();
        assert_eq!(
            d.calls(),
            [format!("run --rm --security-opt label=disable -v /data/wam:/mnt --entrypoint rm {IMAGE} -rf -- /mnt/storage")]
        );
        let p = Fake::new("podman-files");
        p.podman.remove_as_container_user(Path::new("/data/wam/storage")).unwrap();
        assert_eq!(p.calls(), ["unshare rm -rf -- /data/wam/storage"]);
    }

    #[test]
    fn docker_rootful_is_told_from_its_security_options() {
        let f = Fake::of(EngineKind::Docker, "docker-root");
        // The stand-in prints nothing for `info`: no "rootless" in it, so Docker runs as root.
        assert!(f.podman.is_rootful_docker());
        assert!(!Fake::new("podman-root").podman.is_rootful_docker());
    }

    /// A program that prints a progress line on standard output and another on
    /// standard error, then ends with `code`.
    fn puller(kind: EngineKind, name: &str, code: i32) -> (PathBuf, Engine) {
        let dir = std::env::temp_dir().join(format!("wam-pull-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(kind.program());
        crate::test_support::write_script(&path, &format!("echo 'out line'\necho 'err line' >&2\nexit {code}\n"));
        (dir, Engine::with_program(kind, &path))
    }

    #[test]
    fn podman_progress_is_read_from_standard_error_and_docker_progress_from_standard_output() {
        for (kind, shown) in [(EngineKind::Podman, "err line"), (EngineKind::Docker, "out line")] {
            let (dir, engine) = puller(kind, kind.program(), 0);
            let mut seen = Vec::new();
            engine.pull(IMAGE, &mut |l| seen.push(l.to_string())).unwrap();
            assert_eq!(seen, [shown], "{kind:?}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_failed_pull_gives_the_last_line_of_standard_error() {
        let (dir, engine) = puller(EngineKind::Docker, "docker-fail", 1);
        assert_eq!(engine.pull(IMAGE, &mut |_| {}), Err("err line".to_string()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
