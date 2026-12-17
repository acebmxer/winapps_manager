//! Installs a Windows machine: the work behind the wizard's last step.
//!
//! It runs on its own thread and keeps a status (a list of steps and the
//! latest log lines) that the window reads once a second. Steps:
//! download the container image, prepare the folders and OEM files, create and
//! start the container, wait while Windows installs itself, wait for the guest
//! service inside Windows to answer, then keep the settings and the password
//! (and, for the only machine, winapps.conf). The machine counts as installed
//! only when the guest service answers with the machine's own token. Every
//! install has its own status, found by the machine's id, so several can run
//! side by side; the machines that exist already are not touched.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::engine::{self, Engine};
use crate::machine::{self, MachineConfig, CUSTOM_EDITION, IMAGE};
use crate::{guest, oem, secret, winapps_conf};

/// The longest the install waits for the guest service to answer: Windows
/// downloads, installs itself, signs in once and runs the OEM script first.
const WINDOWS_WAIT: Duration = Duration::from_secs(3 * 60 * 60);
/// How often the container is looked at while Windows installs.
const POLL: Duration = Duration::from_secs(3);
const LOG_KEPT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Waiting,
    Running,
    Done,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub id: &'static str,
    pub title: &'static str,
    pub state: StepState,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallStatus {
    /// The id of the machine being installed (or that was, for a finished or failed install).
    pub machine: Option<String>,
    /// What the machine is called.
    pub name: String,
    /// An install is in progress.
    pub running: bool,
    /// The last install finished without error.
    pub done: bool,
    pub error: Option<String>,
    pub steps: Vec<Step>,
    /// The latest lines of what the container program and Windows printed.
    pub log: Vec<String>,
    /// Where the machine's screen can be watched in a browser, once it runs.
    pub browser_url: Option<String>,
}

const STEPS: [(&str, &str); 7] = [
    ("pull", "Download the Windows container image"),
    ("prepare", "Prepare the install folder"),
    ("create", "Create the container"),
    ("start", "Start the container"),
    ("windows", "Install Windows and the WinApps service in it"),
    ("unmount", "Remove the ISO file from the container"),
    ("finish", "Save the settings and the password"),
];

impl InstallStatus {
    fn idle() -> Self {
        InstallStatus {
            machine: None,
            name: String::new(),
            running: false,
            done: false,
            error: None,
            steps: Vec::new(),
            log: Vec::new(),
            browser_url: None,
        }
    }

    fn started(machine: &str, name: &str) -> Self {
        let steps = STEPS.iter().map(|(id, title)| Step { id, title, state: StepState::Waiting, detail: String::new() }).collect();
        InstallStatus {
            machine: Some(machine.to_string()),
            name: name.to_string(),
            running: true,
            done: false,
            error: None,
            steps,
            log: Vec::new(),
            browser_url: None,
        }
    }
}

/// One install: what the window shows, the machine it makes, and whether it was cancelled.
struct Entry {
    status: InstallStatus,
    config: MachineConfig,
    cancel: bool,
}

/// The installs of this run of the app, by machine id: running, stopped with an
/// error, or finished and not yet looked at.
static INSTALLS: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

