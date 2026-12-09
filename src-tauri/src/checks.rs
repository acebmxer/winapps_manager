//! Checks that this computer can run the Windows machine, each with a plain
//! result and, when it fails, what to do about it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::engine::EngineKind;

/// Free space the machine needs where it is installed.
const MIN_FREE_GIB: u64 = 32;
/// The least memory the computer needs to run Windows next to its own desktop.
const MIN_RAM_GIB: u64 = 4;
const MIN_THREADS: usize = 2;

/// FreeRDP programs, best first. The "3" names are what distros that ship
/// FreeRDP 2 and 3 side by side call the new one.
const FREERDP: [&str; 6] = ["xfreerdp3", "xfreerdp", "sdl-freerdp3", "sdl-freerdp", "wlfreerdp3", "wlfreerdp"];
pub(crate) const FREERDP_FLATPAK: &str = "com.freerdp.FreeRDP";

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    /// Works, but not as well as it could; does not stop the install.
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    /// What was found.
    pub detail: String,
    /// What to do when it failed; empty when it passed.
    pub help: String,
}

fn pass(id: &'static str, title: &'static str, detail: impl Into<String>) -> Check {
    Check { id, title, status: Status::Ok, detail: detail.into(), help: String::new() }
}

fn warn(id: &'static str, title: &'static str, detail: impl Into<String>, help: impl Into<String>) -> Check {
    Check { id, title, status: Status::Warn, detail: detail.into(), help: help.into() }
}

fn fail(id: &'static str, title: &'static str, detail: impl Into<String>, help: impl Into<String>) -> Check {
    Check { id, title, status: Status::Fail, detail: detail.into(), help: help.into() }
}

// ---- Devices ------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Access {
    Missing,
    Denied,
    Ok,
    Other(String),
}

fn device_access(path: &str) -> Access {
    match std::fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(_) => Access::Ok,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Access::Missing,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Access::Denied,
        Err(e) => Access::Other(e.to_string()),
    }
}

/// Whether the processor lists the virtualization feature (Intel `vmx`, AMD `svm`).
fn cpu_can_virtualize(cpuinfo: &str) -> bool {
    cpuinfo.lines().filter(|l| l.starts_with("flags")).any(|l| l.split_whitespace().any(|f| f == "vmx" || f == "svm"))
}

fn check_kvm(access: Access, cpu_virtualizes: bool) -> Check {
    const TITLE: &str = "Hardware virtualization (KVM)";
    match access {
        Access::Ok => pass("kvm", TITLE, "/dev/kvm is available"),
        Access::Denied => fail(
            "kvm",
            TITLE,
            "/dev/kvm exists, but your user cannot use it",
            "Add your user to the kvm group, then log out and back in: sudo usermod -aG kvm $USER",
        ),
        Access::Missing if cpu_virtualizes => fail(
            "kvm",
            TITLE,
            "/dev/kvm is missing, but the processor supports virtualization",
            "Turn on virtualization (Intel VT-x or AMD-V, often called SVM) in the computer's firmware settings. If it is on, load the module: sudo modprobe kvm_intel (or kvm_amd).",
        ),
        Access::Missing => fail(
            "kvm",
            TITLE,
            "/dev/kvm is missing and the processor does not list virtualization",
            "This computer cannot run Windows quickly. In a virtual machine, turn on nested virtualization for it.",
        ),
        Access::Other(e) => fail("kvm", TITLE, format!("/dev/kvm could not be opened: {e}"), ""),
    }
}

fn check_tun(access: Access) -> Check {
    const TITLE: &str = "Network device (TUN)";
    match access {
        Access::Ok => pass("tun", TITLE, "/dev/net/tun is available"),
        Access::Denied => fail(
            "tun",
            TITLE,
            "/dev/net/tun exists, but your user cannot use it",
            "Make /dev/net/tun readable and writable for your user (a udev rule, or the group that owns it).",
        ),
        Access::Missing => fail("tun", TITLE, "/dev/net/tun is missing", "Load the module: sudo modprobe tun"),
        Access::Other(e) => fail("tun", TITLE, format!("/dev/net/tun could not be opened: {e}"), ""),
    }
}

