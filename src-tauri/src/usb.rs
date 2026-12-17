//! USB devices for the Windows machine: which ones this computer has, and
//! plugging them in and out of the running machine.
//!
//! The machine is a QEMU inside the container. Its control channel (QMP) is
//! reachable only from inside, so commands go through `exec` (Podman or Docker) and `nc`.
//! A device is added by vendor and product ID, not by bus address: QEMU then
//! keeps it for Windows when it is unplugged and plugged back in.
//!
//! With Podman (which runs as the user) and rootless Docker, the device's file
//! under /dev/bus/usb has to be writable by the user, or QEMU cannot open it.
//! Most distributions only allow that for some devices, so a device that is not
//! writable says so and offers the one-line udev rule. Docker running as root
//! opens any device, so nothing is asked of the user there.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::engine::{self, Engine};
use crate::machine::{self, MachineConfig, QMP_PORT_IN_CONTAINER};
use crate::{applog, live};

/// The most devices the app keeps for Windows.
pub const MAX_SAVED: usize = 16;

/// A device kept for Windows, found again by its IDs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsbPick {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
}

/// A device plugged into this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct HostUsb {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
    /// The device file under /dev/bus/usb can be written by this user.
    pub writable: bool,
}

/// What the Devices page shows for one device.
#[derive(Debug, PartialEq, Serialize)]
pub struct UsbRow {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
    /// Plugged into this computer right now.
    pub plugged: bool,
    /// Handed to Windows (or waiting for it when unplugged).
    pub in_windows: bool,
    /// Windows can open it (see the module note); always true for a device that is not plugged in.
    pub allowed: bool,
    /// The udev rule that gives this user access, for a device that is not allowed.
    pub rule: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UsbView {
    /// USB passthrough is on for this machine.
    pub enabled: bool,
    /// The machine runs, so devices are plugged in and out live.
    pub running: bool,
    pub devices: Vec<UsbRow>,
    /// Where the udev rule goes.
    pub rule_file: &'static str,
}

const RULE_FILE: &str = "/etc/udev/rules.d/71-winapps-manager.rules";

fn parse_hex(text: &str) -> Option<u16> {
    u16::from_str_radix(text.trim(), 16).ok()
}

fn read(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn can_write(path: &Path) -> bool {
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: c_path is a valid NUL-terminated string.
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

/// The USB devices in `sysfs` (/sys/bus/usb/devices), hubs left out. `nodes` is
/// /dev/bus/usb, where each device has a file `<bus>/<device>`.
pub fn host_devices(sysfs: &Path, nodes: &Path) -> Vec<HostUsb> {
    let Ok(entries) = std::fs::read_dir(sysfs) else { return Vec::new() };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // "usb1" is a root hub; "1-2:1.0" is an interface of the device "1-2".
        if name.starts_with("usb") || name.contains(':') {
            continue;
        }
        let dir = entry.path();
        if read(&dir, "bDeviceClass").as_deref() == Some("09") {
            continue;
        }
        let (Some(vendor_id), Some(product_id)) =
            (read(&dir, "idVendor").as_deref().and_then(parse_hex), read(&dir, "idProduct").as_deref().and_then(parse_hex))
        else {
            continue;
        };
        let label = match (read(&dir, "manufacturer"), read(&dir, "product")) {
            (Some(m), Some(p)) if p.starts_with(&m) => p,
            (Some(m), Some(p)) => format!("{m} {p}"),
            (None, Some(p)) => p,
            (Some(m), None) => m,
            (None, None) => format!("USB device {vendor_id:04x}:{product_id:04x}"),
        };
        let writable =
            match (read(&dir, "busnum").and_then(|b| b.parse::<u32>().ok()), read(&dir, "devnum").and_then(|d| d.parse::<u32>().ok())) {
                (Some(bus), Some(dev)) => can_write(&nodes.join(format!("{bus:03}")).join(format!("{dev:03}"))),
                _ => false,
            };
        found.push(HostUsb { vendor_id, product_id, name: label, writable });
    }
    found.sort_by(|a, b| {
        a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.vendor_id.cmp(&b.vendor_id)).then(a.product_id.cmp(&b.product_id))
    });
    found.dedup_by(|a, b| a.vendor_id == b.vendor_id && a.product_id == b.product_id && a.name == b.name);
    found
}

/// The udev rule that lets the signed-in user open this one device.
pub fn udev_rule(vendor_id: u16, product_id: u16) -> String {
    format!(
        r#"SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", ATTR{{idVendor}}=="{vendor_id:04x}", ATTR{{idProduct}}=="{product_id:04x}", TAG+="uaccess""#
    )
}

/// The id QEMU knows the device by.
fn device_id(vendor_id: u16, product_id: u16) -> String {
    format!("wamusb-{vendor_id:04x}-{product_id:04x}")
}

fn parse_device_id(id: &str) -> Option<(u16, u16)> {
    let rest = id.strip_prefix("wamusb-")?;
    let (vendor, product) = rest.split_once('-')?;
    Some((parse_hex(vendor)?, parse_hex(product)?))
}

// ---- QEMU's control channel ----------------------------------------------------

/// Sends `commands` to the machine's QMP and returns one reply per command.
fn qmp(engine: &Engine, commands: &[Value]) -> Result<Vec<Value>, String> {
    let mut input = String::from("{\"execute\":\"qmp_capabilities\"}\n");
    for c in commands {
        input.push_str(&c.to_string());
        input.push('\n');
    }
    // `cat` ends when the input does; the pause lets QEMU answer before nc closes.
    let script = format!("{{ cat; sleep 1; }} | nc -w 3 127.0.0.1 {QMP_PORT_IN_CONTAINER}");
    let out = engine.run_with_input(&["exec", "-i", &engine.container, "bash", "-c", &script], &input)?;
    if !out.status.success() && out.stdout.is_empty() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(if why.contains("no such container") || why.contains("is not running") {
            "The Windows machine is not running".to_string()
        } else {
            format!("Could not reach the machine's USB control: {}", why.trim().chars().take(300).collect::<String>())
        });
    }
    replies(&String::from_utf8_lossy(&out.stdout), commands.len())
}

