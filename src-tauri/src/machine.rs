//! The Windows machine's settings, and how they turn into the Podman container.
//!
//! The machine runs the `dockur/windows` image (Windows in QEMU with KVM) in
//! one rootless Podman container. Its settings are kept in `machine.json` in
//! the app config directory; the container is created from them with
//! `podman create` (see `podman.rs`). The Windows password is not part of the
//! settings: it is handed to Podman through the environment when the container
//! is created, so it is not on a command line and not in `machine.json`.

use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::settings::{config_dir, write_atomic};

/// The image, pinned so a new upstream version never changes a machine that
/// already works. Raise it deliberately, after testing.
pub const IMAGE: &str = "ghcr.io/dockur/windows:6.06";

/// The container's name. It is also how this app finds its own machine.
pub const CONTAINER: &str = "winapps-manager";

/// Marks a container as made by this app. The app never touches a container
/// with the same name that does not carry it.
pub const LABEL: &str = "io.github.acebmxer.winapps-manager=1";

/// Windows editions the image can install: `VERSION` values it understands.
pub const EDITIONS: [&str; 6] = ["11", "11l", "11e", "10", "10l", "10e"];

/// First port tried for the machine. WinBoat reserves 47270-47374, so this
/// starts above it and a machine of that app can run next to this one.
const FIRST_PORT: u16 = 47400;
const PORT_TRIES: u16 = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineConfig {
    /// A value from `EDITIONS`.
    pub edition: String,
    /// The language name the image expects, e.g. "English".
    pub language: String,
    /// The Windows account the apps run under.
    pub username: String,
    pub cpu_cores: u32,
    pub ram_gb: u32,
    pub disk_gb: u32,
    /// Where the machine's disk and the install files live.
    pub install_dir: String,
    /// Share the Linux home folder with Windows.
    pub share_home: bool,
    /// Host port for Remote Desktop (bound to 127.0.0.1 only).
    pub rdp_port: u16,
    /// Host port for the browser view of the machine (127.0.0.1 only).
    pub web_port: u16,
}

impl MachineConfig {
    /// Sensible starting values for a new machine in `install_dir`.
    pub fn default_for(install_dir: &str) -> Self {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() as u32);
        MachineConfig {
            edition: "11".into(),
            language: "English".into(),
            username: default_username(),
            cpu_cores: (threads / 2).clamp(2, 4),
            ram_gb: 4,
            disk_gb: 64,
            install_dir: install_dir.to_string(),
            share_home: false,
            rdp_port: FIRST_PORT,
            web_port: FIRST_PORT + 1,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !EDITIONS.contains(&self.edition.as_str()) {
            return Err(format!("Unknown Windows edition: {}", self.edition));
        }
        let lang_ok = !self.language.is_empty()
            && self.language.len() <= 40
            && self.language.starts_with(|c: char| c.is_ascii_alphabetic())
            && self.language.chars().all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-');
        if !lang_ok {
            return Err(format!("Unknown language: {}", self.language));
        }
        // Windows account names: 1-20 characters, none of these.
        if self.username.is_empty()
            || self.username.chars().count() > 20
            || self.username.contains(|c: char| c.is_control() || "\"/\\[]:;|=,+*?<>@".contains(c))
        {
            return Err(
                "The Windows user name must be 1 to 20 characters and cannot contain any of \" / \\ [ ] : ; | = , + * ? < > @".to_string()
            );
        }
        if !(1..=128).contains(&self.cpu_cores) {
            return Err("CPU cores must be between 1 and 128".to_string());
        }
        if !(2..=2048).contains(&self.ram_gb) {
            return Err("RAM must be at least 2 GB".to_string());
        }
        if !(32..=65536).contains(&self.disk_gb) {
            return Err("The disk must be at least 32 GB".to_string());
        }
        if !Path::new(&self.install_dir).is_absolute()
            || self.install_dir.contains('\0')
            || self.install_dir.contains(['\n', '\r', ':', ','])
        {
            return Err("The install folder must be a full path without any of : , or a line break".to_string());
        }
        for port in [self.rdp_port, self.web_port] {
            if port < 1024 {
                return Err("Ports must be 1024 or higher".to_string());
            }
        }
        if self.rdp_port == self.web_port {
            return Err("The Remote Desktop port and the browser view port must differ".to_string());
        }
        Ok(())
    }