// ---- Memory, processor, disk -------------------------------------------------

/// `MemTotal` from /proc/meminfo, in kB.
pub(crate) fn parse_mem_total_kb(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn check_ram(total_kb: Option<u64>) -> Check {
    const TITLE: &str = "Memory";
    let Some(kb) = total_kb else {
        return fail("ram", TITLE, "Could not read how much memory this computer has", "");
    };
    let gib = kb as f64 / 1024.0 / 1024.0;
    // /proc/meminfo reports a little less than the installed amount.
    if kb >= MIN_RAM_GIB * 1000 * 1000 {
        pass("ram", TITLE, format!("{gib:.1} GB"))
    } else {
        fail("ram", TITLE, format!("{gib:.1} GB"), format!("Windows needs a computer with at least {MIN_RAM_GIB} GB of memory."))
    }
}

fn check_threads(threads: usize) -> Check {
    const TITLE: &str = "Processor";
    if threads >= MIN_THREADS {
        pass("cpu", TITLE, format!("{threads} threads"))
    } else {
        fail("cpu", TITLE, format!("{threads} thread"), format!("Windows needs at least {MIN_THREADS} processor threads."))
    }
}

/// Free bytes for a non-root user on the disk holding `path`, or the nearest
/// folder above it that exists (the folder may not be created yet).
fn free_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let c_path = std::ffi::CString::new(existing.as_os_str().as_encoded_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: c_path is a valid NUL-terminated string and stat is a valid place for one statvfs.
    if unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs returned 0, so it filled in the struct.
    let stat = unsafe { stat.assume_init() };
    // The fields are narrower than u64 on 32-bit systems.
    #[allow(clippy::unnecessary_cast)]
    let bytes = stat.f_bavail as u64 * stat.f_frsize as u64;
    Some(bytes)
}

fn check_disk(free: Option<u64>, dir: &Path) -> Check {
    const TITLE: &str = "Disk space";
    let Some(bytes) = free else {
        return fail("disk", TITLE, format!("Could not read the free space for {}", dir.display()), "");
    };
    let gib = bytes as f64 / 1024.0 / 1024.0 / 1024.0;
    if bytes >= MIN_FREE_GIB << 30 {
        pass("disk", TITLE, format!("{gib:.0} GB free for {}", dir.display()))
    } else {
        fail(
            "disk",
            TITLE,
            format!("{gib:.0} GB free for {}", dir.display()),
            format!("Windows needs at least {MIN_FREE_GIB} GB free. Choose another install folder, or free some space."),
        )
    }
}

// ---- FreeRDP ------------------------------------------------------------------

/// The numbers in "This is FreeRDP version 3.9.0 (...)".
fn parse_freerdp_version(output: &str) -> Option<(u32, u32, u32)> {
    let after = output.split("version").nth(1)?.trim_start();
    let mut nums = after.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse::<u32>());
    Some((nums.next()?.ok()?, nums.next().and_then(Result::ok).unwrap_or(0), nums.next().and_then(Result::ok).unwrap_or(0)))
}

/// Whether the build output of `/buildconfig` lists an audio back end.
fn freerdp_has_sound(buildconfig: &str) -> bool {
    buildconfig.split_whitespace().any(|t| matches!(t, "WITH_PULSE=ON" | "WITH_ALSA=ON" | "WITH_PIPEWIRE=ON"))
}

pub(crate) fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    out.status.success().then_some(text)
}

/// What was found for one FreeRDP program.
struct FreerdpFound {
    program: String,
    version: (u32, u32, u32),
    sound: bool,
}

