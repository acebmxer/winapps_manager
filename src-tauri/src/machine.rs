//! The Windows machine's settings, and how they turn into the container.
//!
//! The machine runs the `dockur/windows` image (Windows in QEMU with KVM) in
//! one container, made by Podman or Docker (the person picks when it is set
//! up). Its settings are kept in `machine.json` in the app config directory;
//! the container is created from them with `create` (see `engine.rs`). The
//! Windows password is not part of the settings: it is handed to the program
//! through the environment when the container is created, so it is not on a
//! command line and not in `machine.json`.

use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::engine::EngineKind;
use crate::settings::{config_dir, write_private};

/// The image, pinned so a new upstream version never changes a machine that
/// already works. Raise it deliberately, after testing.
pub const IMAGE: &str = "ghcr.io/dockur/windows:6.06";

/// The container's name. It is also how this app finds its own machine.
pub const CONTAINER: &str = "winapps-manager";

/// Marks a container as made by this app. The app never touches a container
/// with the same name that does not carry it.
pub const LABEL: &str = "io.github.acebmxer.winapps-manager=1";

/// Windows editions the image can install (`VERSION` values it understands),
/// plus `custom` for an ISO file the user brings.
pub fn is_edition(id: &str) -> bool {
    EDITION_NAMES.iter().any(|(e, _)| *e == id)
}

pub const CUSTOM_EDITION: &str = "custom";

/// What each edition is called in the window.
pub const EDITION_NAMES: [(&str, &str); 7] = [
    ("11", "Windows 11 Pro"),
    ("11e", "Windows 11 Enterprise"),
    ("11l", "Windows 11 LTSC 2024"),
    ("10", "Windows 10 Pro"),
    ("10e", "Windows 10 Enterprise"),
    ("10l", "Windows 10 LTSC 2021"),
    (CUSTOM_EDITION, "Your own ISO file"),
];

/// The languages the image can download Windows in (its own list of names).
pub const LANGUAGES: [&str; 38] = [
    "Arabic",
    "Brazilian Portuguese",
    "Bulgarian",
    "Chinese (Simplified)",
    "Chinese (Traditional)",
    "Croatian",
    "Czech",
    "Danish",
    "Dutch",
    "English",
    "English International",
    "Estonian",
    "Finnish",
    "French",
    "French Canadian",
    "German",
    "Greek",
    "Hebrew",
    "Hungarian",
    "Italian",
    "Japanese",
    "Korean",
    "Latvian",
    "Lithuanian",
    "Norwegian",
    "Polish",
    "Portuguese",
    "Romanian",
    "Russian",
    "Serbian Latin",
    "Slovak",
    "Slovenian",
    "Spanish",
    "Spanish (Mexico)",
    "Swedish",
    "Thai",
    "Turkish",
    "Ukrainian",
];

/// The port the guest service listens on inside Windows.
pub const GUEST_PORT_IN_WINDOWS: u16 = 7148;

/// Where QEMU's control channel (QMP) listens inside the container. It is not
/// published: only `exec` into the container reaches it. Used to plug USB devices in and out.
pub const QMP_PORT_IN_CONTAINER: u16 = 7101;