    /// The arguments for `podman create` (everything after `create`). The
    /// password is `-e PASSWORD` with no value: Podman reads it from its own
    /// environment, so it never appears in a command line.
    pub fn create_args(&self, home: Option<&Path>) -> Vec<String> {
        let dir = self.install_dir.trim_end_matches('/');
        let mut args: Vec<String> = [
            "--name",
            CONTAINER,
            "--label",
            LABEL,
            // KVM for speed, the TUN device and NET_ADMIN for the machine's own network inside the container.
            "--device",
            "/dev/kvm",
            "--device",
            "/dev/net/tun",
            "--cap-add",
            "NET_ADMIN",
            // Without this SELinux (Fedora) blocks the shared folders; relabelling the user's home would be worse.
            "--security-opt",
            "label=disable",
            // Windows needs time to shut down cleanly.
            "--stop-timeout",
            "120",
        ]
        .map(String::from)
        .to_vec();

        let env = [
            ("VERSION", self.edition.clone()),
            ("LANGUAGE", self.language.clone()),
            ("USERNAME", self.username.clone()),
            ("RAM_SIZE", format!("{}G", self.ram_gb)),
            ("CPU_CORES", self.cpu_cores.to_string()),
            ("DISK_SIZE", format!("{}G", self.disk_gb)),
        ];
        for (key, value) in env {
            args.extend(["-e".to_string(), format!("{key}={value}")]);
        }
        args.extend(["-e".to_string(), "PASSWORD".to_string()]);

        for publish in [
            format!("127.0.0.1:{}:3389/tcp", self.rdp_port),
            format!("127.0.0.1:{}:3389/udp", self.rdp_port),
            format!("127.0.0.1:{}:8006/tcp", self.web_port),
        ] {
            args.extend(["-p".to_string(), publish]);
        }

        args.extend(["-v".to_string(), format!("{dir}/storage:/storage")]);
        args.extend(["-v".to_string(), format!("{dir}/oem:/oem")]);
        if let (true, Some(home)) = (self.share_home, home) {
            args.extend(["-v".to_string(), format!("{}:/shared", home.display())]);
        }
        args.push(IMAGE.to_string());
        args
    }

    /// The folders the container mounts from the install folder.
    pub fn create_dirs(&self) -> Result<(), String> {
        for sub in ["storage", "oem"] {
            let dir = Path::new(&self.install_dir).join(sub);
            std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        Ok(())
    }
}

fn default_username() -> String {
    let name: String = std::env::var("USER").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(20).collect();
    if name.is_empty() {
        "winuser".to_string()
    } else {
        name
    }
}

/// `$XDG_DATA_HOME/winapps-manager`, else `~/.local/share/winapps-manager`.
pub fn default_install_dir() -> Result<PathBuf, String> {
    let base = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(dir) => dir,
        None => {
            PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("Cannot find your home folder")?).join(".local/share")
        }
    };
    Ok(base.join("winapps-manager"))
}

fn port_is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok() && UdpSocket::bind(("127.0.0.1", port)).is_ok()
}

/// The first port from `from` that nothing on this computer is using.
fn free_port(from: u16, skip: Option<u16>) -> Option<u16> {
    (from..from.saturating_add(PORT_TRIES)).find(|p| Some(*p) != skip && port_is_free(*p))
}

/// Two free ports on 127.0.0.1, so the machine's ports are not shared with
/// another Windows machine or any other program.
pub fn pick_ports() -> Result<(u16, u16), String> {
    let rdp = free_port(FIRST_PORT, None).ok_or("No free port for Remote Desktop")?;
    let web = free_port(rdp + 1, Some(rdp)).ok_or("No free port for the browser view")?;
    Ok((rdp, web))
}

fn config_file(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("machine.json"))
}