fn probe_freerdp(program: &str) -> Option<FreerdpFound> {
    let version = parse_freerdp_version(&output_of(program, &["--version"])?)?;
    let sound = version.0 >= 3 && output_of(program, &["/buildconfig"]).is_some_and(|b| freerdp_has_sound(&b));
    Some(FreerdpFound { program: program.to_string(), version, sound })
}

fn check_freerdp(found: &[FreerdpFound], flatpak: bool) -> Check {
    const TITLE: &str = "FreeRDP 3 with sound";
    const HELP: &str = "Install FreeRDP 3 (Fedora: sudo dnf install freerdp; Debian/Ubuntu: sudo apt install freerdp3-x11; Arch: sudo pacman -S freerdp; openSUSE: sudo zypper install freerdp; or the Flatpak com.freerdp.FreeRDP).";
    let v = |f: &FreerdpFound| format!("{}.{}.{}", f.version.0, f.version.1, f.version.2);
    if let Some(f) = found.iter().find(|f| f.version.0 >= 3 && f.sound) {
        return pass("freerdp", TITLE, format!("{} {}", f.program, v(f)));
    }
    if flatpak {
        return pass("freerdp", TITLE, format!("Flatpak {FREERDP_FLATPAK}"));
    }
    if let Some(f) = found.iter().find(|f| f.version.0 >= 3) {
        return fail(
            "freerdp",
            TITLE,
            format!("{} {} has no sound support", f.program, v(f)),
            "Install a FreeRDP 3 build with PulseAudio or ALSA support (the distro's own package has it).",
        );
    }
    match found.first() {
        Some(f) => fail("freerdp", TITLE, format!("{} {} is too old; version 3 is needed", f.program, v(f)), HELP),
        None => fail("freerdp", TITLE, "FreeRDP was not found", HELP),
    }
}

/// How to start FreeRDP: the program, and arguments that go before FreeRDP's own.
#[derive(Debug, PartialEq)]
pub struct Launcher {
    pub program: String,
    pub args: Vec<String>,
}

/// The FreeRDP to use: the first real FreeRDP 3 with sound, else the Flatpak one.
fn choose_freerdp(found: &[FreerdpFound], flatpak: bool) -> Option<Launcher> {
    if let Some(f) = found.iter().find(|f| f.version.0 >= 3 && f.sound) {
        return Some(Launcher { program: f.program.clone(), args: Vec::new() });
    }
    flatpak.then(|| Launcher {
        program: "flatpak".to_string(),
        args: ["run", "--command=xfreerdp", FREERDP_FLATPAK].map(String::from).to_vec(),
    })
}

/// Finds the FreeRDP to run on this computer.
pub fn find_freerdp() -> Result<Launcher, String> {
    let found: Vec<FreerdpFound> = FREERDP.iter().filter_map(|p| probe_freerdp(p)).collect();
    let flatpak = output_of("flatpak", &["info", FREERDP_FLATPAK]).is_some();
    choose_freerdp(&found, flatpak).ok_or_else(|| "FreeRDP 3 with sound was not found. The Setup page says how to install it.".to_string())
}

// ---- Podman and Docker ----------------------------------------------------------

const PODMAN_HELP: &str =
    "Install Podman (Fedora: sudo dnf install podman; Debian/Ubuntu: sudo apt install podman; Arch: sudo pacman -S podman; openSUSE: sudo zypper install podman).";
const DOCKER_HELP: &str =
    "Install Docker (Fedora: sudo dnf install moby-engine; Debian/Ubuntu: sudo apt install docker.io; Arch: sudo pacman -S docker; openSUSE: sudo zypper install docker), then start it: sudo systemctl enable --now docker.";

