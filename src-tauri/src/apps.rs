//! The Apps page: the list of Windows programs and Store apps (asked of the
//! guest service and kept on disk, so the page still works while Windows is
//! off), the custom apps the person added, which ones are favourites and how
//! often each was opened, and opening one program in its own window with
//! FreeRDP.
//!
//! With several machines, each keeps its own list of apps and its own open
//! counts (in its own folder, so forgetting a machine forgets them too). The
//! custom apps and the favourites belong to the person and are the same
//! whichever machine is shown: a favourite that the other machine does not have
//! is not shown there, and comes back when its machine is shown.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::live::{connection_arguments, password_for, saved, spawn_freerdp_status};
use crate::machine::{self, MachineConfig};
use crate::settings::{self, config_dir, write_atomic};
use crate::{applog, checks, guest, rdp_args, winapps_conf};

/// The scan of the Start menu takes a few seconds on a machine with many programs.
const LIST_TIMEOUT: Duration = Duration::from_secs(120);
/// A picture larger than this is not an icon.
const MAX_ICON_BYTES: usize = 256 * 1024;
const MAX_APPS: usize = 2000;

const CACHE_FILE: &str = "apps.json";
const STATE_FILE: &str = "apps-state.json";
/// How often and when each app was opened on one machine (in its folder).
const USAGE_FILE: &str = "usage.json";
const CUSTOM_FILE: &str = "custom-apps.json";

const MAX_CUSTOM_APPS: usize = 200;
const MAX_NAME_CHARS: usize = 100;
const MAX_PATH_CHARS: usize = 1000;
const MAX_ARGS_CHARS: usize = 4000;
/// Pictures a custom app may use, as their web-address type and what they start with.
const ICON_TYPES: [&str; 5] = ["png", "jpeg", "gif", "webp", "svg+xml"];

/// One program Windows can open in its own window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// Stays the same from one scan to the next: favourites and counts hang on it.
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub workdir: String,
    /// Where it comes from: "windows" (the Start menu), "store" (a Microsoft
    /// Store app) or "custom" (added here).
    pub source: String,
    /// The icon as a `data:image/png;base64,...` address, when there is one.
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    /// When the list was read from Windows (seconds since 1970); 0 when never.
    fetched_at: u64,
    apps: Vec<App>,
}

/// How often and when an app was opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub count: u32,
    /// Seconds since 1970.
    pub last: u64,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct State {
    favourites: Vec<String>,
}

/// Everything the Apps page shows.
#[derive(Debug, Serialize)]
pub struct AppsView {
    apps: Vec<App>,
    fetched_at: u64,
    favourites: Vec<String>,
    usage: BTreeMap<String, Usage>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---- Files ---------------------------------------------------------------------

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    write_atomic(path, &serde_json::to_string(value).map_err(|e| e.to_string())?)
}

/// Changes to the state and custom app files are made one at a time, so two
/// clicks cannot lose each other.
static STATE_LOCK: Mutex<()> = Mutex::new(());
static USAGE_LOCK: Mutex<()> = Mutex::new(());
static CUSTOM_LOCK: Mutex<()> = Mutex::new(());

/// Reads a file, lets `change` edit it (and say what it found), and writes it back.
fn update_file<T: Serialize + serde::de::DeserializeOwned + Default, R>(
    lock: &Mutex<()>,
    path: &Path,
    change: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut value: T = read_json(path);
    let result = change(&mut value)?;
    write_json(path, &value)?;
    Ok(result)
}

/// Reads the state, lets `change` edit it, and writes it back.
fn update_state(dir: &Path, change: impl FnOnce(&mut State)) -> Result<(), String> {
    update_file(&STATE_LOCK, &dir.join(STATE_FILE), |state| {
        change(state);
        Ok(())
    })
}

/// Reads the open counts of the machine whose folder is `machine_dir`, lets
/// `change` edit them, and writes them back.
fn update_usage(machine_dir: &Path, change: impl FnOnce(&mut BTreeMap<String, Usage>)) -> Result<(), String> {
    update_file(&USAGE_LOCK, &machine_dir.join(USAGE_FILE), |usage| {
        change(usage);
        Ok(())
    })
}

fn update_custom<R>(dir: &Path, change: impl FnOnce(&mut Vec<App>) -> Result<R, String>) -> Result<R, String> {
    update_file(&CUSTOM_LOCK, &dir.join(CUSTOM_FILE), change)
}

/// The apps read from the machine whose folder is `machine_dir`, then the
/// custom ones from `dir` (the person's own files).
fn view(dir: &Path, machine_dir: &Path) -> AppsView {
    let cache: Cache = read_json(&machine_dir.join(CACHE_FILE));
    let custom: Vec<App> = read_json(&dir.join(CUSTOM_FILE));
    let state: State = read_json(&dir.join(STATE_FILE));
    let usage: BTreeMap<String, Usage> = read_json(&machine_dir.join(USAGE_FILE));
    let mut apps = cache.apps;
    apps.extend(custom);
    AppsView { apps, fetched_at: cache.fetched_at, favourites: state.favourites, usage }
}

// ---- The list from Windows ---------------------------------------------------

#[derive(Deserialize)]
struct GuestList {
    apps: Vec<App>,
}

/// An id is what the guest service builds from a name: letters and digits only.
/// It goes into a web address, so nothing else is let through.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Base64 (RFC 4648, with padding): how a picture travels inside a web address.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Asks the guest service to read the Start menu again, and fetches each icon.
/// An app whose icon cannot be fetched is still listed (the page draws a letter).
fn fetch_list(cfg: &MachineConfig) -> Result<Vec<App>, String> {
    let list: GuestList = guest::json_within(cfg.guest_port, &cfg.guest_token, "/apps?refresh=1", LIST_TIMEOUT)?
        .ok_or("This Windows machine's WinApps service is too old to list apps. Set the machine up again from the Setup page.")?;
    let mut apps = Vec::new();
    for mut app in list.apps.into_iter().take(MAX_APPS) {
        if !valid_id(&app.id) || app.name.trim().is_empty() || app.path.trim().is_empty() {
            continue;
        }
        // The guest says "store" or "windows"; "custom" is only ever made here.
        if app.source != "store" {
            app.source = "windows".to_string();
        }
        app.icon = guest::bytes(cfg.guest_port, &cfg.guest_token, &format!("/icon?id={}", app.id))
            .ok()
            .flatten()
            .filter(|png| png.len() <= MAX_ICON_BYTES && is_png(png))
            .map(|png| format!("data:image/png;base64,{}", base64(&png)));
        apps.push(app);
    }
    Ok(apps)
}