/// The answers to the `count` commands in QMP's output, which also holds a
/// greeting, the answer to `qmp_capabilities` and events.
fn replies(output: &str, count: usize) -> Result<Vec<Value>, String> {
    let answers: Vec<Value> = output
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v.get("return").is_some() || v.get("error").is_some())
        .skip(1)
        .collect();
    if answers.len() < count {
        return Err("The machine did not answer the USB command. Is it still starting?".to_string());
    }
    Ok(answers.into_iter().take(count).collect())
}

fn error_text(reply: &Value) -> Option<String> {
    reply.pointer("/error/desc").and_then(|d| d.as_str()).map(String::from)
}

/// The devices plugged into the machine right now.
fn attached(engine: &Engine) -> Result<Vec<(u16, u16)>, String> {
    let replies = qmp(engine, &[json!({"execute": "qom-list", "arguments": {"path": "/machine/peripheral"}})])?;
    if let Some(e) = error_text(&replies[0]) {
        return Err(e);
    }
    Ok(replies[0]["return"]
        .as_array()
        .map(|items| items.iter().filter_map(|i| i["name"].as_str()).filter_map(parse_device_id).collect())
        .unwrap_or_default())
}

fn plug_in(engine: &Engine, vendor_id: u16, product_id: u16) -> Result<(), String> {
    let id = device_id(vendor_id, product_id);
    let replies = qmp(
        engine,
        &[json!({"execute": "device_add", "arguments": {"driver": "usb-host", "vendorid": vendor_id, "productid": product_id, "id": id}})],
    )?;
    match error_text(&replies[0]) {
        None => Ok(()),
        Some(e) if e.contains("failed to open") => Err(
            "Windows could not open this device. This computer has not given you permission to use it: see \"Allow access\" for the device"
                .to_string(),
        ),
        Some(e) => Err(format!("Could not hand the device to Windows: {e}")),
    }
}