fn with_installs<T>(f: impl FnOnce(&mut HashMap<String, Entry>) -> T) -> T {
    let mut guard = INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// Changes the status of the install of the machine `machine`; nothing happens when there is none.
fn with_status<T>(machine: &str, f: impl FnOnce(&mut InstallStatus) -> T) -> Option<T> {
    with_installs(|all| all.get_mut(machine).map(|e| f(&mut e.status)))
}

fn set_step(machine: &str, step: &str, state: StepState, detail: &str) {
    with_status(machine, |s| {
        if let Some(st) = s.steps.iter_mut().find(|st| st.id == step) {
            st.state = state;
            st.detail = detail.to_string();
        }
    });
}

fn log_line(machine: &str, line: &str) {
    let line = line.trim_end();
    if line.is_empty() {
        return;
    }
    with_status(machine, |s| {
        s.log.push(line.to_string());
        let extra = s.log.len().saturating_sub(LOG_KEPT);
        s.log.drain(..extra);
    });
}

fn cancelled(machine: &str) -> bool {
    with_installs(|all| all.get(machine).is_some_and(|e| e.cancel))
}

/// Whether the machine `id` is being installed right now.
pub fn installing(id: &str) -> bool {
    with_installs(|all| all.get(id).is_some_and(|e| e.status.running))
}

/// Every machine there is: the saved ones, and the ones being installed now
/// (their ports, folders and names are taken too).
pub fn known(app: &AppHandle) -> Result<Vec<MachineConfig>, String> {
    let mut machines = machine::list(app)?;
    let running: Vec<MachineConfig> = with_installs(|all| all.values().filter(|e| e.status.running).map(|e| e.config.clone()).collect());
    for config in running {
        if !machines.iter().any(|m| m.id == config.id) {
            machines.push(config);
        }
    }
    Ok(machines)
}

/// What the wizard collected.
pub struct Plan {
    pub config: MachineConfig,
    pub password: String,
    /// A Windows ISO the user chose (edition `custom`).
    pub iso: Option<PathBuf>,
}

impl Plan {
    fn validate(&self) -> Result<(), String> {
        self.config.validate()?;
        if self.password.is_empty() {
            return Err("The Windows password cannot be empty".to_string());
        }
        match (&self.iso, self.config.edition == CUSTOM_EDITION) {
            (Some(iso), true) => {
                let is_iso = iso.extension().is_some_and(|e| e.eq_ignore_ascii_case("iso"));
                if !iso.is_absolute() || !iso.is_file() || !is_iso {
                    return Err(format!("{} is not an ISO file", iso.display()));
                }
                if iso.display().to_string().contains([':', ',']) {
                    return Err("The ISO file's path cannot contain : or ,".to_string());
                }
                Ok(())
            }
            (None, true) => Err("Choose the ISO file to install from".to_string()),
            (Some(_), false) => Err("An ISO file only goes with the custom edition".to_string()),
            (None, false) => Ok(()),
        }
    }
}

/// The parts of the outside world the install needs, so tests can stand in.
pub trait World {
    fn engine(&self) -> &Engine;
    fn guest_exe(&self) -> Result<PathBuf, String>;
    fn guest_healthy(&self, port: u16, token: &str) -> bool;
    /// Saves the settings and the password, and winapps.conf when this is the only machine.
    fn keep(&self, config: &MachineConfig, password: &str) -> Result<String, String>;
    fn sleep(&self, d: Duration);
    /// How long to wait for Windows before giving up.
    fn give_up_after(&self) -> Duration;
}

/// The last line worth showing as progress.
fn latest_progress(log: &str) -> String {
    log.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

fn fail(machine: &str, step: &str, message: impl Into<String>) -> String {
    let message = message.into();
    set_step(machine, step, StepState::Failed, &message);
    message
}

/// The whole install. Returns the error that stopped it, if any.
pub fn run(world: &dyn World, plan: &Plan) -> Result<(), String> {
    plan.validate()?;
    let engine = world.engine();
    let mut config = plan.config.clone();
    config.guest_token = oem::new_token()?;
    config.keyring = false;
    let install_dir = PathBuf::from(&config.install_dir);
    let id = config.id.clone();
    let id = id.as_str();

    // 1. The image.
    set_step(id, "pull", StepState::Running, "");
    if engine.image_exists(IMAGE) {
        set_step(id, "pull", StepState::Skipped, "Already downloaded");
    } else {
        engine.pull(IMAGE, &mut |line| log_line(id, line)).map_err(|e| fail(id, "pull", e))?;
        set_step(id, "pull", StepState::Done, "");
    }
    if cancelled(id) {
        return Err("Cancelled".to_string());
    }

    // 2. Folders and OEM files.
    set_step(id, "prepare", StepState::Running, "");
    let exe = world.guest_exe().map_err(|e| fail(id, "prepare", e))?;
    config.create_dirs().map_err(|e| fail(id, "prepare", e))?;
    oem::write(&install_dir, &exe, &config.guest_token).map_err(|e| fail(id, "prepare", e))?;
    set_step(id, "prepare", StepState::Done, &config.install_dir);

    // 3. The container.
    set_step(id, "create", StepState::Running, "");
    engine::create(engine, &config, &plan.password, plan.iso.as_deref()).map_err(|e| fail(id, "create", e))?;
    set_step(id, "create", StepState::Done, "");

    // 4. Start.
    set_step(id, "start", StepState::Running, "");
    engine::act(engine, "start").map_err(|e| fail(id, "start", e))?;
    with_status(id, |s| s.browser_url = Some(machine::browser_url(config.web_port)));
    set_step(id, "start", StepState::Done, "");

    // 5. Windows installs itself (the long part) and its OEM script starts the
    // guest service; the install is done when that answers with our token.
    // dockur's "Windows started successfully" line comes at the first boot of the
    // installer, so it says nothing about being finished.
    set_step(id, "windows", StepState::Running, "Starting");
    wait_for_guest(world, &config)?;
    set_step(id, "windows", StepState::Done, "");

    // 6. A custom ISO goes away again: the container is made anew without it.
    if plan.iso.is_some() {
        set_step(id, "unmount", StepState::Running, "");
        remount_without_iso(world, &config, &plan.password).map_err(|e| fail(id, "unmount", e))?;
        set_step(id, "unmount", StepState::Done, "");
    } else {
        set_step(id, "unmount", StepState::Skipped, "No ISO file was used");
    }

    // 7. Keep everything.
    set_step(id, "finish", StepState::Running, "");
    let note = world.keep(&config, &plan.password).map_err(|e| fail(id, "finish", e))?;
    oem::remove_token(&install_dir);
    set_step(id, "finish", StepState::Done, &note);
    Ok(())
}

fn wait_for_guest(world: &dyn World, config: &MachineConfig) -> Result<(), String> {
    let id = config.id.as_str();
    let limit = world.give_up_after();
    let mut waited = Duration::ZERO;
    loop {
        if cancelled(id) {
            return Err("Cancelled".to_string());
        }
        if world.guest_healthy(config.guest_port, &config.guest_token) {
            return Ok(());
        }
        let status = engine::status(world.engine());
        let log = world.engine().logs_tail(40);
        with_status(id, |s| s.log = log.lines().map(str::to_string).collect());
        if !matches!(status.state, "running" | "created" | "busy") {
            let tail: Vec<&str> = log.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(fail(
                id,
                "windows",
                format!("The container stopped before Windows was ready ({}). {}", status.state, tail.join(" ")),
            ));
        }
        if waited >= limit {
            return Err(fail(
                id,
                "windows",
                "Windows did not finish setting up in time, or the WinApps service in it did not answer. Open the machine in the browser view to see what Windows shows.",
            ));
        }
        set_step(id, "windows", StepState::Running, &latest_progress(&log));
        world.sleep(POLL);
        waited += POLL;
    }
}

/// Stops the machine, removes the container and makes it again without the ISO
/// file mounted (the Windows disk in the install folder stays), then starts it.
fn remount_without_iso(world: &dyn World, config: &MachineConfig, password: &str) -> Result<(), String> {
    let engine = world.engine();
    engine::act(engine, "stop")?;
    engine::remove(engine)?;
    engine::create(engine, config, password, None)?;
    engine::act(engine, "start")?;
    wait_for_guest(world, config)
}

// ---- The real world --------------------------------------------------------

struct Real {
    app: AppHandle,
    engine: Engine,
}

impl World for Real {
    fn engine(&self) -> &Engine {
        &self.engine
    }

    fn guest_exe(&self) -> Result<PathBuf, String> {
        let dir = self.app.path().resource_dir().map_err(|e| format!("Cannot find the app's files: {e}"))?;
        let exe = oem::guest_exe_path(&dir);
        if exe.is_file() {
            Ok(exe)
        } else {
            Err(format!(
                "The WinApps service program is missing from this build ({}). Build it with scripts/build-guest.sh.",
                exe.display()
            ))
        }
    }

    fn guest_healthy(&self, port: u16, token: &str) -> bool {
        guest::healthy(port, token)
    }

    /// Saves the machine and puts its password in the keyring (or, when there
    /// is no keyring, in a file in the machine's own folder that only the person
    /// can read). winapps.conf describes one machine, so it is updated only
    /// when this is the first one; a later machine leaves it as it is.
    fn keep(&self, config: &MachineConfig, password: &str) -> Result<String, String> {
        let mut config = config.clone();
        let mut note = match secret::available().and_then(|_| secret::store(&config.keyring_account(), password)) {
            Ok(()) => {
                config.keyring = true;
                "Password saved in the desktop keyring".to_string()
            }
            Err(why) => {
                secret::file_store(&machine::machine_dir(&self.app, &config.id)?, password)?;
                format!("{why}; the password is kept in a file that only you can read instead")
            }
        };
        let _one = KEEPING.lock().unwrap_or_else(|e| e.into_inner());
        let others = machine::list(&self.app)?.into_iter().filter(|m| m.id != config.id).count();
        machine::store(&self.app, &config)?;
        if others == 0 {
            winapps_conf::sync(&config, &secret::own_program())?;
            if !config.keyring {
                winapps_conf::set_password(password)?;
            }
            note.push_str("; winapps.conf points at this machine");
        } else {
            note.push_str("; winapps.conf was left as it is (Settings → WinApps can point it at this machine)");
        }
        Ok(note)
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn give_up_after(&self) -> Duration {
        WINDOWS_WAIT
    }
}

fn finish(machine: &str, result: Result<(), String>) {
    with_status(machine, |s| {
        s.running = false;
        match result {
            Ok(()) => s.done = true,
            Err(e) => s.error = Some(e),
        }
    });
}

/// Keeps `keep` (look at the machines, save this one, maybe write winapps.conf)
/// from running for two installs at once: the first to finish is the one
/// winapps.conf follows.
static KEEPING: Mutex<()> = Mutex::new(());

/// Starts the install of one machine on its own thread. Other machines can be
/// installing at the same time; the same machine cannot be started twice. The
/// machine must not clash with one that exists or is installing (id, name,
/// install folder, ports).
#[tauri::command]
pub fn install_start(app: AppHandle, config: MachineConfig, password: String, iso: Option<String>) -> Result<(), String> {
    let plan = Plan { config, password, iso: iso.map(PathBuf::from) };
    plan.validate()?;
    let id = plan.config.id.clone();
    // A second try after a failed install uses the same id and folder: only a running one is in the way.
    let others: Vec<MachineConfig> = known(&app)?.into_iter().filter(|m| m.id != id).collect();
    machine::check_new(&others, &plan.config)?;
    with_installs(|all| {
        if all.get(&id).is_some_and(|e| e.status.running) {
            return Err("This machine is already being installed".to_string());
        }
        all.insert(
            id.clone(),
            Entry { status: InstallStatus::started(&id, &plan.config.name), config: plan.config.clone(), cancel: false },
        );
        Ok(())
    })?;
    std::thread::spawn(move || {
        let world = Real { app, engine: Engine::for_config(&plan.config) };
        let result = run(&world, &plan);
        match &result {
            Ok(()) => crate::applog::record(&world.app, &format!("Install finished: {} is ready", plan.config.name)),
            Err(e) => crate::applog::record(&world.app, &format!("Install of {} stopped: {e}", plan.config.name)),
        }
        if let Err(e) = &result {
            if cancelled(&id) {
                // Cancelled: take away the container this install made.
                let _ = engine::remove(&world.engine);
            } else {
                log_line(&id, e);
            }
        }
        finish(&id, result);
    });
    Ok(())
}

/// How the install of the machine `machine` stands (idle when there is none).
#[tauri::command]
pub fn install_status(machine: String) -> InstallStatus {
    with_status(&machine, |s| s.clone()).unwrap_or_else(InstallStatus::idle)
}

/// Every install of this run of the app: running, stopped with an error, or
/// finished and not yet looked at. The machine picker lists the ones that are
/// not saved machines yet.
#[tauri::command]
pub fn install_list() -> Vec<InstallStatus> {
    let mut all: Vec<InstallStatus> = with_installs(|all| all.values().map(|e| e.status.clone()).collect());
    all.sort_by(|a, b| (a.name.to_lowercase(), &a.machine).cmp(&(b.name.to_lowercase(), &b.machine)));
    all
}

/// Stops the install of the machine `machine` and removes the container it made.
/// The downloaded Windows files in the install folder are kept for the next try.
#[tauri::command]
pub fn install_cancel(machine: String) {
    with_installs(|all| {
        if let Some(e) = all.get_mut(&machine) {
            e.cancel = true;
        }
    });
}

/// Opens the browser view of the machine `machine` (its screen) in the desktop's
/// browser: the address of the install in progress when that is this machine,
/// else of the saved machine.
#[tauri::command]
pub fn open_browser_view(app: AppHandle, machine: String) -> Result<(), String> {
    let installing_url = with_status(&machine, |s| s.browser_url.clone()).flatten();
    let url = match installing_url {
        Some(url) => url,
        None => machine::browser_url(machine::load(&app, &machine)?.ok_or("There is no Windows machine yet")?.web_port),
    };
    std::process::Command::new("xdg-open")
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "xdg-open is not installed; open the address yourself".to_string()
            } else {
                format!("Could not open the browser: {e}")
            }
        })
}