pub fn load(app: &AppHandle) -> Result<Option<MachineConfig>, String> {
    let file = config_file(app)?;
    match std::fs::read_to_string(&file) {
        Ok(text) => {
            let cfg: MachineConfig =
                serde_json::from_str(&text).map_err(|e| format!("{} is not a valid machine file: {e}", file.display()))?;
            cfg.validate()?;
            Ok(Some(cfg))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read {}: {e}", file.display())),
    }
}

pub fn store(app: &AppHandle, cfg: &MachineConfig) -> Result<(), String> {
    cfg.validate()?;
    let file = config_file(app)?;
    let dir = file.parent().ok_or("Bad config path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    write_atomic(&file, &serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?)
}

pub fn forget(app: &AppHandle) -> Result<(), String> {
    let file = config_file(app)?;
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not remove {}: {e}", file.display())),
    }
}

/// The saved machine, or `None` before one is set up.
#[tauri::command]
pub fn get_machine_config(app: AppHandle) -> Result<Option<MachineConfig>, String> {
    load(&app)
}

/// Starting values for a new machine: default folder, free ports.
#[tauri::command]
pub async fn default_machine_config() -> Result<MachineConfig, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let dir = default_install_dir()?;
        let (rdp_port, web_port) = pick_ports()?;
        Ok(MachineConfig { rdp_port, web_port, ..MachineConfig::default_for(&dir.display().to_string()) })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MachineConfig {
        MachineConfig {
            edition: "11".into(),
            language: "English".into(),
            username: "nick".into(),
            cpu_cores: 4,
            ram_gb: 8,
            disk_gb: 64,
            install_dir: "/home/nick/.local/share/winapps-manager".into(),
            share_home: false,
            rdp_port: 47400,
            web_port: 47401,
        }
    }

    #[test]
    fn a_normal_config_is_valid() {
        assert_eq!(cfg().validate(), Ok(()));
        assert_eq!(MachineConfig::default_for("/data/wam").validate(), Ok(()));
    }

    #[test]
    fn bad_values_are_refused() {
        type Break = Box<dyn Fn(&mut MachineConfig)>;
        let bad: Vec<Break> = vec![
            Box::new(|c| c.edition = "7".into()),
            Box::new(|c| c.language = String::new()),
            Box::new(|c| c.language = "English; rm".into()),
            Box::new(|c| c.username = String::new()),
            Box::new(|c| c.username = "a".repeat(21)),
            Box::new(|c| c.username = "a@b".into()),
            Box::new(|c| c.cpu_cores = 0),
            Box::new(|c| c.ram_gb = 1),
            Box::new(|c| c.disk_gb = 16),
            Box::new(|c| c.install_dir = "relative/dir".into()),
            Box::new(|c| c.install_dir = "/a:b".into()),
            Box::new(|c| c.install_dir = "/a,b".into()),
            Box::new(|c| c.rdp_port = 80),
            Box::new(|c| c.web_port = c.rdp_port),
        ];
        for change in bad {
            let mut c = cfg();
            change(&mut c);
            assert!(c.validate().is_err(), "{c:?}");
        }
    }

    #[test]
    fn every_edition_is_accepted() {
        for e in EDITIONS {
            assert_eq!(MachineConfig { edition: e.into(), ..cfg() }.validate(), Ok(()), "{e}");
        }
    }

    fn pairs(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect()
    }

    #[test]
    fn create_args_describe_the_container() {
        let args = cfg().create_args(Some(Path::new("/home/nick")));
        assert_eq!(pairs(&args, "--name"), [CONTAINER]);
        assert_eq!(pairs(&args, "--label"), [LABEL]);
        assert_eq!(pairs(&args, "--device"), ["/dev/kvm", "/dev/net/tun"]);
        assert_eq!(pairs(&args, "--cap-add"), ["NET_ADMIN"]);
        assert_eq!(pairs(&args, "--security-opt"), ["label=disable"]);
        assert_eq!(pairs(&args, "--stop-timeout"), ["120"]);
        assert_eq!(args.last().map(String::as_str), Some(IMAGE));
        let env = pairs(&args, "-e");
        for want in ["VERSION=11", "LANGUAGE=English", "USERNAME=nick", "RAM_SIZE=8G", "CPU_CORES=4", "DISK_SIZE=64G", "PASSWORD"] {
            assert!(env.iter().any(|e| e == want), "missing {want}");
        }
    }

    #[test]
    fn ports_are_published_on_localhost_only() {
        let ports = pairs(&cfg().create_args(None), "-p");
        assert_eq!(ports, ["127.0.0.1:47400:3389/tcp", "127.0.0.1:47400:3389/udp", "127.0.0.1:47401:8006/tcp"]);
    }

    #[test]
    fn the_password_is_never_on_the_command_line() {
        let args = cfg().create_args(None);
        assert!(args.iter().all(|a| !a.starts_with("PASSWORD=")));
        assert_eq!(pairs(&args, "-e").iter().filter(|e| e.starts_with("PASSWORD")).collect::<Vec<_>>(), ["PASSWORD"]);
    }

    #[test]
    fn the_home_folder_is_shared_only_when_asked() {
        let home = Path::new("/home/nick");
        assert!(!pairs(&cfg().create_args(Some(home)), "-v").iter().any(|v| v.ends_with(":/shared")));
        let shared = MachineConfig { share_home: true, ..cfg() };
        assert!(pairs(&shared.create_args(Some(home)), "-v").contains(&"/home/nick:/shared".to_string()));
        assert!(!pairs(&shared.create_args(None), "-v").iter().any(|v| v.ends_with(":/shared")));
    }

    #[test]
    fn disk_and_install_files_come_from_the_install_folder() {
        let c = MachineConfig { install_dir: "/data/wam/".into(), ..cfg() };
        assert_eq!(pairs(&c.create_args(None), "-v"), ["/data/wam/storage:/storage", "/data/wam/oem:/oem"]);
    }

    #[test]
    fn the_config_survives_a_save_and_load() {
        let c = cfg();
        let back: MachineConfig = serde_json::from_str(&serde_json::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn a_taken_port_is_skipped() {
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        let found = free_port(taken, None).unwrap();
        assert_ne!(found, taken);
        assert_ne!(free_port(found, Some(found)), Some(found));
    }

    #[test]
    fn create_dirs_makes_storage_and_oem() {
        let dir = std::env::temp_dir().join(format!("wam-machine-{}", std::process::id()));
        let c = MachineConfig { install_dir: dir.display().to_string(), ..cfg() };
        c.create_dirs().unwrap();
        assert!(dir.join("storage").is_dir() && dir.join("oem").is_dir());
        c.create_dirs().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
