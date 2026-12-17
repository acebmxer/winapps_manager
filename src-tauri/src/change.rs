//! Changing a machine that already exists: CPU cores, memory, the shared folder
//! and USB passthrough. A container's settings cannot be changed once it is made,
//! so the container is made again with the new ones. Windows itself lives in the
//! install folder and is not touched.

use std::path::Path;

use serde::Deserialize;
use tauri::AppHandle;

use crate::engine::{self, Engine};
use crate::machine::{self, MachineConfig};
use crate::{applog, live};

#[derive(Debug, Deserialize)]
pub struct MachineChange {
    pub cpu_cores: u32,
    pub ram_gb: u32,
    /// A folder on this computer shared with Windows; none for no sharing.
    pub share_dir: Option<String>,
    pub usb_passthrough: bool,
}

/// `old` with the change applied, checked.
fn changed(old: &MachineConfig, change: &MachineChange) -> Result<MachineConfig, String> {
    let share_dir = change.share_dir.clone().filter(|d| !d.trim().is_empty());
    if let Some(dir) = &share_dir {
        if !Path::new(dir).is_dir() {
            return Err(format!("The shared folder {dir} does not exist"));
        }
    }
    let new = MachineConfig {
        cpu_cores: change.cpu_cores,
        ram_gb: change.ram_gb,
        share_dir,
        usb_passthrough: change.usb_passthrough,
        ..old.clone()
    };
    new.validate()?;
    Ok(new)
}

fn differs(a: &MachineConfig, b: &MachineConfig) -> bool {
    (a.cpu_cores, a.ram_gb, &a.share_dir, a.usb_passthrough) != (b.cpu_cores, b.ram_gb, &b.share_dir, b.usb_passthrough)
}

/// Stops the machine if it runs, makes the container again as `new`, and starts
/// it again if it was running. When the new container cannot be made, the old
/// one is made again so the machine is not lost. Returns whether it was running.
fn rebuild(engine: &Engine, old: &MachineConfig, new: &MachineConfig, password: &str) -> Result<bool, String> {
    let state = engine::status(engine).state;
    if state == "none" {
        return Err("There is no Windows machine yet".to_string());
    }
    let was_running = matches!(state, "running" | "paused");
    if state == "paused" {
        engine::act(engine, "unpause")?;
    }
    if was_running {
        engine::act(engine, "stop")?;
    }
    engine::remove(engine)?;
    if let Err(e) = engine::create(engine, new, password, None) {
        return Err(match engine::create(engine, old, password, None) {
            Ok(()) => {
                if was_running {
                    let _ = engine::act(engine, "start");
                }
                format!("{e}. The machine was put back as it was")
            }
            Err(again) => format!("{e}. The machine could not be put back either: {again}"),
        });
    }
    if was_running {
        engine::act(engine, "start")?;
    }
    Ok(was_running)
}

/// What this computer has, to bound the CPU and memory choices.
#[derive(Debug, serde::Serialize)]
pub struct HostResources {
    threads: u32,
    ram_gb: u32,
}

#[tauri::command]
pub fn host_resources() -> HostResources {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() as u32);
    let kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| crate::checks::parse_mem_total_kb(&t)).unwrap_or(0);
    HostResources { threads, ram_gb: (kb / 1024 / 1024) as u32 }
}

/// Whether the smart card service (pcscd) is running here: it is where FreeRDP finds readers.
#[tauri::command]
pub fn smartcard_service() -> bool {
    ["/run/pcscd/pcscd.comm", "/var/run/pcscd/pcscd.comm"].iter().any(|p| Path::new(p).exists())
}