fn check_podman(version_output: Option<String>, info: Option<Result<String, String>>) -> Check {
    const TITLE: &str = "Podman";
    let Some(version_output) = version_output else {
        return fail("podman", TITLE, "Podman was not found", PODMAN_HELP);
    };
    let version = version_output.split_whitespace().last().unwrap_or("").to_string();
    match info {
        Some(Ok(rootless)) => pass("podman", TITLE, format!("Podman {version}, {}", if rootless.trim() == "true" { "rootless" } else { "running as root" })),
        Some(Err(e)) => fail(
            "podman",
            TITLE,
            format!("Podman {version} does not work for your user: {e}"),
            "Rootless Podman needs your user in /etc/subuid and /etc/subgid, and the newuidmap program (package uidmap or shadow-utils). Run podman info in a terminal to see what is missing.",
        ),
        None => fail("podman", TITLE, format!("Podman {version} could not be asked about itself"), ""),
    }
}

fn probe_podman() -> Check {
    let version = output_of("podman", &["--version"]);
    let info = version.as_ref().map(|_| {
        let out = Command::new("podman")
            .args(["info", "--format", "{{.Host.Security.Rootless}}"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string());
        match out {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("podman info failed").trim().to_string()),
            Err(e) => Err(e),
        }
    });
    check_podman(version, info)
}

/// What `docker --version` printed, unless this `docker` is Podman answering to
/// that name (the `podman-docker` package): that one is Podman, not a second program.
fn docker_version_output() -> Option<String> {
    output_of("docker", &["--version"]).filter(|v| {
        let lower = v.to_lowercase();
        !lower.contains("podman") && !lower.contains("emulate")
    })
}

/// The number in "Docker version 27.3.1, build ce12230".
fn docker_version(output: &str) -> String {
    output.split_whitespace().skip_while(|t| *t != "version").nth(1).unwrap_or("").trim_end_matches(',').to_string()
}

/// `info` is what `docker info --format '{{.SecurityOptions}}'` printed, or the
/// last line of what it complained about (the program ran, the daemon did not answer).
fn check_docker(version_output: Option<String>, info: Option<Result<String, String>>) -> Check {
    const TITLE: &str = "Docker";
    let Some(version_output) = version_output else {
        return fail("docker", TITLE, "Docker was not found", DOCKER_HELP);
    };
    let version = docker_version(&version_output);
    match info {
        Some(Ok(options)) => pass(
            "docker",
            TITLE,
            format!("Docker {version}, {}", if options.contains("rootless") { "rootless" } else { "running as root" }),
        ),
        Some(Err(e)) if e.to_lowercase().contains("permission denied") => fail(
            "docker",
            TITLE,
            format!("Docker {version} does not let your user use it: {e}"),
            "Add your user to the docker group, then log out and back in: sudo usermod -aG docker $USER",
        ),
        Some(Err(e)) => fail(
            "docker",
            TITLE,
            format!("Docker {version} is installed but did not answer: {e}"),
            "Start Docker: sudo systemctl enable --now docker",
        ),
        None => fail("docker", TITLE, format!("Docker {version} could not be asked about itself"), ""),
    }
}

fn probe_docker() -> Check {
    let version = docker_version_output();
    let info = version.as_ref().map(|_| {
        let out = Command::new("docker")
            .args(["info", "--format", "{{.SecurityOptions}}"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string());
        match out {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr)
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("docker info failed")
                .trim()
                .to_string()),
            Err(e) => Err(e),
        }
    });
    check_docker(version, info)
}

/// A program that runs the machine and was found on this computer.
#[derive(Debug, PartialEq, Serialize)]
pub struct InstalledEngine {
    pub id: EngineKind,
    pub name: &'static str,
    pub version: String,
}

/// The container programs this computer has, so the Setup page offers only those.
fn installed_engines() -> Vec<InstalledEngine> {
    EngineKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let version = match kind {
                EngineKind::Podman => output_of("podman", &["--version"]).map(|v| v.split_whitespace().last().unwrap_or("").to_string()),
                EngineKind::Docker => docker_version_output().map(|v| docker_version(&v)),
            }?;
            Some(InstalledEngine { id: kind, name: kind.name(), version })
        })
        .collect()
}