fn unplug(engine: &Engine, vendor_id: u16, product_id: u16) -> Result<(), String> {
    let replies = qmp(engine, &[json!({"execute": "device_del", "arguments": {"id": device_id(vendor_id, product_id)}})])?;
    match error_text(&replies[0]) {
        None => Ok(()),
        Some(e) => Err(format!("Could not take the device away from Windows: {e}")),
    }
}

fn machine_runs(engine: &Engine) -> bool {
    matches!(engine::status(engine).state, "running" | "paused")
}

// ---- What the Devices page shows and does ---------------------------------------

/// The page's rows: the devices plugged in, then the kept ones that are not.
fn rows(host: &[HostUsb], saved: &[UsbPick], attached: &[(u16, u16)]) -> Vec<UsbRow> {
    let mut rows: Vec<UsbRow> = host
        .iter()
        .map(|d| {
            let kept = saved.iter().any(|s| (s.vendor_id, s.product_id) == (d.vendor_id, d.product_id));
            UsbRow {
                vendor_id: d.vendor_id,
                product_id: d.product_id,
                name: d.name.clone(),
                plugged: true,
                in_windows: kept || attached.contains(&(d.vendor_id, d.product_id)),
                allowed: d.writable,
                rule: (!d.writable).then(|| udev_rule(d.vendor_id, d.product_id)),
            }
        })
        .collect();
    for s in saved {
        if !host.iter().any(|d| (d.vendor_id, d.product_id) == (s.vendor_id, s.product_id)) {
            rows.push(UsbRow {
                vendor_id: s.vendor_id,
                product_id: s.product_id,
                name: s.name.clone(),
                plugged: false,
                in_windows: true,
                allowed: true,
                rule: None,
            });
        }
    }
    rows
}

fn host_now() -> Vec<HostUsb> {
    host_devices(Path::new("/sys/bus/usb/devices"), Path::new("/dev/bus/usb"))
}

#[tauri::command]
pub async fn usb_list(app: AppHandle, machine: String) -> Result<UsbView, String> {
    let cfg = live::saved(&app, &machine)?;
    tauri::async_runtime::spawn_blocking(move || {
        let engine = Engine::for_config(&cfg);
        let running = cfg.usb_passthrough && machine_runs(&engine);
        let attached = if running { attached(&engine).unwrap_or_default() } else { Vec::new() };
        let devices = if cfg.usb_passthrough {
            let mut host = host_now();
            // Docker running as root opens any device file, so none needs a udev rule.
            if engine.is_rootful_docker() {
                host.iter_mut().for_each(|d| d.writable = true);
            }
            rows(&host, &cfg.usb_devices, &attached)
        } else {
            Vec::new()
        };
        UsbView { enabled: cfg.usb_passthrough, running, devices, rule_file: RULE_FILE }
    })
    .await
    .map_err(|e| e.to_string())
}

/// `devices` with `pick` added or removed (by IDs).
fn with_pick(devices: &[UsbPick], pick: &UsbPick, on: bool) -> Result<Vec<UsbPick>, String> {
    let mut list: Vec<UsbPick> =
        devices.iter().filter(|d| (d.vendor_id, d.product_id) != (pick.vendor_id, pick.product_id)).cloned().collect();
    if on {
        if list.len() >= MAX_SAVED {
            return Err(format!("At most {MAX_SAVED} USB devices can be kept for Windows"));
        }
        list.push(pick.clone());
    }
    Ok(list)
}