/// Applies new CPU, memory, shared folder and USB settings to the machine
/// `machine` (this restarts it when it runs).
#[tauri::command]
pub async fn machine_change(app: AppHandle, machine: String, change: MachineChange) -> Result<(), String> {
    let result = tauri::async_runtime::spawn_blocking({
        let (app, machine) = (app.clone(), machine.clone());
        move || {
            if crate::install::installing(&machine) {
                return Err("Windows is being installed. Wait until that is done".to_string());
            }
            let old = live::saved(&app, &machine)?;
            let new = changed(&old, &change)?;
            if !differs(&old, &new) {
                return Ok(());
            }
            let password = live::password_for(&app, &old)?;
            let was_running = rebuild(&Engine::for_config(&old), &old, &new, &password)?;
            machine::store(&app, &new)?;
            if was_running {
                crate::usb::attach_saved(&app, &new.id);
            }
            Ok(())
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let name = machine::load(&app, &machine).ok().flatten().map_or(machine, |cfg| cfg.name);
    match &result {
        Ok(()) => applog::record(&app, &format!("Machine {name}: settings changed, the machine was made again")),
        Err(e) => applog::record(&app, &format!("Machine {name}: settings not changed: {e}")),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-change-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn old() -> MachineConfig {
        MachineConfig { username: "nick".into(), ..MachineConfig::default_for("/x") }
    }

    /// A machine whose install folder exists, for the tests that make a container.
    fn old_in(dir: &Path) -> MachineConfig {
        MachineConfig { install_dir: dir.display().to_string(), ..old() }
    }

    fn change(cpu: u32, ram: u32) -> MachineChange {
        MachineChange { cpu_cores: cpu, ram_gb: ram, share_dir: None, usb_passthrough: false }
    }

    #[test]
    fn a_change_is_applied_and_checked() {
        let new = changed(&old(), &change(6, 12)).unwrap();
        assert_eq!((new.cpu_cores, new.ram_gb, new.username.as_str()), (6, 12, "nick"));
        assert!(changed(&old(), &change(0, 4)).is_err());
        assert!(changed(&old(), &change(2, 1)).is_err());
    }

    #[test]
    fn the_shared_folder_has_to_exist_and_blank_means_none() {
        let dir = temp_dir("share");
        let with = MachineChange { share_dir: Some(dir.display().to_string()), ..change(4, 4) };
        assert_eq!(changed(&old(), &with).unwrap().share_dir.as_deref(), Some(dir.to_str().unwrap()));
        let missing = MachineChange { share_dir: Some(dir.join("nope").display().to_string()), ..change(4, 4) };
        assert!(changed(&old(), &missing).unwrap_err().contains("does not exist"));
        let blank = MachineChange { share_dir: Some("  ".into()), ..change(4, 4) };
        assert_eq!(changed(&old(), &blank).unwrap().share_dir, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_these_four_settings_count_as_a_change() {
        let a = old();
        assert!(!differs(&a, &a.clone()));
        assert!(differs(&a, &MachineConfig { ram_gb: 9, ..a.clone() }));
        assert!(differs(&a, &MachineConfig { share_dir: Some("/y".into()), ..a.clone() }));
        assert!(differs(&a, &MachineConfig { usb_passthrough: true, ..a.clone() }));
        assert!(!differs(&a, &MachineConfig { disk_gb: 999, ..a.clone() }));
    }

    /// A `podman` that keeps the container's state in `<dir>/state`, logs its calls
    /// to `<dir>/calls`, and refuses `create` when the arguments hold `refuse`.
    fn fake_podman(dir: &Path, state: &str, refuse: &str) -> Engine {
        std::fs::write(dir.join("state"), state).unwrap();
        let d = dir.display();
        let body = format!(
            r#"echo "$*" >> {d}/calls
state=$(cat {d}/state)
case "$1 $2" in
  "container exists") [ "$state" = none ] && exit 1; exit 0;;
  "container inspect") echo '[{{"Config": {{"Labels": {{"io.github.acebmxer.winapps-manager": "1"}}}}, "State": {{"Status": "'$state'", "ExitCode": 0, "Error": ""}}}}]'; exit 0;;
esac
case "$1" in
  stop) echo exited > {d}/state;;
  unpause|start) echo running > {d}/state;;
  rm) echo none > {d}/state;;
  create) case "$*" in *{refuse}*) echo "Error: no such device" >&2; exit 125;; esac; echo created > {d}/state;;
esac
exit 0
"#
        );
        let program = dir.join("podman");
        crate::test_support::write_script(&program, &body);
        Engine::with_program(crate::engine::EngineKind::Podman, program)
    }

    fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls")).unwrap_or_default().lines().map(String::from).collect()
    }

    #[test]
    fn a_running_machine_is_stopped_made_again_and_started() {
        let dir = temp_dir("rebuild");
        let engine = fake_podman(&dir, "running", "NEVER-MATCHES");
        let new = changed(&old_in(&dir), &change(2, 8)).unwrap();
        assert!(rebuild(&engine, &old_in(&dir), &new, "pw").unwrap());
        let verbs: Vec<String> =
            calls(&dir).into_iter().filter(|c| !c.starts_with("container")).map(|c| c.split(' ').next().unwrap().to_string()).collect();
        assert_eq!(verbs, ["stop", "rm", "create", "start"]);
        let create = calls(&dir).into_iter().find(|c| c.starts_with("create")).unwrap();
        assert!(create.contains("RAM_SIZE=8G") && create.contains("CPU_CORES=2"), "{create}");
        assert_eq!(std::fs::read_to_string(dir.join("state")).unwrap().trim(), "running");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_machine_that_was_off_stays_off() {
        let dir = temp_dir("off");
        let engine = fake_podman(&dir, "exited", "NEVER-MATCHES");
        assert!(!rebuild(&engine, &old_in(&dir), &changed(&old_in(&dir), &change(2, 8)).unwrap(), "pw").unwrap());
        assert!(!calls(&dir).iter().any(|c| c.starts_with("start") || c.starts_with("stop")));
        assert_eq!(std::fs::read_to_string(dir.join("state")).unwrap().trim(), "created");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_paused_machine_is_resumed_before_it_is_stopped() {
        let dir = temp_dir("paused");
        let engine = fake_podman(&dir, "paused", "NEVER-MATCHES");
        rebuild(&engine, &old_in(&dir), &changed(&old_in(&dir), &change(2, 8)).unwrap(), "pw").unwrap();
        let verbs: Vec<String> =
            calls(&dir).into_iter().filter(|c| !c.starts_with("container")).map(|c| c.split(' ').next().unwrap().to_string()).collect();
        assert_eq!(verbs, ["unpause", "stop", "rm", "create", "start"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn when_the_new_machine_cannot_be_made_the_old_one_comes_back() {
        let dir = temp_dir("refused");
        let engine = fake_podman(&dir, "running", "RAM_SIZE=8G");
        let e = rebuild(&engine, &old_in(&dir), &changed(&old_in(&dir), &change(2, 8)).unwrap(), "pw").unwrap_err();
        assert!(e.contains("no such device") && e.contains("put back as it was"), "{e}");
        let creates: Vec<String> = calls(&dir).into_iter().filter(|c| c.starts_with("create")).collect();
        assert_eq!(creates.len(), 2);
        assert!(creates[1].contains("RAM_SIZE=4G"), "{}", creates[1]);
        assert_eq!(std::fs::read_to_string(dir.join("state")).unwrap().trim(), "running");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_machine_means_nothing_to_change() {
        let dir = temp_dir("none");
        let engine = fake_podman(&dir, "none", "NEVER-MATCHES");
        assert_eq!(rebuild(&engine, &old_in(&dir), &old_in(&dir), "pw").unwrap_err(), "There is no Windows machine yet");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