/// First port tried for the machine. WinBoat reserves 47270-47374, so this
/// starts above it and a machine of that app can run next to this one.
const FIRST_PORT: u16 = 47400;
const PORT_TRIES: u16 = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineConfig {
    /// The program that runs the container, chosen when the machine is made.
    /// A machine file from before the choice existed is a Podman machine.
    #[serde(default)]
    pub engine: EngineKind,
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
    /// A Linux folder shared with Windows (as `\\host.lan\Data` there); none when empty.
    #[serde(default)]
    pub share_dir: Option<String>,
    /// Host port for Remote Desktop (bound to 127.0.0.1 only).
    pub rdp_port: u16,
    /// Host port for the browser view of the machine (127.0.0.1 only).
    pub web_port: u16,
    /// Host port for the guest service inside Windows (127.0.0.1 only).
    pub guest_port: u16,
    /// What the guest service wants to see on every request. Chosen at install,
    /// known only to this app and Windows; `machine.json` is private for it.
    #[serde(default)]
    pub guest_token: String,
    /// The Windows password is in the desktop keyring (and winapps.conf runs
    /// `winapps-manager --askpass` to get it) instead of as `RDP_PASS` in the file.
    #[serde(default)]
    pub keyring: bool,
    /// USB devices can be passed to Windows. A container cannot get a device
    /// folder after it is made, so changing this makes the container again.
    #[serde(default)]
    pub usb_passthrough: bool,
    /// The USB devices to hand to Windows whenever it runs and they are plugged in.
    #[serde(default)]
    pub usb_devices: Vec<crate::usb::UsbPick>,
}