/// Forgets a finished or failed install of the machine `machine`. One that is running stays.
#[tauri::command]
pub fn install_reset(machine: String) {
    with_installs(|all| {
        if all.get(&machine).is_some_and(|e| !e.status.running) {
            all.remove(&machine);
        }
    });
}

/// Whether the folder can hold a new machine: no other machine uses it, it
/// exists as a folder or can be made, and it is empty or ours.
#[tauri::command]
pub fn check_install_dir(app: AppHandle, dir: String) -> Result<(), String> {
    check_dir(&known(&app)?, &dir)
}

fn check_dir(machines: &[MachineConfig], dir: &str) -> Result<(), String> {
    if let Some(other) = machines.iter().find(|m| machine::folders_clash(&m.install_dir, dir)) {
        return Err(format!("{} already uses that folder for its Windows disk. Choose another folder.", other.name));
    }
    let path = Path::new(dir);
    if !path.is_absolute() {
        return Err("The install folder must be a full path".to_string());
    }
    if path.exists() && !path.is_dir() {
        return Err("That path is a file, not a folder".to_string());
    }
    if path.is_dir() {
        let entries: Vec<String> = std::fs::read_dir(path)
            .map_err(|e| format!("Cannot read that folder: {e}"))?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let ours = ["storage", "oem"];
        if entries.iter().any(|n| !ours.contains(&n.as_str())) {
            return Err("That folder already holds other files. Choose an empty folder or one that does not exist yet.".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn the_latest_log_line_is_the_progress() {
        assert_eq!(latest_progress("a\n\nb  \n\n"), "b");
        assert_eq!(latest_progress(""), "");
    }

    fn plan(dir: &Path) -> Plan {
        let config = MachineConfig { install_dir: dir.display().to_string(), ..MachineConfig::default_for("/x") };
        Plan { config, password: "pw".into(), iso: None }
    }

    #[test]
    fn plans_are_checked() {
        let dir = std::env::temp_dir().join(format!("wam-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let iso = dir.join("win.iso");
        std::fs::write(&iso, b"x").unwrap();
        let txt = dir.join("win.txt");
        std::fs::write(&txt, b"x").unwrap();

        assert!(plan(&dir).validate().is_ok());
        assert!(Plan { password: String::new(), ..plan(&dir) }.validate().is_err());
        let custom = |iso: Option<PathBuf>| {
            let mut p = plan(&dir);
            p.config.edition = CUSTOM_EDITION.into();
            p.iso = iso;
            p
        };
        assert!(custom(Some(iso.clone())).validate().is_ok());
        assert!(custom(None).validate().is_err());
        assert!(custom(Some(txt)).validate().unwrap_err().contains("not an ISO"));
        assert!(custom(Some(dir.join("missing.iso"))).validate().is_err());
        assert!(Plan { iso: Some(iso), ..plan(&dir) }.validate().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn install_folders_are_checked() {
        let dir = std::env::temp_dir().join(format!("wam-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ok = |d: &Path| check_dir(&[], &d.display().to_string());
        assert!(check_dir(&[], "relative").is_err());
        assert!(ok(&dir).is_ok());
        std::fs::create_dir_all(dir.join("storage")).unwrap();
        assert!(ok(&dir).is_ok());
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(ok(&dir).unwrap_err().contains("other files"));
        assert!(ok(&dir.join("notes.txt")).unwrap_err().contains("file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_another_machine_uses_is_refused() {
        let dir = std::env::temp_dir().join(format!("wam-folder-taken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let other = MachineConfig { install_dir: dir.display().to_string(), ..MachineConfig::default_for("/x") };
        let message = check_dir(std::slice::from_ref(&other), &format!("{}/", dir.display())).unwrap_err();
        assert!(message.contains(&other.name) && message.contains("Choose another folder"), "{message}");
        assert!(check_dir(&[other], &dir.join("second").display().to_string()).is_ok());
    }

    /// A pretend `podman` for the whole flow: remembers what it was asked,
    /// and answers `container exists`, `inspect`, `logs` from queues.
    struct Fake {
        dir: PathBuf,
        engine: Engine,
        health: RefCell<VecDeque<bool>>,
        kept: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(name: &str, with_exe: bool) -> Fake {
            let dir = std::env::temp_dir().join(format!("wam-flow-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            if with_exe {
                std::fs::write(dir.join("guest.exe"), b"MZ").unwrap();
            }
            // After a `create`, the container exists and `inspect` says "running".
            let script = format!(
                "echo \"$*\" >> {d}/calls\n\
                 case \"$1 $2\" in\n\
                 \"image exists\") exit 0 ;;\n\
                 \"container exists\") [ -f {d}/made ] && exit 0 || exit 1 ;;\n\
                 \"container inspect\") cat {d}/inspect ;;\n\
                 \"logs --tail\") cat {d}/log ;;\n\
                 esac\n\
                 case \"$1\" in create) touch {d}/made ;; rm) rm -f {d}/made ;; esac\n\
                 exit 0\n",
                d = dir.display()
            );
            let path = dir.join("podman");
            crate::test_support::write_script(&path, &script);
            let f = Fake {
                engine: Engine::with_program(crate::engine::EngineKind::Podman, &path),
                dir,
                health: RefCell::new(VecDeque::new()),
                kept: RefCell::new(Vec::new()),
            };
            std::fs::write(f.dir.join("inspect"), r#"[{"Config":{"Labels":{"io.github.acebmxer.winapps-manager":"1"}},"State":{"Status":"running","ExitCode":0,"Error":""}}]"#).unwrap();
            std::fs::write(f.dir.join("log"), "❯ Windows started successfully\n").unwrap();
            f
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default().lines().map(String::from).collect()
        }
    }

    impl World for Fake {
        fn engine(&self) -> &Engine {
            &self.engine
        }
        fn guest_exe(&self) -> Result<PathBuf, String> {
            let exe = self.dir.join("guest.exe");
            if exe.is_file() {
                Ok(exe)
            } else {
                Err("The WinApps service program is missing".to_string())
            }
        }
        fn guest_healthy(&self, _port: u16, _token: &str) -> bool {
            self.health.borrow_mut().pop_front().unwrap_or(true)
        }
        fn keep(&self, config: &MachineConfig, _password: &str) -> Result<String, String> {
            self.kept.borrow_mut().push(config.guest_token.clone());
            Ok("kept".to_string())
        }
        fn sleep(&self, _d: Duration) {}
        fn give_up_after(&self) -> Duration {
            Duration::from_secs(30)
        }
    }

    fn step_of(machine: &str, id: &str) -> Step {
        with_status(machine, |s| s.steps.iter().find(|st| st.id == id).cloned().unwrap()).unwrap()
    }

    fn step(id: &str) -> Step {
        step_of(machine::FIRST_ID, id)
    }

    /// Registers the install of the machine `id`, as `install_start` does.
    fn register(id: &str) {
        let config = MachineConfig { id: id.to_string(), ..MachineConfig::default_for("/x") };
        with_installs(|all| {
            all.insert(id.to_string(), Entry { status: InstallStatus::started(id, &config.name), config, cancel: false });
        });
    }

    fn start_fresh() {
        register(machine::FIRST_ID);
    }

    // The first machine's install is shared by the flow tests, so they run one after another.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn a_full_install_goes_through_every_step() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("full", true);
        start_fresh();
        let p = plan(&f.dir.join("machine"));
        // Not answering at first, as while Windows installs; then answering.
        f.health.borrow_mut().extend([false, false, true, true]);
        run(&f, &p).unwrap();
        let calls = f.calls();
        assert!(calls.iter().any(|c| c.starts_with("create ") && c.contains("-e PASSWORD")), "{calls:?}");
        assert!(calls.iter().any(|c| c == "start winapps-manager"));
        for id in ["pull", "prepare", "create", "start", "windows", "finish"] {
            assert!(matches!(step(id).state, StepState::Done | StepState::Skipped), "{id}: {:?}", step(id));
        }
        assert_eq!(step("unmount").state, StepState::Skipped);
        // The token went to the OEM folder, then to the settings, then out of the OEM folder.
        assert_eq!(f.kept.borrow().len(), 1);
        assert_eq!(f.kept.borrow()[0].len(), 64);
        assert!(f.dir.join("machine/oem/setup.ps1").exists());
        assert!(!f.dir.join("machine/oem/token.txt").exists());
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn a_custom_iso_is_unmounted_by_making_the_container_again() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("iso", true);
        start_fresh();
        let iso = f.dir.join("win.iso");
        std::fs::write(&iso, b"x").unwrap();
        let mut p = plan(&f.dir.join("machine"));
        p.config.edition = CUSTOM_EDITION.into();
        p.iso = Some(iso);
        run(&f, &p).unwrap();
        let creates: Vec<String> = f.calls().into_iter().filter(|c| c.starts_with("create ")).collect();
        assert_eq!(creates.len(), 2);
        assert!(creates[0].contains(":/custom.iso:ro"));
        assert!(!creates[1].contains("custom.iso"));
        assert!(f.calls().iter().any(|c| c == "stop winapps-manager") && f.calls().iter().any(|c| c.starts_with("rm ")));
        assert_eq!(step("unmount").state, StepState::Done);
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn a_missing_guest_program_stops_before_anything_is_created() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("noexe", false);
        start_fresh();
        let err = run(&f, &plan(&f.dir.join("machine"))).unwrap_err();
        assert!(err.contains("missing"));
        assert_eq!(step("prepare").state, StepState::Failed);
        assert_eq!(step("create").state, StepState::Waiting);
        assert!(f.calls().iter().all(|c| !c.starts_with("create ")));
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn a_container_that_stops_early_fails_the_windows_step_with_its_last_lines() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("died", true);
        start_fresh();
        std::fs::write(
            f.dir.join("inspect"),
            r#"[{"Config":{"Labels":{"io.github.acebmxer.winapps-manager":"1"}},"State":{"Status":"exited","ExitCode":68,"Error":""}}]"#,
        )
        .unwrap();
        std::fs::write(f.dir.join("log"), "❯ Downloading win.iso\nERROR: Failed to download\n").unwrap();
        // A stopped container does not answer.
        f.health.borrow_mut().extend([false; 5]);
        let err = run(&f, &plan(&f.dir.join("machine"))).unwrap_err();
        assert!(err.contains("stopped before Windows was ready") && err.contains("Failed to download"), "{err}");
        assert_eq!(step("windows").state, StepState::Failed);
        assert_eq!(step("finish").state, StepState::Waiting);
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn a_cancel_stops_the_install() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("cancel", true);
        start_fresh();
        install_cancel(machine::FIRST_ID.to_string());
        assert_eq!(run(&f, &plan(&f.dir.join("machine"))), Err("Cancelled".to_string()));
        assert!(f.calls().iter().all(|c| !c.starts_with("create ")));
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn two_installs_keep_their_own_status_and_their_own_cancel() {
        register("wam-one");
        register("wam-two");
        set_step("wam-one", "pull", StepState::Running, "first");
        set_step("wam-two", "pull", StepState::Done, "second");
        log_line("wam-two", "only the second prints this");
        with_status("wam-one", |s| s.browser_url = Some("http://127.0.0.1:1/".into()));
        install_cancel("wam-two".to_string());

        let (one, two) = (install_status("wam-one".into()), install_status("wam-two".into()));
        assert_eq!((one.steps[0].state, one.steps[0].detail.as_str()), (StepState::Running, "first"));
        assert_eq!((two.steps[0].state, two.steps[0].detail.as_str()), (StepState::Done, "second"));
        assert!(one.log.is_empty() && two.log.len() == 1);
        assert!(one.browser_url.is_some() && two.browser_url.is_none());
        assert!(!cancelled("wam-one") && cancelled("wam-two"));
        assert!(installing("wam-one") && installing("wam-two") && !installing("wam-none"));

        // One finishing leaves the other running; a finished one can be forgotten, a running one cannot.
        finish("wam-one", Ok(()));
        assert!(install_status("wam-one".into()).done && installing("wam-two"));
        install_reset("wam-two".into());
        assert!(installing("wam-two"));
        install_reset("wam-one".into());
        assert_eq!(install_status("wam-one".into()).machine, None);
        let listed: Vec<Option<String>> = install_list().into_iter().map(|s| s.machine).collect();
        assert!(listed.contains(&Some("wam-two".to_string())) && !listed.contains(&Some("wam-one".to_string())));
        with_installs(|all| all.remove("wam-two"));
    }

    #[test]
    fn an_install_that_never_answers_gives_up_with_a_hint() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let f = Fake::new("silent", true);
        start_fresh();
        f.health.borrow_mut().extend(std::iter::repeat_n(false, 100));
        let err = run(&f, &plan(&f.dir.join("machine"))).unwrap_err();
        assert!(err.contains("browser view"), "{err}");
        assert_eq!(step("windows").state, StepState::Failed);
        assert!(f.kept.borrow().is_empty());
        std::fs::remove_dir_all(&f.dir).unwrap();
    }
}