/// Hands a device to Windows (or takes it back) and remembers the choice.
#[tauri::command]
pub async fn usb_set(app: AppHandle, machine: String, vendor_id: u16, product_id: u16, name: String, on: bool) -> Result<(), String> {
    let result = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            let cfg = live::saved(&app, &machine)?;
            if !cfg.usb_passthrough {
                return Err("USB devices are not turned on for this machine".to_string());
            }
            let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
            let pick = UsbPick { vendor_id, product_id, name };
            let list = with_pick(&cfg.usb_devices, &pick, on)?;
            let engine = Engine::for_config(&cfg);
            if machine_runs(&engine) {
                let already = attached(&engine)?.contains(&(vendor_id, product_id));
                if on && !already {
                    plug_in(&engine, vendor_id, product_id)?;
                } else if !on && already {
                    unplug(&engine, vendor_id, product_id)?;
                }
            }
            machine::store(&app, &MachineConfig { usb_devices: list, ..cfg })
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(()) => applog::record(
            &app,
            &format!("USB device {vendor_id:04x}:{product_id:04x} {}", if on { "given to Windows" } else { "taken back" }),
        ),
        Err(e) => applog::record(&app, &format!("USB device {vendor_id:04x}:{product_id:04x} not changed: {e}")),
    }
    result
}