#[tauri::command]
pub async fn container_engines() -> Result<Vec<InstalledEngine>, String> {
    tauri::async_runtime::spawn_blocking(installed_engines).await.map_err(|e| e.to_string())
}

/// The check for the program that runs Windows, before the person has picked one.
fn check_no_engine(installed: &[InstalledEngine]) -> Check {
    const TITLE: &str = "Container program";
    if installed.is_empty() {
        fail("engine", TITLE, "Neither Podman nor Docker was found", format!("{PODMAN_HELP} Or: {DOCKER_HELP}"))
    } else {
        fail("engine", TITLE, "Choose the program that runs Windows", "Choose Podman or Docker in Settings, under Machine.")
    }
}

fn check_keyring(result: Result<(), String>) -> Check {
    const TITLE: &str = "Password storage";
    match result {
        Ok(()) => pass("keyring", TITLE, "The desktop keyring will keep the Windows password"),
        Err(why) => warn(
            "keyring",
            TITLE,
            format!("{why}. The Windows password will be kept in files that only you can read instead (winapps.conf for the first machine, and a file of this app)."),
            "To keep it in your desktop's keyring instead, install secret-tool (Fedora: libsecret; Debian/Ubuntu: libsecret-tools; Arch: libsecret; openSUSE: secret-tool) and use KWallet or GNOME Keyring.",
        ),
    }
}

/// Runs every check. `install_dir` is where the machine would be installed;
/// `engine` is the program the person chose to run it, or none yet.
pub fn run(install_dir: &Path, engine: Option<EngineKind>) -> Vec<Check> {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let found: Vec<FreerdpFound> = FREERDP.iter().filter_map(|p| probe_freerdp(p)).collect();
    let flatpak = output_of("flatpak", &["info", FREERDP_FLATPAK]).is_some();
    vec![
        match engine {
            Some(EngineKind::Podman) => probe_podman(),
            Some(EngineKind::Docker) => probe_docker(),
            None => check_no_engine(&installed_engines()),
        },
        check_kvm(device_access("/dev/kvm"), cpu_can_virtualize(&cpuinfo)),
        check_tun(device_access("/dev/net/tun")),
        check_freerdp(&found, flatpak),
        check_ram(parse_mem_total_kb(&meminfo)),
        check_threads(std::thread::available_parallelism().map_or(1, |n| n.get())),
        check_disk(free_bytes(install_dir), install_dir),
        check_keyring(crate::secret::available()),
    ]
}