impl MachineConfig {
    /// Sensible starting values for a new machine in `install_dir`.
    pub fn default_for(install_dir: &str) -> Self {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() as u32);
        MachineConfig {
            engine: EngineKind::default(),
            edition: "11".into(),
            language: "English".into(),
            username: default_username(),
            cpu_cores: (threads / 2).clamp(2, 4),
            ram_gb: 4,
            disk_gb: 64,
            install_dir: install_dir.to_string(),
            share_dir: None,
            rdp_port: FIRST_PORT,
            web_port: FIRST_PORT + 1,
            guest_port: FIRST_PORT + 2,
            guest_token: String::new(),
            keyring: false,
            usb_passthrough: false,
            usb_devices: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !is_edition(&self.edition) {
            return Err(format!("Unknown Windows edition: {}", self.edition));
        }
        if !LANGUAGES.contains(&self.language.as_str()) {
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
        if let Some(share) = &self.share_dir {
            if !Path::new(share).is_absolute() || share.contains(['\0', '\n', '\r', ':', ',']) {
                return Err("The shared folder must be a full path without any of : , or a line break".to_string());
            }
        }
        if self.usb_devices.len() > crate::usb::MAX_SAVED {
            return Err(format!("At most {} USB devices can be kept", crate::usb::MAX_SAVED));
        }
        let ports = [self.rdp_port, self.web_port, self.guest_port];
        if ports.iter().any(|p| *p < 1024) {
            return Err("Ports must be 1024 or higher".to_string());
        }
        if ports[0] == ports[1] || ports[0] == ports[2] || ports[1] == ports[2] {
            return Err("The Remote Desktop, browser view and guest service ports must all differ".to_string());
        }
        if !self.guest_token.is_empty() && (self.guest_token.len() < 32 || !self.guest_token.chars().all(|c| c.is_ascii_hexdigit())) {
            return Err("The guest token is not valid".to_string());
        }
        Ok(())
    }

    /// The arguments for `podman create` or `docker create` (everything after
    /// `create`; both take them the same way). The password is `-e PASSWORD`
    /// with no value: the program reads it from its own environment, so it
    /// never appears in a command line.
    /// `iso` is a Windows ISO the user brought (edition `custom`); it is
    /// mounted read-only for the install only.
    pub fn create_args(&self, iso: Option<&Path>) -> Vec<String> {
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

        let mut env = vec![
            ("LANGUAGE", self.language.clone()),
            ("USERNAME", self.username.clone()),
            ("RAM_SIZE", format!("{}G", self.ram_gb)),
            ("CPU_CORES", self.cpu_cores.to_string()),
            ("DISK_SIZE", format!("{}G", self.disk_gb)),
        ];
        // With a custom ISO the image installs that file and ignores the edition.
        if self.edition != CUSTOM_EDITION {
            env.insert(0, ("VERSION", self.edition.clone()));
        }
        for (key, value) in env {
            args.extend(["-e".to_string(), format!("{key}={value}")]);
        }
        args.extend(["-e".to_string(), "PASSWORD".to_string()]);

        for publish in [
            format!("127.0.0.1:{}:3389/tcp", self.rdp_port),
            format!("127.0.0.1:{}:3389/udp", self.rdp_port),
            format!("127.0.0.1:{}:8006/tcp", self.web_port),
            format!("127.0.0.1:{}:{GUEST_PORT_IN_WINDOWS}/tcp", self.guest_port),
        ] {
            args.extend(["-p".to_string(), publish]);
        }

        if self.usb_passthrough {
            args.extend(["--device".to_string(), "/dev/bus/usb".to_string()]);
            args.extend(["-e".to_string(), format!("QMP={QMP_PORT_IN_CONTAINER}")]);
        }

        args.extend(["-v".to_string(), format!("{dir}/storage:/storage")]);
        args.extend(["-v".to_string(), format!("{dir}/oem:/oem")]);
        if let Some(share) = &self.share_dir {
            args.extend(["-v".to_string(), format!("{share}:/shared")]);
        }
        if let Some(iso) = iso {
            args.extend(["-v".to_string(), format!("{}:/custom.iso:ro", iso.display())]);
        }
        args.push(IMAGE.to_string());
        args
    }

    /// The folders the container mounts from the install folder. On Btrfs (the
    /// default on Fedora) the Windows disk folder is made copy-on-write free
    /// (`chattr +C`), as the Windows image asks for: Windows setup can fail on a
    /// copy-on-write disk file. It only works while the folder is still empty.
    pub fn create_dirs(&self) -> Result<(), String> {
        for sub in ["storage", "oem"] {
            let dir = Path::new(&self.install_dir).join(sub);
            std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        let storage = Path::new(&self.install_dir).join("storage");
        if is_btrfs(&storage) {
            // Best effort: a failure only means Windows setup may be slower or fail on this file system.
            let _ = std::process::Command::new("chattr").arg("+C").arg(&storage).stdin(std::process::Stdio::null()).output();
        }
        Ok(())
    }
}

/// Whether `path` is on a Btrfs file system.
fn is_btrfs(path: &Path) -> bool {
    const BTRFS_SUPER_MAGIC: i64 = 0x9123_683E;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return false };
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: c_path is a valid NUL-terminated string and stat is a valid place for one statfs.
    if unsafe { libc::statfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: statfs returned 0, so it filled in the struct.
    let stat = unsafe { stat.assume_init() };
    // The field's type differs between platforms.
    #[allow(clippy::unnecessary_cast)]
    let kind = stat.f_type as i64;
    kind == BTRFS_SUPER_MAGIC
}

/// The address of the machine's browser view (its screen, over VNC in a web page).
pub fn browser_url(web_port: u16) -> String {
    format!("http://127.0.0.1:{web_port}/")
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

/// Three free ports on 127.0.0.1 (Remote Desktop, browser view, guest service),
/// so the machine's ports are not shared with another Windows machine or any
/// other program.
pub fn pick_ports() -> Result<(u16, u16, u16), String> {
    let rdp = free_port(FIRST_PORT, None).ok_or("No free port for Remote Desktop")?;
    let web = free_port(rdp + 1, Some(rdp)).ok_or("No free port for the browser view")?;
    let guest = free_port(web + 1, Some(web)).ok_or("No free port for the guest service")?;
    Ok((rdp, web, guest))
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
    // Private: it holds the guest token.
    write_private(&file, &serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?)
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

#[derive(Serialize)]
pub struct SetupOptions {
    /// `(id, name)` pairs, in the order the wizard lists them.
    editions: Vec<(&'static str, &'static str)>,
    languages: Vec<&'static str>,
    custom_edition: &'static str,
    /// `(id, name)` of each program that can run the machine, Podman and Docker.
    engines: Vec<(&'static str, &'static str)>,
    /// The user's home folder, offered for sharing with Windows.
    home: Option<String>,
}

/// The editions and languages the wizard offers, so the window has no copy of the lists.
#[tauri::command]
pub fn setup_options() -> SetupOptions {
    SetupOptions {
        editions: EDITION_NAMES.to_vec(),
        languages: LANGUAGES.to_vec(),
        custom_edition: CUSTOM_EDITION,
        engines: EngineKind::ALL.iter().map(|k| (k.program(), k.name())).collect(),
        home: std::env::var("HOME").ok().filter(|h| Path::new(h).is_absolute()),
    }
}

/// Says whether these machine settings are acceptable, in words for the window.
#[tauri::command]
pub fn validate_machine_config(config: MachineConfig) -> Result<(), String> {
    config.validate()
}

/// Starting values for a new machine: default folder, free ports.
#[tauri::command]
pub async fn default_machine_config() -> Result<MachineConfig, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let dir = default_install_dir()?;
        let (rdp_port, web_port, guest_port) = pick_ports()?;
        Ok(MachineConfig { rdp_port, web_port, guest_port, ..MachineConfig::default_for(&dir.display().to_string()) })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MachineConfig {
        MachineConfig {
            engine: EngineKind::Podman,
            edition: "11".into(),
            language: "English".into(),
            username: "nick".into(),
            cpu_cores: 4,
            ram_gb: 8,
            disk_gb: 64,
            install_dir: "/home/nick/.local/share/winapps-manager".into(),
            share_dir: None,
            rdp_port: 47400,
            web_port: 47401,
            guest_port: 47402,
            guest_token: "0123456789abcdef0123456789abcdef".into(),
            keyring: true,
            usb_passthrough: false,
            usb_devices: Vec::new(),
        }
    }

    #[test]
    fn usb_passthrough_adds_the_device_folder_and_the_control_channel_only_when_on() {
        let off = cfg().create_args(None);
        assert!(!pairs(&off, "--device").contains(&"/dev/bus/usb".to_string()));
        assert!(!pairs(&off, "-e").iter().any(|e| e.starts_with("QMP=")));
        let on = MachineConfig { usb_passthrough: true, ..cfg() }.create_args(None);
        assert_eq!(pairs(&on, "--device"), ["/dev/kvm", "/dev/net/tun", "/dev/bus/usb"]);
        assert!(pairs(&on, "-e").contains(&format!("QMP={QMP_PORT_IN_CONTAINER}")));
        assert!(!on.iter().any(|a| a.contains("7101:")), "the control channel is never published");
    }

    #[test]
    fn too_many_kept_usb_devices_are_refused() {
        let pick = |i: u16| crate::usb::UsbPick { vendor_id: i, product_id: i, name: "x".into() };
        let ok = MachineConfig { usb_devices: (0..16).map(pick).collect(), ..cfg() };
        assert_eq!(ok.validate(), Ok(()));
        let many = MachineConfig { usb_devices: (0..17).map(pick).collect(), ..cfg() };
        assert!(many.validate().is_err());
    }

    #[test]
    fn a_machine_file_from_before_the_choice_is_a_podman_machine() {
        let mut v = serde_json::to_value(cfg()).unwrap();
        v.as_object_mut().unwrap().remove("engine");
        let back: MachineConfig = serde_json::from_value(v).unwrap();
        assert_eq!(back.engine, EngineKind::Podman);
        let docker: MachineConfig =
            serde_json::from_value(serde_json::to_value(MachineConfig { engine: EngineKind::Docker, ..cfg() }).unwrap()).unwrap();
        assert_eq!(docker.engine, EngineKind::Docker);
        assert_eq!(serde_json::to_value(EngineKind::Docker).unwrap(), "docker");
    }

    #[test]
    fn the_container_arguments_are_the_same_for_podman_and_docker() {
        assert_eq!(cfg().create_args(None), MachineConfig { engine: EngineKind::Docker, ..cfg() }.create_args(None));
    }

    #[test]
    fn a_machine_file_from_before_usb_still_loads() {
        let mut v = serde_json::to_value(cfg()).unwrap();
        v.as_object_mut().unwrap().remove("usb_passthrough");
        v.as_object_mut().unwrap().remove("usb_devices");
        let back: MachineConfig = serde_json::from_value(v).unwrap();
        assert!(!back.usb_passthrough && back.usb_devices.is_empty());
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
            Box::new(|c| c.language = "Klingon".into()),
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
            Box::new(|c| c.guest_port = c.web_port),
            Box::new(|c| c.guest_token = "xyz".into()),
        ];
        for change in bad {
            let mut c = cfg();
            change(&mut c);
            assert!(c.validate().is_err(), "{c:?}");
        }
    }

    #[test]
    fn every_edition_is_accepted() {
        for (e, name) in EDITION_NAMES {
            assert_eq!(MachineConfig { edition: e.into(), ..cfg() }.validate(), Ok(()), "{e}");
            assert!(!name.is_empty());
        }
    }

    fn pairs(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect()
    }

    #[test]
    fn create_args_describe_the_container() {
        let args = cfg().create_args(None);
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
        assert_eq!(ports, ["127.0.0.1:47400:3389/tcp", "127.0.0.1:47400:3389/udp", "127.0.0.1:47401:8006/tcp", "127.0.0.1:47402:7148/tcp"]);
    }

    #[test]
    fn the_password_is_never_on_the_command_line() {
        let args = cfg().create_args(None);
        assert!(args.iter().all(|a| !a.starts_with("PASSWORD=")));
        assert_eq!(pairs(&args, "-e").iter().filter(|e| e.starts_with("PASSWORD")).collect::<Vec<_>>(), ["PASSWORD"]);
    }

    #[test]
    fn a_folder_is_shared_only_when_asked() {
        assert!(!pairs(&cfg().create_args(None), "-v").iter().any(|v| v.ends_with(":/shared")));
        let shared = MachineConfig { share_dir: Some("/home/nick".into()), ..cfg() };
        assert!(pairs(&shared.create_args(None), "-v").contains(&"/home/nick:/shared".to_string()));
        assert!(MachineConfig { share_dir: Some("relative".into()), ..cfg() }.validate().is_err());
        assert!(MachineConfig { share_dir: Some("/a:b".into()), ..cfg() }.validate().is_err());
    }

    #[test]
    fn a_custom_iso_is_mounted_read_only_and_replaces_the_edition() {
        let c = MachineConfig { edition: CUSTOM_EDITION.into(), ..cfg() };
        let args = c.create_args(Some(Path::new("/isos/win.iso")));
        assert!(pairs(&args, "-v").contains(&"/isos/win.iso:/custom.iso:ro".to_string()));
        assert!(!pairs(&args, "-e").iter().any(|e| e.starts_with("VERSION=")));
        let plain = cfg().create_args(None);
        assert!(pairs(&plain, "-e").contains(&"VERSION=11".to_string()));
        assert!(!pairs(&plain, "-v").iter().any(|v| v.contains("custom.iso")));
    }

    #[test]
    fn every_language_is_accepted_and_the_list_has_no_repeats() {
        for l in LANGUAGES {
            assert_eq!(MachineConfig { language: l.into(), ..cfg() }.validate(), Ok(()), "{l}");
        }
        let mut sorted = LANGUAGES.to_vec();
        sorted.dedup();
        assert_eq!(sorted.len(), LANGUAGES.len());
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
    fn the_browser_view_is_on_localhost() {
        assert_eq!(browser_url(47401), "http://127.0.0.1:47401/");
    }

    #[test]
    fn btrfs_is_recognised_only_on_btrfs() {
        assert!(!is_btrfs(Path::new("/proc")));
        assert!(!is_btrfs(Path::new("/nonexistent/folder")));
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