/// Plugs the kept devices into a machine that has just started. QEMU is not
/// listening for the first seconds, so this tries for a minute.
pub fn attach_saved(app: &AppHandle, id: &str) {
    let Ok(cfg) = live::saved(app, id) else { return };
    if !cfg.usb_passthrough || cfg.usb_devices.is_empty() {
        return;
    }
    let engine = Engine::for_config(&cfg);
    for _ in 0..30 {
        match attached(&engine) {
            Ok(have) => {
                for d in cfg.usb_devices.iter().filter(|d| !have.contains(&(d.vendor_id, d.product_id))) {
                    if let Err(e) = plug_in(&engine, d.vendor_id, d.product_id) {
                        applog::record(app, &format!("Could not give {} to Windows: {e}", d.name));
                    }
                }
                return;
            }
            Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
    }
    applog::record(app, "Could not give the USB devices to Windows: the machine's USB control did not answer");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineKind;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-usb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn device(sysfs: &Path, name: &str, files: &[(&str, &str)]) {
        let dir = sysfs.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), format!("{text}\n")).unwrap();
        }
    }

    #[test]
    fn the_devices_of_this_computer_are_read_from_sysfs() {
        let root = temp_dir("sysfs");
        let (sysfs, nodes) = (root.join("devices"), root.join("dev"));
        std::fs::create_dir_all(nodes.join("001")).unwrap();
        std::fs::write(nodes.join("001/004"), "").unwrap();
        // The device file of the second device does not exist: not writable.
        device(&sysfs, "usb1", &[("idVendor", "1d6b"), ("idProduct", "0002"), ("bDeviceClass", "09")]);
        device(&sysfs, "1-1", &[("idVendor", "1d6b"), ("idProduct", "0002"), ("bDeviceClass", "09")]);
        device(&sysfs, "1-1:1.0", &[("idVendor", "0000"), ("idProduct", "0000")]);
        device(
            &sysfs,
            "1-2",
            &[
                ("idVendor", "1050"),
                ("idProduct", "0407"),
                ("manufacturer", "Yubico"),
                ("product", "YubiKey OTP+FIDO"),
                ("busnum", "1"),
                ("devnum", "4"),
                ("bDeviceClass", "00"),
            ],
        );
        device(
            &sysfs,
            "1-3",
            &[("idVendor", "046D"), ("idProduct", "c52b"), ("product", "USB Receiver"), ("busnum", "1"), ("devnum", "9")],
        );
        device(&sysfs, "1-4", &[("idVendor", "abcd"), ("idProduct", "0001")]);
        device(&sysfs, "1-5", &[("idVendor", "zzzz"), ("idProduct", "0001")]);

        let found = host_devices(&sysfs, &nodes);
        let names: Vec<(&str, u16, u16, bool)> = found.iter().map(|d| (d.name.as_str(), d.vendor_id, d.product_id, d.writable)).collect();
        assert_eq!(
            names,
            [
                ("USB device abcd:0001", 0xabcd, 0x0001, false),
                ("USB Receiver", 0x046d, 0xc52b, false),
                ("Yubico YubiKey OTP+FIDO", 0x1050, 0x0407, true),
            ]
        );
        assert!(host_devices(&root.join("missing"), &nodes).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_product_name_that_starts_with_the_maker_is_not_doubled() {
        let root = temp_dir("names");
        device(&root, "1-1", &[("idVendor", "0781"), ("idProduct", "5581"), ("manufacturer", "SanDisk"), ("product", "SanDisk Ultra")]);
        assert_eq!(host_devices(&root, &root)[0].name, "SanDisk Ultra");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_udev_rule_names_one_device() {
        assert_eq!(
            udev_rule(0x046d, 0xc52b),
            r#"SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="046d", ATTR{idProduct}=="c52b", TAG+="uaccess""#
        );
    }

    #[test]
    fn device_ids_round_trip() {
        assert_eq!(device_id(0x46d, 0xc52b), "wamusb-046d-c52b");
        assert_eq!(parse_device_id("wamusb-046d-c52b"), Some((0x46d, 0xc52b)));
        assert_eq!(parse_device_id("wamusb-zz-1"), None);
        assert_eq!(parse_device_id("usb-tablet"), None);
        assert_eq!(parse_device_id("wamusb-1"), None);
    }

    #[test]
    fn answers_are_picked_out_of_the_qmp_output() {
        let output = concat!(
            r#"{"QMP": {"version": {}, "capabilities": ["oob"]}}"#,
            "\n",
            r#"{"return": {}}"#,
            "\n",
            r#"{"return": [{"name": "wamusb-1050-0407", "type": "child<usb-host>"}, {"name": "usb-tablet", "type": "x"}]}"#,
            "\n",
            r#"{"timestamp": {"seconds": 1}, "event": "DEVICE_DELETED", "data": {}}"#,
            "\n",
            r#"{"error": {"class": "DeviceNotFound", "desc": "Device 'x' not found"}}"#,
            "\n",
        );
        let got = replies(output, 2).unwrap();
        assert_eq!(got[0]["return"][0]["name"], "wamusb-1050-0407");
        assert_eq!(error_text(&got[1]).unwrap(), "Device 'x' not found");
        assert!(replies(output, 3).is_err(), "a missing answer is not invented");
        assert!(replies("", 1).is_err());
    }

    /// A stand-in for the container program that answers `exec ... bash -c ... nc` with `reply`
    /// and writes what it was sent to `<dir>/sent`.
    fn fake_podman(dir: &Path, reply: &str, code: i32) -> Engine {
        let program = dir.join("podman");
        crate::test_support::write_script(
            &program,
            &format!("cat > {d}/sent\ncat <<'EOF'\n{reply}\nEOF\nexit {code}\n", d = dir.display()),
        );
        Engine::with_program(EngineKind::Podman, program)
    }

    #[test]
    fn a_device_is_added_by_its_ids() {
        let dir = temp_dir("add");
        let engine = fake_podman(&dir, "{\"QMP\": {}}\n{\"return\": {}}\n{\"return\": {}}", 0);
        plug_in(&engine, 0x1050, 0x0407).unwrap();
        let sent = std::fs::read_to_string(dir.join("sent")).unwrap();
        let lines: Vec<&str> = sent.lines().collect();
        assert_eq!(lines[0], r#"{"execute":"qmp_capabilities"}"#);
        let add: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(add["execute"], "device_add");
        assert_eq!(add["arguments"], json!({"driver": "usb-host", "vendorid": 0x1050, "productid": 0x0407, "id": "wamusb-1050-0407"}));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_device_that_cannot_be_opened_points_to_the_permission() {
        let dir = temp_dir("open");
        let engine = fake_podman(
            &dir,
            "{\"QMP\": {}}\n{\"return\": {}}\n{\"error\": {\"class\": \"GenericError\", \"desc\": \"failed to open host usb device 1:2\"}}",
            0,
        );
        let e = plug_in(&engine, 1, 2).unwrap_err();
        assert!(e.contains("permission") && e.contains("Allow access"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn other_qemu_errors_are_passed_on() {
        let dir = temp_dir("other");
        let engine =
            fake_podman(&dir, "{\"QMP\": {}}\n{\"return\": {}}\n{\"error\": {\"class\": \"GenericError\", \"desc\": \"Duplicate ID\"}}", 0);
        assert_eq!(plug_in(&engine, 1, 2).unwrap_err(), "Could not hand the device to Windows: Duplicate ID");
        assert_eq!(unplug(&engine, 1, 2).unwrap_err(), "Could not take the device away from Windows: Duplicate ID");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_attached_devices_are_listed_from_the_machine() {
        let dir = temp_dir("list");
        let engine = fake_podman(
            &dir,
            "{\"QMP\": {}}\n{\"return\": {}}\n{\"return\": [{\"name\": \"wamusb-1050-0407\", \"type\": \"x\"}, {\"name\": \"usb-tablet\", \"type\": \"x\"}]}",
            0,
        );
        assert_eq!(attached(&engine).unwrap(), [(0x1050, 0x0407)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_machine_that_is_not_running_is_told_plainly() {
        let dir = temp_dir("down");
        let program = dir.join("podman");
        crate::test_support::write_script(&program, "cat >/dev/null\necho 'Error: no such container winapps-manager' >&2\nexit 125\n");
        let e = attached(&Engine::with_program(EngineKind::Podman, program)).unwrap_err();
        assert_eq!(e, "The Windows machine is not running");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn host(name: &str, vendor_id: u16, product_id: u16, writable: bool) -> HostUsb {
        HostUsb { vendor_id, product_id, name: name.into(), writable }
    }

    fn pick(name: &str, vendor_id: u16, product_id: u16) -> UsbPick {
        UsbPick { vendor_id, product_id, name: name.into() }
    }

    #[test]
    fn rows_show_plugged_devices_first_then_kept_ones_that_are_away() {
        let hosts = [host("Key", 1, 1, true), host("Stick", 2, 2, false)];
        let saved = [pick("Key", 1, 1), pick("Printer", 3, 3)];
        let r = rows(&hosts, &saved, &[(1, 1)]);
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].name.as_str(), r[0].plugged, r[0].in_windows, r[0].allowed, r[0].rule.is_none()), ("Key", true, true, true, true));
        assert_eq!((r[1].name.as_str(), r[1].plugged, r[1].in_windows, r[1].allowed), ("Stick", true, false, false));
        assert_eq!(r[1].rule.as_deref(), Some(udev_rule(2, 2).as_str()));
        assert_eq!((r[2].name.as_str(), r[2].plugged, r[2].in_windows, r[2].allowed), ("Printer", false, true, true));
    }

    #[test]
    fn a_device_the_machine_holds_shows_as_in_windows_even_if_not_kept() {
        let r = rows(&[host("Key", 1, 1, true)], &[], &[(1, 1)]);
        assert!(r[0].in_windows);
    }

    #[test]
    fn kept_devices_are_added_replaced_removed_and_limited() {
        let a = pick("A", 1, 1);
        let list = with_pick(&[], &a, true).unwrap();
        assert_eq!(list, std::slice::from_ref(&a));
        assert_eq!(with_pick(&list, &pick("A renamed", 1, 1), true).unwrap(), [pick("A renamed", 1, 1)]);
        assert!(with_pick(&list, &a, false).unwrap().is_empty());
        let full: Vec<UsbPick> = (0..MAX_SAVED as u16).map(|i| pick("x", i, i)).collect();
        assert!(with_pick(&full, &pick("y", 999, 999), true).is_err());
        assert_eq!(with_pick(&full, &pick("y", 0, 0), true).unwrap().len(), MAX_SAVED, "replacing one is not adding");
    }
}