// ---- Custom apps -----------------------------------------------------------------

/// What the form for a custom app sends.
#[derive(Debug, Deserialize)]
pub struct CustomAppInput {
    /// Set when an existing custom app is edited.
    id: Option<String>,
    name: String,
    /// The program's path inside Windows.
    path: String,
    args: String,
    /// A picture as a `data:image/...;base64,...` address, or none.
    icon: Option<String>,
}

/// Whether `icon` is a picture this app made from a file (`icon_from_file`) or
/// Windows: an allowed type, base64, and not larger than an icon may be.
fn valid_icon(icon: &str) -> bool {
    let Some(rest) = icon.strip_prefix("data:image/") else { return false };
    let Some((kind, data)) = rest.split_once(";base64,") else { return false };
    ICON_TYPES.contains(&kind)
        && data.len() <= MAX_ICON_BYTES.div_ceil(3) * 4
        && data.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

fn clean_text(what: &str, value: &str, max: usize, required: bool) -> Result<String, String> {
    let value = value.trim();
    if required && value.is_empty() {
        return Err(format!("Give the app a {what}"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("The {what} cannot hold a line break or other control character"));
    }
    if value.chars().count() > max {
        return Err(format!("The {what} is longer than {max} characters"));
    }
    Ok(value.to_string())
}

/// The custom app the form describes, checked, with the id it is kept under.
fn custom_app(input: CustomAppInput, id: String) -> Result<App, String> {
    let icon = match input.icon {
        Some(icon) if !valid_icon(&icon) => return Err("That picture cannot be used as an icon".to_string()),
        other => other,
    };
    Ok(App {
        id,
        name: clean_text("name", &input.name, MAX_NAME_CHARS, true)?,
        path: clean_text("program path", &input.path, MAX_PATH_CHARS, true)?,
        args: clean_text("arguments", &input.args, MAX_ARGS_CHARS, false)?,
        workdir: String::new(),
        source: "custom".to_string(),
        icon,
    })
}

/// A new id: "c" and twelve hex digits, which no id from Windows (sixteen) can equal.
fn new_custom_id() -> Result<String, String> {
    Ok(format!("c{}", &crate::oem::new_token()?[..12]))
}

/// The type of a picture from its first bytes, as it goes in a web address.
fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if is_png(bytes) {
        return Some("png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))).then_some("svg+xml")
}

/// A picture file on this computer as an icon address.
fn icon_from_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > MAX_ICON_BYTES as u64 {
        return Err(format!("That picture is larger than {} KB, which is too much for an icon", MAX_ICON_BYTES / 1024));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let kind = sniff_image(&bytes).ok_or("That file is not a PNG, JPEG, GIF, WebP or SVG picture")?;
    Ok(format!("data:image/{kind};base64,{}", base64(&bytes)))
}

/// Text for the query part of a web address.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The icon of the program at `path` in Windows, drawn by the guest service; none
/// when the file has no icon (or does not exist).
fn windows_file_icon(cfg: &MachineConfig, path: &str) -> Result<Option<String>, String> {
    if !guest::healthy(cfg.guest_port, &cfg.guest_token) {
        return Err("Windows has to be running to read a program's icon".to_string());
    }
    let png = guest::bytes(cfg.guest_port, &cfg.guest_token, &format!("/icon/file?path={}", percent_encode(path)))?;
    Ok(png.filter(|png| png.len() <= MAX_ICON_BYTES && is_png(png)).map(|png| format!("data:image/png;base64,{}", base64(&png))))
}

// ---- Scaling -------------------------------------------------------------------

/// FreeRDP's argument for the size of the app windows. Nothing is sent at 100,
/// so the default stays what it always was. `/scale-desktop` sizes Store apps
/// too; `/scale-device` (the three sizes Store apps have) changed nothing in a
/// RemoteApp window when tried against Windows 11.
fn scaling_arguments(percent: u32) -> String {
    if percent == 100 {
        return String::new();
    }
    format!("/scale-desktop:{percent}\n")
}

// ---- Opening a program ---------------------------------------------------------

/// FreeRDP reads `/app:` as a list split at commas. A value with a comma in it
/// only survives when its whole `key:value` is wrapped in double quotes (a
/// comma is otherwise a split, and `\,` keeps its backslash). Quotes inside a
/// value cannot be passed at all, whatever wraps them: see `needs_a_helper`.
fn app_element(key: &str, value: &str) -> String {
    if value.contains(',') {
        format!("\"{key}:{value}\"")
    } else {
        format!("{key}:{value}")
    }
}

/// A line break would start a new FreeRDP argument, since they are given one per line.
fn one_line(what: &str, value: &str) -> Result<(), String> {
    if value.contains(['\n', '\r', '\0']) {
        return Err(format!("The {what} of this app has a line break in it"));
    }
    Ok(())
}

/// Whether the program's path or arguments hold a quote mark, which FreeRDP's
/// `/app:` cannot carry.
fn needs_a_helper(app: &App) -> bool {
    app.path.contains(['"', '\'']) || app.args.contains(['"', '\''])
}

/// PowerShell's text for a value inside single quotes.
fn powershell_text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The arguments that make Windows PowerShell start the program itself, with
/// its path, arguments and folder given as one block of base64, a text that
/// holds no comma or quote. Used for the programs `/app:` cannot carry as they
/// are. PowerShell runs hidden and ends as soon as the program has started.
fn helper_command(app: &App) -> String {
    let mut script = format!("Start-Process -FilePath {}", powershell_text(&app.path));
    if !app.args.trim().is_empty() {
        script += &format!(" -ArgumentList {}", powershell_text(&app.args));
    }
    if !app.workdir.trim().is_empty() && !app.workdir.contains('%') {
        script += &format!(" -WorkingDirectory {}", powershell_text(&app.workdir));
    }
    // PowerShell wants UTF-16, little end first.
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!("-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -EncodedCommand {}", base64(&utf16))
}

const CONHOST: &str = r"C:\Windows\System32\conhost.exe";

/// Whether Windows 11 would open this program in Windows Terminal, which a
/// Remote Desktop app window cannot draw: the window shows as an empty frame
/// with no prompt and cannot be moved or closed. These programs are started
/// through `conhost.exe` instead, the classic console window. A path with a
/// space is left alone: it would need quotes, which `/app:` cannot carry.
fn opens_in_windows_terminal(path: &str) -> bool {
    let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    !path.contains(' ') && ["cmd.exe", "powershell.exe", "pwsh.exe", "wsl.exe"].contains(&name.as_str())
}

const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

/// A name for the window, made of letters and digits: the window class names
/// the app for the desktop's taskbar.
fn window_class(name: &str) -> String {
    let slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug = slug.split('-').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-");
    format!("winapps-manager-{}", if slug.is_empty() { "app" } else { &slug })
}

/// What FreeRDP is given to open `app` alone in a window: one argument per line.
///
/// Windows opens the program in the folder of the program itself, not the
/// shortcut's folder: FreeRDP's `workdir:` is not honoured, so it is not sent.
fn app_arguments(cfg: &MachineConfig, password: &str, app: &App) -> Result<String, String> {
    one_line("name", &app.name)?;
    one_line("path", &app.path)?;
    one_line("arguments", &app.args)?;
    one_line("folder", &app.workdir)?;

    // The name is only a label for the window; it never needs a comma or quote.
    let label: String = app.name.chars().filter(|c| !matches!(c, ',' | '"' | '\'')).collect();
    let label = if label.trim().is_empty() { "App" } else { label.trim() };
    let (program, command) = if needs_a_helper(app) {
        (POWERSHELL.to_string(), helper_command(app))
    } else {
        // A backslash at the end of a word would hide the comma after it from FreeRDP.
        let args = if app.args.ends_with('\\') { format!("{} ", app.args) } else { app.args.clone() };
        if opens_in_windows_terminal(&app.path) {
            (CONHOST.to_string(), format!("{} {args}", app.path).trim_end().to_string())
        } else {
            (app.path.clone(), args)
        }
    };
    // The name comes first and is never quoted: when the first and the last
    // word are both quoted, FreeRDP takes the outer quotes as a wrapper around
    // the whole list and stops splitting it.
    let mut elements = vec![format!("name:{label}"), app_element("program", &program)];
    if !command.trim().is_empty() {
        elements.push(app_element("cmd", &command));
    }

    let mut lines = connection_arguments(cfg, password)?;
    lines.push(format!("/app:{}", elements.join(",")));
    lines.push(format!("/wm-class:{}", window_class(&app.name)));
    lines.extend(["+clipboard", "/sound", "+auto-reconnect"].map(String::from));
    Ok(lines.join("\n") + "\n")
}

/// FreeRDP's exit code when Windows ended the session because the last app
/// closed ("logoff by user"), and when another connection took the session over.
const EXIT_LOGOFF: i32 = 12;
const EXIT_REPLACED: i32 = 5;

fn end_message(name: &str, end: &std::io::Result<std::process::ExitStatus>, why: &str) -> String {
    let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
    match end {
        Ok(s) if s.success() => format!("{name} closed"),
        Ok(s) if s.code() == Some(EXIT_LOGOFF) => format!("{name} closed (Windows ended the session)"),
        Ok(s) if s.code() == Some(EXIT_REPLACED) => format!("{name} moved to the window of the app opened after it"),
        Ok(s) => format!("{name}: Remote Desktop ended with {s}{why}"),
        Err(e) => format!("{name}: Remote Desktop ended: {e}"),
    }
}

/// Whether FreeRDP ending like this means the app did not open. Closing the
/// window, Windows ending the session, and another window taking over the
/// session are how an app is normally left.
fn is_failure(end: &std::io::Result<std::process::ExitStatus>) -> bool {
    match end {
        Ok(s) => !(s.success() || matches!(s.code(), Some(EXIT_LOGOFF | EXIT_REPLACED))),
        Err(_) => true,
    }
}

/// How long to wait for FreeRDP to give up. A window that opens keeps FreeRDP
/// running; one that cannot connect ends it within a second or two.
const OPEN_WAIT: Duration = Duration::from_secs(4);

/// Starts FreeRDP for `name` and waits a moment: when it ends at once with a
/// failure, that is the answer; otherwise the window is open (or opening).
/// How it ends later is told to `record`.
fn open_window(
    launcher: &checks::Launcher,
    text: &str,
    name: &str,
    wait: Duration,
    record: impl Fn(&str) + Send + 'static,
) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let name = name.to_string();
    spawn_freerdp_status(launcher, text, {
        let name = name.clone();
        move |end, why| {
            let message = end_message(&name, &end, &why);
            record(&message);
            let _ = tx.send(is_failure(&end).then_some(message));
        }
    })?;
    match rx.recv_timeout(wait) {
        Ok(Some(message)) => Err(format!("{name} did not open. {}", message.strip_prefix(&format!("{name}: ")).unwrap_or(&message))),
        _ => Ok(()),
    }
}

// ---- Commands ------------------------------------------------------------------

/// The saved list, favourites and counts. Does not ask Windows.
#[tauri::command]
pub async fn apps_load(app: AppHandle, machine: String) -> Result<AppsView, String> {
    let dir = config_dir(&app)?;
    // With no machine there is no list, and the person's own apps show alone.
    let machine_dir = machine::machine_dir(&app, &machine).unwrap_or_else(|_| dir.join("machines"));
    tauri::async_runtime::spawn_blocking(move || view(&dir, &machine_dir)).await.map_err(|e| e.to_string())
}

/// Asks the running Windows for its apps, keeps the answer, and returns it.
#[tauri::command]
pub async fn apps_refresh(app: AppHandle, machine: String) -> Result<AppsView, String> {
    let cfg = saved(&app, &machine)?;
    let dir = config_dir(&app)?;
    let machine_dir = machine::machine_dir(&app, &cfg.id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        if !guest::healthy(cfg.guest_port, &cfg.guest_token) {
            return Err("The WinApps service in Windows does not answer. Start Windows and wait a moment.".to_string());
        }
        let apps = fetch_list(&cfg)?;
        write_json(&machine_dir.join(CACHE_FILE), &Cache { fetched_at: now(), apps })?;
        Ok(view(&dir, &machine_dir))
    })
    .await
    .map_err(|e| e.to_string())?;
    match &result {
        Ok(v) => applog::record(&app, &format!("Read {} apps from Windows", v.apps.len())),
        Err(e) => applog::record(&app, &format!("Could not read the apps from Windows: {e}")),
    }
    result
}

/// Pins an app to the Favourites row, or takes it off.
#[tauri::command]
pub async fn app_set_favourite(app: AppHandle, id: String, favourite: bool) -> Result<(), String> {
    let dir = config_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        update_state(&dir, |state| {
            state.favourites.retain(|f| *f != id);
            if favourite {
                state.favourites.push(id);
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Adds a custom app, or changes one (when the form carries its id). Returns
/// its name and the page's list again.
fn save_custom(dir: &Path, machine_dir: &Path, input: CustomAppInput) -> Result<(String, AppsView), String> {
    let editing = input.id.clone();
    let name = update_custom(dir, |list| {
        let id = match editing {
            Some(id) => {
                if !list.iter().any(|a| a.id == id) {
                    return Err("That custom app is gone. Close this and add it again.".to_string());
                }
                id
            }
            None if list.len() >= MAX_CUSTOM_APPS => return Err(format!("There can be {MAX_CUSTOM_APPS} custom apps at most")),
            None => new_custom_id()?,
        };
        let made = custom_app(input, id)?;
        let name = made.name.clone();
        match list.iter_mut().find(|a| a.id == made.id) {
            Some(slot) => *slot = made,
            None => list.push(made),
        }
        Ok(name)
    })?;
    Ok((name, view(dir, machine_dir)))
}

/// Takes a custom app away, with its star and its count.
fn remove_custom(dir: &Path, machine_dir: &Path, id: &str) -> Result<(String, AppsView), String> {
    let name = update_custom(dir, |list| {
        let at = list.iter().position(|a| a.id == id).ok_or("That is not a custom app, so it cannot be removed here")?;
        Ok(list.remove(at).name)
    })?;
    update_state(dir, |state| state.favourites.retain(|f| f != id))?;
    update_usage(machine_dir, |usage| {
        usage.remove(id);
    })?;
    Ok((name, view(dir, machine_dir)))
}

/// Adds a custom app, or changes one. Returns the page's list again.
#[tauri::command]
pub async fn custom_app_save(app: AppHandle, machine: String, input: CustomAppInput) -> Result<AppsView, String> {
    let dir = config_dir(&app)?;
    let machine_dir = machine::machine_dir(&app, &machine)?;
    let result = tauri::async_runtime::spawn_blocking(move || save_custom(&dir, &machine_dir, input)).await.map_err(|e| e.to_string())?;
    match result {
        Ok((name, v)) => {
            applog::record(&app, &format!("Saved the custom app {name}"));
            Ok(v)
        }
        Err(e) => {
            applog::record(&app, &format!("Could not save a custom app: {e}"));
            Err(e)
        }
    }
}

/// Takes a custom app away, with its star and its count.
#[tauri::command]
pub async fn custom_app_remove(app: AppHandle, machine: String, id: String) -> Result<AppsView, String> {
    let dir = config_dir(&app)?;
    let machine_dir = machine::machine_dir(&app, &machine)?;
    let (name, v) =
        tauri::async_runtime::spawn_blocking(move || remove_custom(&dir, &machine_dir, &id)).await.map_err(|e| e.to_string())??;
    applog::record(&app, &format!("Removed the custom app {name}"));
    Ok(v)
}

/// A picture file from this computer, as an icon address.
#[tauri::command]
pub async fn app_icon_from_file(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || icon_from_file(Path::new(&path))).await.map_err(|e| e.to_string())?
}

/// The icon of a program inside Windows, which has to be running. None when the
/// file has no icon.
#[tauri::command]
pub async fn app_icon_from_windows(app: AppHandle, machine: String, path: String) -> Result<Option<String>, String> {
    let cfg = saved(&app, &machine)?;
    tauri::async_runtime::spawn_blocking(move || windows_file_icon(&cfg, path.trim())).await.map_err(|e| e.to_string())?
}

/// Opens one app in its own window, and counts it.
#[tauri::command]
pub async fn app_launch(app: AppHandle, machine: String, id: String) -> Result<(), String> {
    let cfg = saved(&app, &machine)?;
    let dir = config_dir(&app)?;
    let machine_dir = machine::machine_dir(&app, &cfg.id)?;
    let settings = settings::get_settings(app.clone());
    let result = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            let found = view(&dir, &machine_dir)
                .apps
                .into_iter()
                .find(|a| a.id == id)
                .ok_or("That app is not in the list any more. Refresh the list.")?;
            let launcher = checks::find_freerdp()?;
            let text = app_arguments(&cfg, &password_for(&app, &cfg)?, &found)?
                + &scaling_arguments(winapps_conf::app_scale())
                + &rdp_args::app_screen_argument(&launcher);
            let text = rdp_args::apply(&text, &settings, &winapps_conf::launch_flags(false)?, false);
            open_window(&launcher, &text, &found.name, OPEN_WAIT, move |message| applog::record(&app, message))?;
            update_usage(&machine_dir, |usage| {
                let entry = usage.entry(found.id.clone()).or_default();
                entry.count = entry.count.saturating_add(1);
                entry.last = now();
            })?;
            Ok::<String, String>(found.name)
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    match result {
        Ok(name) => {
            applog::record(&app, &format!("Opened {name}"));
            Ok(())
        }
        Err(e) => {
            applog::record(&app, &format!("Could not open an app: {e}"));
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn cfg() -> MachineConfig {
        MachineConfig { username: "nick".into(), rdp_port: 47400, ..MachineConfig::default_for("/x") }
    }

    fn app(name: &str, path: &str, args: &str, workdir: &str) -> App {
        App {
            id: "abc123".into(),
            name: name.into(),
            path: path.into(),
            args: args.into(),
            workdir: workdir.into(),
            source: "windows".into(),
            icon: None,
        }
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn base64_matches_the_standard_examples() {
        for (plain, coded) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64(plain.as_bytes()), coded, "{plain}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00, 0x10]), "//4AEA==");
    }

    #[test]
    fn only_plain_ids_go_into_a_web_address() {
        assert!(valid_id("47528d7cfb4d79eb"));
        for bad in ["", "a b", "a/b", "a?b=1", "a&b", "../x", &"x".repeat(65)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn an_app_opens_in_its_own_window_with_the_password_on_stdin_lines() {
        let text = app_arguments(&cfg(), "pw", &app("Notepad", r"C:\Windows\notepad.exe", "", "")).unwrap();
        let l = lines(&text);
        assert_eq!(&l[..4], ["/v:127.0.0.1:47400", "/u:nick", "/p:pw", "/cert:tofu"]);
        assert!(l.contains(&r"/app:name:Notepad,program:C:\Windows\notepad.exe"), "{l:?}");
        assert!(l.contains(&"/wm-class:winapps-manager-notepad"));
        assert!(l.contains(&"+clipboard") && l.contains(&"/sound") && l.contains(&"+auto-reconnect"));
        assert!(!l.iter().any(|x| x.starts_with("/dynamic-resolution") || x.starts_with("/size")), "an app window is not a desktop");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn arguments_are_passed_on_and_the_folder_is_not_sent() {
        let text = app_arguments(
            &cfg(),
            "pw",
            &app(
                "Edge",
                r"C:\Program Files (x86)\Edge\msedge.exe",
                "--source-shortcut-location=start-menu",
                r"C:\Program Files (x86)\Edge",
            ),
        )
        .unwrap();
        assert!(
            lines(&text)
                .contains(&r"/app:name:Edge,program:C:\Program Files (x86)\Edge\msedge.exe,cmd:--source-shortcut-location=start-menu"),
            "{text}"
        );
        assert!(!text.contains("workdir"), "FreeRDP does not honour it: {text}");
    }

    #[test]
    fn commas_are_wrapped_the_way_freerdp_reads_them() {
        // Found against FreeRDP 3.33 and a real Windows: a comma inside a word
        // splits it, `\,` keeps its backslash, and a word wrapped in double
        // quotes is kept whole.
        let text = app_arguments(
            &cfg(),
            "pw",
            &app("Foo, Incs Tool", r"C:\Program Files\Foo, Inc\foo.exe", "--list=a,b", r"C:\Program Files\Foo, Inc\"),
        )
        .unwrap();
        let app_line = lines(&text).into_iter().find(|l| l.starts_with("/app:")).unwrap();
        assert_eq!(app_line, r#"/app:name:Foo Incs Tool,"program:C:\Program Files\Foo, Inc\foo.exe","cmd:--list=a,b""#);
        // The first word is never quoted, so FreeRDP never takes the list for one quoted word.
        assert!(app_line.starts_with("/app:name:"));
    }

    /// Base64 back to bytes: only for reading what the code made.
    fn unbase64(text: &str) -> Vec<u8> {
        const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let (mut bits, mut have) = (0u32, 0);
        for c in text.trim_end_matches('=').chars() {
            bits = (bits << 6) | ALPHABET.find(c).expect("base64") as u32;
            have += 6;
            if have >= 8 {
                have -= 8;
                out.push((bits >> have & 0xff) as u8);
            }
        }
        out
    }

    /// The script PowerShell would read from a helper command.
    fn helper_script(command: &str) -> String {
        let encoded = command.rsplit("-EncodedCommand ").next().unwrap();
        let units: Vec<u16> = unbase64(encoded).chunks(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn a_program_with_quotes_is_started_by_powershell_from_one_block_of_base64() {
        let a = app("VS Prompt", r"C:\Windows\System32\cmd.exe", r#"/k "C:\Tools\vars.bat" it's, "ok""#, r"C:\Users\me");
        let text = app_arguments(&cfg(), "pw", &a).unwrap();
        let app_line = lines(&text).into_iter().find(|l| l.starts_with("/app:")).unwrap();
        assert!(
            app_line.starts_with(r"/app:name:VS Prompt,program:C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe,cmd:-NoProfile "),
            "{app_line}"
        );
        assert!(app_line.contains("-WindowStyle Hidden"));
        let encoded = app_line.rsplit("-EncodedCommand ").next().unwrap();
        assert!(!encoded.contains(['"', '\'', ',']), "nothing FreeRDP would split or choke on: {encoded}");
        assert_eq!(
            helper_script(app_line),
            r#"Start-Process -FilePath 'C:\Windows\System32\cmd.exe' -ArgumentList '/k "C:\Tools\vars.bat" it''s, "ok"' -WorkingDirectory 'C:\Users\me'"#
        );
    }

    #[test]
    fn the_helper_leaves_out_what_is_empty_or_not_expanded() {
        assert_eq!(helper_script(&helper_command(&app("X", r"C:\it's.exe", "", ""))), r"Start-Process -FilePath 'C:\it''s.exe'");
        assert_eq!(helper_script(&helper_command(&app("X", r"C:\x.exe", "  ", "%HOMEPATH%"))), r"Start-Process -FilePath 'C:\x.exe'");
    }

    #[test]
    fn a_trailing_backslash_cannot_hide_the_comma_after_it() {
        let text = app_arguments(&cfg(), "pw", &app("X", r"C:\x.exe", r"C:\dir\", r"C:\")).unwrap();
        assert!(lines(&text).contains(&r"/app:name:X,program:C:\x.exe,cmd:C:\dir\ "), "{text}");
    }

    #[test]
    fn a_name_of_only_quotes_still_gets_a_label() {
        let text = app_arguments(&cfg(), "pw", &app(r#"","'"#, r"C:\x.exe", "", "")).unwrap();
        assert!(lines(&text).contains(&r"/app:name:App,program:C:\x.exe"), "{text}");
    }

    #[test]
    fn a_line_break_never_starts_a_new_freerdp_argument() {
        for (name, path, args, dir) in
            [("a\nb", "x", "", ""), ("a", "C:\\x\r.exe", "", ""), ("a", "x", "/y\n/p:evil", ""), ("a", "x", "", "C:\\\nz")]
        {
            assert!(app_arguments(&cfg(), "pw", &app(name, path, args, dir)).is_err(), "{name:?} {path:?} {args:?} {dir:?}");
        }
        assert!(app_arguments(&cfg(), "a\nb", &app("a", "x", "", "")).is_err());
    }

    #[test]
    fn the_window_class_is_made_of_the_name() {
        assert_eq!(window_class("Notepad"), "winapps-manager-notepad");
        assert_eq!(window_class("Windows PowerShell (x86)"), "winapps-manager-windows-powershell-x86");
        assert_eq!(window_class("日本語"), "winapps-manager-app");
        assert_eq!(window_class(""), "winapps-manager-app");
    }

    #[test]
    fn the_end_of_a_window_is_told_in_words() {
        use std::os::unix::process::ExitStatusExt;
        let status = |code: i32| Ok(std::process::ExitStatus::from_raw(code << 8));
        assert_eq!(end_message("A", &status(0), ""), "A closed");
        assert!(end_message("A", &status(12), "").contains("Windows ended the session"));
        assert!(end_message("A", &status(5), "").contains("moved to the window"));
        assert!(end_message("A", &status(131), "").contains("Remote Desktop ended with"));
        assert!(end_message("A", &status(1), "Host key verification failed.").ends_with("(Host key verification failed.)"));
        assert!(!is_failure(&status(0)) && !is_failure(&status(12)) && !is_failure(&status(5)));
        assert!(is_failure(&status(1)) && is_failure(&status(131)));
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-apps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn favourites_and_counts_are_kept_between_runs() {
        let dir = temp_dir("state");
        update_state(&dir, |s| s.favourites.push("a".into())).unwrap();
        update_state(&dir, |s| s.favourites.push("b".into())).unwrap();
        update_usage(&dir, |usage| {
            let u = usage.entry("a".into()).or_default();
            u.count += 1;
            u.last = 42;
        })
        .unwrap();
        let v = view(&dir, &dir);
        assert_eq!(v.favourites, ["a", "b"]);
        assert_eq!(v.usage["a"], Usage { count: 1, last: 42 });
        assert!(v.apps.is_empty() && v.fetched_at == 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_counts_belong_to_one_machine() {
        let dir = temp_dir("per-machine");
        let (one, two) = (dir.join("one"), dir.join("two"));
        update_usage(&one, |usage| {
            usage.insert("a".into(), Usage { count: 2, last: 7 });
        })
        .unwrap();
        assert_eq!(view(&dir, &one).usage["a"], Usage { count: 2, last: 7 });
        assert!(view(&dir, &two).usage.is_empty(), "another machine starts with none");
        // Counts an earlier version kept for all machines in the shared file are not read.
        std::fs::write(dir.join(STATE_FILE), r#"{"favourites":["a"],"usage":{"a":{"count":9,"last":1}}}"#).unwrap();
        let v = view(&dir, &two);
        assert_eq!(v.favourites, ["a"]);
        assert!(v.usage.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_an_empty_one() {
        let dir = temp_dir("damaged");
        std::fs::write(dir.join(STATE_FILE), "not json").unwrap();
        std::fs::write(dir.join(CACHE_FILE), "{").unwrap();
        let v = view(&dir, &dir);
        assert!(v.favourites.is_empty() && v.apps.is_empty() && v.usage.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_saved_list_comes_back_with_its_icons() {
        let dir = temp_dir("cache");
        let mut a = app("Notepad", r"C:\n.exe", "", "");
        a.icon = Some("data:image/png;base64,AAAA".into());
        write_json(&dir.join(CACHE_FILE), &Cache { fetched_at: 99, apps: vec![a.clone()] }).unwrap();
        let v = view(&dir, &dir);
        assert_eq!((v.fetched_at, v.apps), (99, vec![a]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A guest service on a local port that answers `/apps` and `/icon` like the real one.
    fn fake_guest(icons: bool) -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let mut conn = conn.unwrap();
                let mut buf = [0u8; 2048];
                let n = conn.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let (head, body): (&str, Vec<u8>) = if request.starts_with("GET /apps?refresh=1 ") {
                    let list = r#"{"apps":[{"id":"aa11","name":"Notepad","path":"C:\\n.exe","args":"","workdir":"","source":"custom"},{"id":"../x","name":"Evil","path":"C:\\e.exe","args":"","workdir":"","source":"windows"},{"id":"bb22","name":"","path":"C:\\e.exe","args":"","workdir":"","source":"windows"},{"id":"cc33","name":"NoIcon","path":"C:\\c.exe","args":"","workdir":"","source":"store"}]}"#;
                    ("200 OK", list.as_bytes().to_vec())
                } else if request.starts_with("GET /icon?id=aa11 ") && icons {
                    ("200 OK", b"\x89PNG\r\n\x1a\nxyz".to_vec())
                } else if request.starts_with("GET /health ") {
                    ("200 OK", br#"{"status":"ok"}"#.to_vec())
                } else if request.starts_with("GET /icon/file?path=C%3A%5CProgram%20Files%5Capp.exe ") && icons {
                    ("200 OK", b"\x89PNG\r\n\x1a\nfile".to_vec())
                } else {
                    ("404 Not Found", b"{}".to_vec())
                };
                let _ = conn.write_all(format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                let _ = conn.write_all(&body);
            }
        });
        port
    }

    #[test]
    fn the_list_from_windows_keeps_good_apps_and_their_icons() {
        let port = fake_guest(true);
        let apps = fetch_list(&MachineConfig { guest_port: port, ..cfg() }).unwrap();
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Notepad", "NoIcon"], "a bad id and an empty name are dropped");
        assert_eq!(apps[0].icon.as_deref(), Some("data:image/png;base64,iVBORw0KGgp4eXo="));
        assert_eq!(apps[1].icon, None, "an app without an icon is still listed");
        let sources: Vec<_> = apps.iter().map(|a| a.source.as_str()).collect();
        assert_eq!(sources, ["windows", "store"], "only Store apps keep their source; \"custom\" is never from Windows");
    }

    #[test]
    fn a_picture_that_is_not_a_png_is_not_an_icon() {
        assert!(is_png(b"\x89PNG\r\n\x1a\nrest") && !is_png(b"<html>") && !is_png(b""));
    }

    fn input(name: &str, path: &str, args: &str) -> CustomAppInput {
        CustomAppInput { id: None, name: name.into(), path: path.into(), args: args.into(), icon: None }
    }

    #[test]
    fn a_custom_app_is_checked_and_trimmed() {
        let made = custom_app(input("  My Tool ", r"  C:\Tools\tool.exe ", " --fast "), "cabc".into()).unwrap();
        assert_eq!((made.name.as_str(), made.path.as_str(), made.args.as_str()), ("My Tool", r"C:\Tools\tool.exe", "--fast"));
        assert_eq!((made.id.as_str(), made.source.as_str(), made.workdir.as_str()), ("cabc", "custom", ""));
        assert!(custom_app(input("A", r"C:\a.exe", ""), "c".into()).is_ok(), "arguments are optional");
        for (case, bad) in [
            ("no name", input("  ", r"C:\a.exe", "")),
            ("no path", input("A", " ", "")),
            ("line break in the name", input("A\nB", r"C:\a.exe", "")),
            ("line break in the path", input("A", "C:\\a\r.exe", "")),
            ("control character in the arguments", input("A", r"C:\a.exe", "x\0y")),
            ("long name", input(&"n".repeat(MAX_NAME_CHARS + 1), r"C:\a.exe", "")),
            ("long path", input("A", &"p".repeat(MAX_PATH_CHARS + 1), "")),
            ("long arguments", input("A", r"C:\a.exe", &"a".repeat(MAX_ARGS_CHARS + 1))),
        ] {
            assert!(custom_app(bad, "c".into()).is_err(), "{case}");
        }
        assert!(custom_app(input(&"n".repeat(MAX_NAME_CHARS), r"C:\a.exe", ""), "c".into()).is_ok());
    }

    #[test]
    fn only_a_real_picture_address_is_an_icon() {
        for good in [
            "data:image/png;base64,iVBORw0KGgo=",
            "data:image/jpeg;base64,/9j/4AAQ",
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "data:image/webp;base64,AAAA",
            "data:image/gif;base64,R0lG",
        ] {
            assert!(valid_icon(good), "{good}");
        }
        let too_big = format!("data:image/png;base64,{}", "A".repeat(MAX_ICON_BYTES.div_ceil(3) * 4 + 1));
        for bad in [
            "",
            "https://example.com/x.png",
            "javascript:alert(1)",
            "data:text/html;base64,PGI+",
            "data:image/png,rawtext",
            "data:image/png;base64,AA\" onerror=\"x",
            "data:image/png;base64,AA AA",
            "data:image/bmp;base64,AAAA",
            too_big.as_str(),
        ] {
            assert!(!valid_icon(bad), "{bad}");
        }
        let mut with_icon = input("A", r"C:\a.exe", "");
        with_icon.icon = Some("javascript:alert(1)".into());
        assert!(custom_app(with_icon, "c".into()).unwrap_err().contains("picture"));
        let mut ok = input("A", r"C:\a.exe", "");
        ok.icon = Some("data:image/png;base64,AAAA".into());
        assert_eq!(custom_app(ok, "c".into()).unwrap().icon.as_deref(), Some("data:image/png;base64,AAAA"));
    }

    #[test]
    fn custom_apps_are_added_edited_listed_and_removed() {
        let dir = temp_dir("custom");
        write_json(&dir.join(CACHE_FILE), &Cache { fetched_at: 5, apps: vec![app("Notepad", r"C:\n.exe", "", "")] }).unwrap();

        let (name, v) = save_custom(&dir, &dir, input("My Tool", r"C:\Tools\tool.exe", "--fast")).unwrap();
        assert_eq!(name, "My Tool");
        assert_eq!(v.apps.len(), 2);
        assert_eq!(v.apps[0].source, "windows", "the apps from Windows come first");
        let mine = v.apps[1].clone();
        assert!(mine.id.starts_with('c') && mine.id.len() == 13 && valid_id(&mine.id), "{}", mine.id);
        assert_eq!(mine.source, "custom");

        // Editing keeps the id and the favourite star.
        update_state(&dir, |s| s.favourites.push(mine.id.clone())).unwrap();
        update_usage(&dir, |usage| {
            usage.insert(mine.id.clone(), Usage { count: 3, last: 9 });
        })
        .unwrap();
        let mut edit = input("My Tool 2", r"C:\Tools\tool2.exe", "");
        edit.id = Some(mine.id.clone());
        let (_, v) = save_custom(&dir, &dir, edit).unwrap();
        assert_eq!((v.apps.len(), v.apps[1].id.as_str(), v.apps[1].name.as_str()), (2, mine.id.as_str(), "My Tool 2"));
        assert_eq!(v.favourites, vec![mine.id.clone()]);

        // An id that is not there cannot be edited into existence, and a failed save changes nothing.
        let mut ghost = input("Ghost", r"C:\g.exe", "");
        ghost.id = Some("cdeadbeef000".into());
        assert!(save_custom(&dir, &dir, ghost).unwrap_err().contains("gone"));
        assert!(save_custom(&dir, &dir, input("", r"C:\g.exe", "")).is_err());
        assert_eq!(view(&dir, &dir).apps.len(), 2);

        // Removing takes the star and the count too; an app from Windows cannot be removed.
        assert!(remove_custom(&dir, &dir, &v.apps[0].id).unwrap_err().contains("not a custom app"));
        let (name, v) = remove_custom(&dir, &dir, &mine.id).unwrap();
        assert_eq!((name.as_str(), v.apps.len()), ("My Tool 2", 1));
        assert!(v.favourites.is_empty() && v.usage.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_custom_app_is_refused_past_the_limit() {
        let dir = temp_dir("limit");
        let many: Vec<App> = (0..MAX_CUSTOM_APPS).map(|i| App { id: format!("c{i:012}"), ..app("X", r"C:\x.exe", "", "") }).collect();
        write_json(&dir.join(CUSTOM_FILE), &many).unwrap();
        assert!(save_custom(&dir, &dir, input("One more", r"C:\x.exe", "")).unwrap_err().contains("at most"));
        let mut edit = input("Renamed", r"C:\x.exe", "");
        edit.id = Some(many[0].id.clone());
        assert!(save_custom(&dir, &dir, edit).is_ok(), "editing is not adding");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_launched_custom_app_opens_like_any_other() {
        let mut a = app("My Tool", r"C:\Tools\tool.exe", "--fast", "");
        a.source = "custom".into();
        let text = app_arguments(&cfg(), "pw", &a).unwrap();
        assert!(lines(&text).contains(&r"/app:name:My Tool,program:C:\Tools\tool.exe,cmd:--fast"), "{text}");
    }

    #[test]
    fn a_console_program_opens_through_conhost_not_windows_terminal() {
        let text = app_arguments(&cfg(), "pw", &app("Command Prompt", r"C:\WINDOWS\system32\cmd.exe", "", "")).unwrap();
        assert!(
            lines(&text).contains(&r"/app:name:Command Prompt,program:C:\Windows\System32\conhost.exe,cmd:C:\WINDOWS\system32\cmd.exe"),
            "{text}"
        );
        let with_args =
            app_arguments(&cfg(), "pw", &app("PS", r"C:\Windows\System32\WindowsPowerShell\v1.0\PowerShell.exe", "-NoLogo", "")).unwrap();
        assert!(
            lines(&with_args).contains(
                &r"/app:name:PS,program:C:\Windows\System32\conhost.exe,cmd:C:\Windows\System32\WindowsPowerShell\v1.0\PowerShell.exe -NoLogo"
            ),
            "{with_args}"
        );
        // A window program, and a console program whose path needs quotes, are left as they were.
        let plain = app_arguments(&cfg(), "pw", &app("Notepad", r"C:\Windows\notepad.exe", "", "")).unwrap();
        assert!(!plain.contains("conhost"), "{plain}");
        let spaced = app_arguments(&cfg(), "pw", &app("PS7", r"C:\Program Files\PowerShell\7\pwsh.exe", "", "")).unwrap();
        assert!(!spaced.contains("conhost"), "{spaced}");
    }

    #[test]
    fn a_store_app_opens_through_explorer() {
        let store = app("Calculator", r"C:\Windows\explorer.exe", r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "");
        let text = app_arguments(&cfg(), "pw", &store).unwrap();
        assert!(
            lines(&text).contains(
                &r"/app:name:Calculator,program:C:\Windows\explorer.exe,cmd:shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            ),
            "{text}"
        );
    }

    #[test]
    fn pictures_are_told_apart_by_their_first_bytes() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff_image(&[0xff, 0xd8, 0xff, 0xe0, 0]), Some("jpeg"));
        assert_eq!(sniff_image(b"GIF89a.."), Some("gif"));
        assert_eq!(sniff_image(b"GIF87a.."), Some("gif"));
        assert_eq!(sniff_image(b"RIFF\x10\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(sniff_image(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), Some("svg+xml"));
        assert_eq!(sniff_image("\u{feff}  <?xml version='1.0'?>\n<svg/>".as_bytes()), Some("svg+xml"));
        for not in [&b""[..], b"<html><svg>", b"<?xml version='1.0'?><note/>", b"RIFF\0\0\0\0WAVEfmt ", b"MZ\x90\0", b"GIF"] {
            assert_eq!(sniff_image(not), None, "{not:?}");
        }
    }

    #[test]
    fn a_picture_file_becomes_an_icon_address() {
        let dir = temp_dir("icon");
        let png = dir.join("a.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nxyz").unwrap();
        let icon = icon_from_file(&png).unwrap();
        assert_eq!(icon, "data:image/png;base64,iVBORw0KGgp4eXo=");
        assert!(valid_icon(&icon));

        let svg = dir.join("a.svg");
        std::fs::write(&svg, "<svg/>").unwrap();
        assert!(icon_from_file(&svg).unwrap().starts_with("data:image/svg+xml;base64,"));

        let text = dir.join("a.txt");
        std::fs::write(&text, "hello").unwrap();
        assert!(icon_from_file(&text).unwrap_err().contains("not a PNG"));
        let big = dir.join("big.png");
        std::fs::write(&big, [vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10], vec![0; MAX_ICON_BYTES]].concat()).unwrap();
        assert!(icon_from_file(&big).unwrap_err().contains("larger than"));
        assert!(icon_from_file(&dir).unwrap_err().contains("not a file"));
        assert!(icon_from_file(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_goes_into_a_web_address_safely() {
        assert_eq!(percent_encode(r"C:\Program Files\app.exe"), "C%3A%5CProgram%20Files%5Capp.exe");
        assert_eq!(percent_encode("a&b=c#d?e/f%g"), "a%26b%3Dc%23d%3Fe%2Ff%25g");
        assert_eq!(percent_encode("Größe"), "Gr%C3%B6%C3%9Fe");
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn the_icon_of_a_program_in_windows_is_asked_by_path() {
        let port = fake_guest(true);
        let cfg = MachineConfig { guest_port: port, ..cfg() };
        assert_eq!(
            windows_file_icon(&cfg, r"C:\Program Files\app.exe").unwrap().as_deref(),
            Some("data:image/png;base64,iVBORw0KGgpmaWxl")
        );
        let none = windows_file_icon(&cfg, r"C:\other.exe");
        assert_eq!(none, Ok(None), "a file without an icon is not an error");
        let down = MachineConfig { guest_port: TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port(), ..cfg };
        assert!(windows_file_icon(&down, r"C:\x.exe").unwrap_err().contains("running"));
    }

    #[test]
    fn app_scaling_sends_nothing_at_one_hundred_and_the_percentage_otherwise() {
        assert_eq!(scaling_arguments(100), "");
        assert_eq!(scaling_arguments(150), "/scale-desktop:150\n");
        assert_eq!(scaling_arguments(500), "/scale-desktop:500\n");
        // One more FreeRDP argument on its own line, after the others.
        let text = app_arguments(&cfg(), "pw", &app("X", r"C:\x.exe", "", "")).unwrap() + &scaling_arguments(150);
        assert!(text.ends_with("+auto-reconnect\n/scale-desktop:150\n"), "{text}");
    }

    /// A pretend FreeRDP: reads its arguments, says `say` on its error output, and ends with `code`
    /// after `pause` seconds (or stays open for ten seconds when `code` is empty).
    fn pretend_freerdp(dir: &Path, say: &str, code: &str, pause: &str) -> checks::Launcher {
        let program = dir.join("pretend-freerdp");
        let end = if code.is_empty() { "sleep 10".to_string() } else { format!("sleep {pause}\nexit {code}") };
        crate::test_support::write_script(&program, &format!("cat > /dev/null\necho '{say}' >&2\n{end}\n"));
        checks::Launcher { program: program.display().to_string(), args: vec![] }
    }

    #[test]
    fn an_app_that_cannot_connect_says_why_and_one_that_opens_does_not() {
        let dir = temp_dir("open");
        let seen = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let record = |seen: &std::sync::Arc<Mutex<Vec<String>>>| {
            let seen = seen.clone();
            move |m: &str| seen.lock().unwrap().push(m.to_string())
        };

        let failing = pretend_freerdp(&dir, "[1] [2] [ERROR][c] - [f]: Host key verification failed.", "1", "0");
        let err = open_window(&failing, "/v:x\n", "Notepad", Duration::from_secs(8), record(&seen)).unwrap_err();
        assert_eq!(err, "Notepad did not open. Remote Desktop ended with exit status: 1 (Host key verification failed.)");

        let ended_by_windows = pretend_freerdp(&dir, "", "12", "0");
        assert!(open_window(&ended_by_windows, "/v:x\n", "Notepad", Duration::from_secs(8), record(&seen)).is_ok());

        let open = pretend_freerdp(&dir, "", "", "");
        assert!(
            open_window(&open, "/v:x\n", "Notepad", Duration::from_millis(500), record(&seen)).is_ok(),
            "a window that stays open is a success"
        );

        assert!(open_window(
            &checks::Launcher { program: "/nonexistent/xfreerdp".into(), args: vec![] },
            "",
            "X",
            Duration::from_secs(1),
            |_| {}
        )
        .unwrap_err()
        .contains("Could not start FreeRDP"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