#[tauri::command]
pub async fn run_checks(install_dir: Option<String>, engine: Option<EngineKind>) -> Result<Vec<Check>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir: PathBuf = match install_dir {
            Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
            Some(dir) => return Err(format!("The install folder must be a full path: {dir}")),
            None => crate::machine::default_install_dir()?,
        };
        Ok(run(&dir, engine))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_flags_are_found_on_any_core_line() {
        assert!(cpu_can_virtualize("processor : 0\nflags\t\t: fpu vme vmx sse\n"));
        assert!(cpu_can_virtualize("flags : fpu svm\n"));
        assert!(!cpu_can_virtualize("flags : fpu vme sse\nmodel name : vmx svm\n"));
        assert!(!cpu_can_virtualize(""));
    }

    #[test]
    fn kvm_results_say_what_to_do() {
        assert_eq!(check_kvm(Access::Ok, true).status, Status::Ok);
        assert!(check_kvm(Access::Denied, true).help.contains("kvm group"));
        assert!(check_kvm(Access::Missing, true).help.contains("firmware"));
        assert!(check_kvm(Access::Missing, false).detail.contains("does not list virtualization"));
        assert_eq!(check_kvm(Access::Other("boom".into()), true).status, Status::Fail);
    }

    #[test]
    fn tun_results() {
        assert_eq!(check_tun(Access::Ok).status, Status::Ok);
        assert!(check_tun(Access::Missing).help.contains("modprobe tun"));
        assert_eq!(check_tun(Access::Denied).status, Status::Fail);
    }

    #[test]
    fn device_access_tells_missing_from_ok() {
        assert_eq!(device_access("/nonexistent/device"), Access::Missing);
        assert_eq!(device_access("/dev/null"), Access::Ok);
    }

    #[test]
    fn memory_is_read_and_judged() {
        assert_eq!(parse_mem_total_kb("MemTotal:       32613572 kB\nMemFree: 1 kB\n"), Some(32613572));
        assert_eq!(parse_mem_total_kb("nothing"), None);
        assert_eq!(check_ram(Some(32_613_572)).status, Status::Ok);
        // A 4 GB computer reports a bit under 4 GiB.
        assert_eq!(check_ram(Some(4_000_000)).status, Status::Ok);
        assert_eq!(check_ram(Some(2_000_000)).status, Status::Fail);
        assert_eq!(check_ram(None).status, Status::Fail);
    }

    #[test]
    fn processor_threads_are_judged() {
        assert_eq!(check_threads(2).status, Status::Ok);
        assert_eq!(check_threads(1).status, Status::Fail);
    }

    #[test]
    fn disk_space_is_judged() {
        let dir = Path::new("/home/x/wam");
        assert_eq!(check_disk(Some(33 << 30), dir).status, Status::Ok);
        assert_eq!(check_disk(Some(31 << 30), dir).status, Status::Fail);
        assert_eq!(check_disk(None, dir).status, Status::Fail);
    }

    #[test]
    fn free_space_is_read_for_a_folder_that_does_not_exist_yet() {
        let missing = std::env::temp_dir().join("wam-not-yet/deeper/still");
        assert!(free_bytes(&missing).is_some_and(|b| b > 0));
        assert_eq!(free_bytes(Path::new("")), None);
    }

    #[test]
    fn freerdp_versions_are_parsed() {
        assert_eq!(parse_freerdp_version("This is FreeRDP version 3.33.1 (n/a)\n"), Some((3, 33, 1)));
        assert_eq!(parse_freerdp_version("This is FreeRDP version 2.11.7 (2.11.7)"), Some((2, 11, 7)));
        assert_eq!(parse_freerdp_version("This is FreeRDP version 3.9"), Some((3, 9, 0)));
        assert_eq!(parse_freerdp_version("something else"), None);
    }

    #[test]
    fn sound_is_read_from_the_build_options() {
        assert!(freerdp_has_sound("WITH_ALSA=ON WITH_PULSE=OFF"));
        assert!(freerdp_has_sound("A=1 WITH_PULSE=ON"));
        assert!(!freerdp_has_sound("WITH_ALSA=OFF WITH_PULSE=OFF WITH_OSS=ON"));
        assert!(!freerdp_has_sound("NOT_WITH_PULSE=ON"));
    }

    fn found(program: &str, major: u32, sound: bool) -> FreerdpFound {
        FreerdpFound { program: program.into(), version: (major, 1, 0), sound }
    }

    #[test]
    fn freerdp_results() {
        assert_eq!(check_freerdp(&[found("xfreerdp", 3, true)], false).status, Status::Ok);
        assert_eq!(check_freerdp(&[found("xfreerdp", 2, false), found("xfreerdp3", 3, true)], false).detail, "xfreerdp3 3.1.0");
        assert!(check_freerdp(&[found("xfreerdp", 3, false)], false).detail.contains("no sound"));
        assert!(check_freerdp(&[found("xfreerdp", 2, false)], false).detail.contains("too old"));
        assert_eq!(check_freerdp(&[], false).detail, "FreeRDP was not found");
        assert_eq!(check_freerdp(&[], true).status, Status::Ok);
    }

    #[test]
    fn the_best_freerdp_is_chosen() {
        let both = [found("xfreerdp", 2, false), found("sdl-freerdp3", 3, true)];
        assert_eq!(choose_freerdp(&both, false), Some(Launcher { program: "sdl-freerdp3".into(), args: vec![] }));
        let flat = choose_freerdp(&[found("xfreerdp", 3, false)], true).unwrap();
        assert_eq!((flat.program.as_str(), flat.args.last().map(String::as_str)), ("flatpak", Some("com.freerdp.FreeRDP")));
        assert_eq!(choose_freerdp(&[found("xfreerdp", 3, false)], false), None);
        assert_eq!(choose_freerdp(&[], false), None);
    }

    #[test]
    fn podman_results() {
        let ok = check_podman(Some("podman version 6.2.1\n".into()), Some(Ok("true\n".into())));
        assert_eq!((ok.status, ok.detail.as_str()), (Status::Ok, "Podman 6.2.1, rootless"));
        assert!(check_podman(Some("podman version 5.0.0".into()), Some(Ok("false".into()))).detail.contains("root"));
        assert!(check_podman(None, None).help.contains("Install Podman"));
        let broken = check_podman(Some("podman version 4.9.0".into()), Some(Err("newuidmap: not found".into())));
        assert_eq!(broken.status, Status::Fail);
        assert!(broken.detail.contains("newuidmap") && broken.help.contains("subuid"));
    }

    #[test]
    fn docker_results() {
        let ok = check_docker(
            Some("Docker version 27.3.1, build ce12230\n".into()),
            Some(Ok("[name=seccomp,profile=builtin name=cgroupns]\n".into())),
        );
        assert_eq!((ok.status, ok.detail.as_str()), (Status::Ok, "Docker 27.3.1, running as root"));
        let rootless = check_docker(Some("Docker version 27.3.1, build ce12230".into()), Some(Ok("[name=seccomp name=rootless]".into())));
        assert_eq!(rootless.detail, "Docker 27.3.1, rootless");
        assert!(check_docker(None, None).help.contains("Install Docker"));
        let denied = check_docker(
            Some("Docker version 27.3.1, build ce12230".into()),
            Some(Err("permission denied while trying to connect to the Docker daemon socket".into())),
        );
        assert_eq!(denied.status, Status::Fail);
        assert!(denied.help.contains("usermod -aG docker"));
        let stopped = check_docker(
            Some("Docker version 27.3.1, build ce12230".into()),
            Some(Err("failed to connect to the docker API at unix:///var/run/docker.sock".into())),
        );
        assert!(stopped.help.contains("systemctl enable --now docker") && stopped.detail.contains("did not answer"));
    }

    #[test]
    fn the_docker_version_is_read_from_its_first_line() {
        assert_eq!(docker_version("Docker version 29.10.1, build c48360f\n"), "29.10.1");
        assert_eq!(docker_version(""), "");
    }

    #[test]
    fn the_container_program_check_asks_for_a_choice_or_for_an_install() {
        let podman = InstalledEngine { id: EngineKind::Podman, name: "Podman", version: "6.2.1".into() };
        let none = check_no_engine(&[]);
        assert_eq!(none.status, Status::Fail);
        assert!(none.help.contains("Install Podman") && none.help.contains("Install Docker"));
        let both = check_no_engine(&[podman]);
        assert_eq!((both.status, both.detail.as_str()), (Status::Fail, "Choose the program that runs Windows"));
    }

    #[test]
    fn a_missing_keyring_is_a_warning_not_a_failure() {
        assert_eq!(check_keyring(Ok(())).status, Status::Ok);
        let warned = check_keyring(Err("secret-tool is not installed".into()));
        assert_eq!(warned.status, Status::Warn);
        assert!(warned.detail.contains("winapps.conf") && warned.help.contains("libsecret"));
    }

    #[test]
    fn passing_checks_have_no_help() {
        assert!(check_kvm(Access::Ok, true).help.is_empty());
        assert!(check_ram(Some(32_000_000)).help.is_empty());
    }
}
