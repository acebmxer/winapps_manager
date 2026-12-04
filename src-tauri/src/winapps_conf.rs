//! Reads and writes WinApps' own config file, `~/.config/winapps/winapps.conf`,
//! so the command-line WinApps keeps working next to this app.
//!
//! WinApps loads that file as a shell script (`KEY="value"` lines), and the
//! user edits it by hand and keeps comments in it. So the file is never
//! regenerated: a change replaces the one line it is about and leaves every
//! other byte (comments, other keys, order) as it was.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::machine::{self, MachineConfig};
use crate::settings::write_private;

/// The key that holds the Windows password. It is never sent to the window.
const PASSWORD_KEY: &str = "RDP_PASS";

/// Where the file lives: `$XDG_CONFIG_HOME/winapps/winapps.conf`, else
/// `~/.config/winapps/winapps.conf` (what WinApps itself reads).
pub fn conf_path() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(dir) => dir,
        None => PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty())?).join(".config"),
    };
    Some(base.join("winapps").join("winapps.conf"))
}

/// One `KEY=value` line: the key and where its raw value starts.
struct Assignment {
    key: String,
    value_start: usize,
}

fn is_key(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Every assignment in the file, in order. Comments and blank lines are not.
fn assignments(text: &str) -> Vec<Assignment> {
    let mut found = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let trimmed = raw.trim_start();
        let body = trimmed.strip_prefix("export ").map(str::trim_start).unwrap_or(trimmed);
        if let Some((key, _)) = body.split_once('=') {
            if is_key(key) {
                let value_start = offset + (raw.len() - body.len()) + key.len() + 1;
                found.push(Assignment { key: key.to_string(), value_start });
            }
        }
        offset += raw.len();
    }
    found
}

/// The value written after `=`, the way the shell reads it: double quotes
/// (with `\"`, `\\`, `\$` and `` \` `` escapes), single quotes, or bare up to
/// the first space. A `# comment` after the value is not part of it.
fn parse_value(raw: &str) -> String {
    let raw = raw.trim_end_matches(['\n', '\r']);
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => out.push(chars.next().unwrap_or('\\')),
                        c => out.push(c),
                    }
                }
            }
            '\'' => {
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    out.push(c);
                }
            }
            '\\' => out.push(chars.next().unwrap_or('\\')),
            c if c.is_whitespace() || c == '#' => break,
            c => out.push(c),
        }
    }
    out
}

/// The effective value of `key`: the last assignment wins, as in the shell.
pub fn get(text: &str, key: &str) -> Option<String> {
    let last = assignments(text).into_iter().rfind(|a| a.key == key)?;
    let line_end = text[last.value_start..].find('\n').map_or(text.len(), |i| last.value_start + i);
    Some(parse_value(&text[last.value_start..line_end]))
}

/// `value` as a double-quoted shell string.
fn quote(value: &str) -> Result<String, String> {
    if value.contains(['\n', '\r', '\0']) {
        return Err("A winapps.conf value cannot contain a line break".to_string());
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Ok(out)
}

/// `text` with each `(key, value)` set: the last existing line for the key is
/// rewritten in place (a trailing comment on it is kept), a key not in the
/// file is added at the end. Nothing else changes.
pub fn apply(text: &str, updates: &[(&str, String)]) -> Result<String, String> {
    let mut text = text.to_string();
    for (key, value) in updates {
        if !is_key(key) {
            return Err(format!("Not a winapps.conf key: {key}"));
        }
        let quoted = quote(value)?;
        match assignments(&text).into_iter().rfind(|a| a.key == *key) {
            Some(a) => {
                let line_end = text[a.value_start..].find('\n').map_or(text.len(), |i| a.value_start + i);
                let old = &text[a.value_start..line_end];
                let comment = trailing_comment(old);
                text.replace_range(a.value_start..line_end, &format!("{quoted}{comment}"));
            }
            None => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&format!("{key}={quoted}\n"));
            }
        }
    }
    Ok(text)
}

/// The ` # comment` at the end of a value (with the space before it), or "".
fn trailing_comment(raw: &str) -> &str {
    let (mut in_double, mut in_single, mut escaped) = (false, false, false);
    let mut prev_space = true;
    for (i, c) in raw.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && !in_single {
            escaped = true;
        } else if c == '"' && !in_single {
            in_double = !in_double;
        } else if c == '\'' && !in_double {
            in_single = !in_single;
        } else if c == '#' && !in_double && !in_single && prev_space && i > 0 {
            let start = raw[..i].trim_end().len();
            return raw[start..].trim_end_matches('\r');
        }
        prev_space = c.is_whitespace();
    }
    ""
}

/// What this app keeps in step with the machine, as `(key, value)`. With the
/// password in the keyring, the file runs this program to get it and holds no
/// clear-text password; otherwise the password line is not touched.
fn machine_entries(cfg: &MachineConfig, program: &std::path::Path) -> Vec<(&'static str, String)> {
    let mut entries = vec![
        ("RDP_USER", cfg.username.clone()),
        ("RDP_IP", "127.0.0.1".to_string()),
        ("RDP_PORT", cfg.rdp_port.to_string()),
        ("WAFLAVOR", cfg.engine.program().to_string()),
    ];
    if cfg.keyring {
        entries.push(("RDP_ASKPASS", crate::secret::askpass_command(program, &cfg.keyring_account())));
        entries.push((PASSWORD_KEY, String::new()));
    }
    entries
}

#[derive(Debug, Serialize)]
pub struct WinappsConf {
    /// Where the file is (or would be).
    path: String,
    exists: bool,
    /// The values worth showing, never the password.
    values: BTreeMap<String, String>,
    has_password: bool,
}

const SHOWN: [&str; 7] = ["RDP_USER", "RDP_IP", "RDP_PORT", "WAFLAVOR", "RDP_SCALE", "RDP_FLAGS", "FREERDP_COMMAND"];

fn describe(path: &std::path::Path, text: Option<&str>) -> WinappsConf {
    let mut values = BTreeMap::new();
    let mut has_password = false;
    if let Some(text) = text {
        for key in SHOWN {
            if let Some(v) = get(text, key).filter(|v| !v.is_empty()) {
                values.insert(key.to_string(), v);
            }
        }
        has_password = get(text, PASSWORD_KEY).is_some_and(|v| !v.is_empty());
    }
    WinappsConf { path: path.display().to_string(), exists: text.is_some(), values, has_password }
}

fn read_conf(path: &std::path::Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read {}: {e}", path.display())),
    }
}

#[tauri::command]
pub fn get_winapps_conf() -> Result<WinappsConf, String> {
    let path = conf_path().ok_or("Cannot find your home folder")?;
    let text = read_conf(&path)?;
    Ok(describe(&path, text.as_deref()))
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Change {
    key: String,
    /// `None` when the file has no such line yet.
    from: Option<String>,
    to: String,
}

fn changes(text: &str, entries: &[(&'static str, String)]) -> Vec<Change> {
    entries
        .iter()
        .filter_map(|(key, to)| {
            let from = get(text, key);
            // The change list is shown in the window: it never prints a password.
            let hide = |v: String| if *key == PASSWORD_KEY && !v.is_empty() { "(hidden)".to_string() } else { v };
            (from.as_deref() != Some(to.as_str())).then(|| Change { key: key.to_string(), from: from.map(hide), to: to.clone() })
        })
        .collect()
}

/// What `sync_winapps_conf` would change for the machine `machine`.
#[tauri::command]
pub fn preview_winapps_sync(app: tauri::AppHandle, machine: String) -> Result<Vec<Change>, String> {
    let cfg = machine::load(&app, &machine)?.ok_or("There is no Windows machine yet")?;
    let path = conf_path().ok_or("Cannot find your home folder")?;
    let text = read_conf(&path)?.unwrap_or_default();
    Ok(changes(&text, &machine_entries(&cfg, &crate::secret::own_program())))
}

/// Points winapps.conf at the machine `machine`: its user name, address, port
/// and back end (WinApps reads one machine from the file). The first time it
/// changes an existing file, the original is copied to `winapps.conf.wam-backup`
/// (kept, never overwritten) so the change can be undone. The file stays
/// readable by its owner only. A machine whose password is not in the keyring
/// gets its password written to the file as `RDP_PASS`, as WinApps needs it.
#[tauri::command]
pub fn sync_winapps_conf(app: tauri::AppHandle, machine: String) -> Result<Vec<Change>, String> {
    let cfg = machine::load(&app, &machine)?.ok_or("There is no Windows machine yet")?;
    let done = sync(&cfg, &crate::secret::own_program())?;
    if !cfg.keyring {
        if let Some(password) = crate::secret::file_lookup(&machine::machine_dir(&app, &cfg.id)?) {
            set_password(&password)?;
        }
    }
    Ok(done)
}

/// `sync_winapps_conf` for a given machine and program path.
pub fn sync(cfg: &MachineConfig, program: &std::path::Path) -> Result<Vec<Change>, String> {
    let path = conf_path().ok_or("Cannot find your home folder")?;
    sync_file(&path, cfg, program)
}

/// The `RDP_PASS` in winapps.conf, for a machine whose password is not in the keyring.
pub fn password() -> Result<String, String> {
    let path = conf_path().ok_or("Cannot find your home folder")?;
    read_conf(&path)?
        .and_then(|t| get(&t, PASSWORD_KEY))
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "No Windows password is saved in winapps.conf".to_string())
}

/// Writes the Windows password into winapps.conf as `RDP_PASS` (for a computer
/// without a keyring). The file stays readable by its owner only.
pub fn set_password(password: &str) -> Result<(), String> {
    let path = conf_path().ok_or("Cannot find your home folder")?;
    set_password_in(&path, password)
}

fn set_password_in(path: &std::path::Path, password: &str) -> Result<(), String> {
    let text = read_conf(path)?.unwrap_or_default();
    write_private(path, &apply(&text, &[(PASSWORD_KEY, password.to_string())])?)
}

fn sync_file(path: &std::path::Path, cfg: &MachineConfig, program: &std::path::Path) -> Result<Vec<Change>, String> {
    let existing = read_conf(path)?;
    let entries = machine_entries(cfg, program);
    let done = changes(existing.as_deref().unwrap_or(""), &entries);
    if done.is_empty() {
        return Ok(done);
    }
    let dir = path.parent().ok_or("Bad winapps.conf path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    if let Some(text) = &existing {
        let backup = path.with_file_name("winapps.conf.wam-backup");
        if !backup.exists() {
            write_private(&backup, text)?;
        }
    }
    let updated = apply(existing.as_deref().unwrap_or(""), &entries)?;
    write_private(path, &updated)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# my notes\nRDP_USER=\"MyWindowsUser\"\n\n# RDP_PORT=\"1111\"\nRDP_PORT=\"3389\" # host port\nWAFLAVOR='docker'\nRDP_FLAGS=\"/cert:tofu /sound +home-drive\"\nDEBUG=true\nexport RDP_SCALE=100\n";

    #[test]
    fn reads_quoted_bare_and_commented_values() {
        assert_eq!(get(SAMPLE, "RDP_USER").as_deref(), Some("MyWindowsUser"));
        assert_eq!(get(SAMPLE, "RDP_PORT").as_deref(), Some("3389"));
        assert_eq!(get(SAMPLE, "WAFLAVOR").as_deref(), Some("docker"));
        assert_eq!(get(SAMPLE, "RDP_FLAGS").as_deref(), Some("/cert:tofu /sound +home-drive"));
        assert_eq!(get(SAMPLE, "DEBUG").as_deref(), Some("true"));
        assert_eq!(get(SAMPLE, "RDP_SCALE").as_deref(), Some("100"));
        assert_eq!(get(SAMPLE, "MISSING"), None);
    }

    #[test]
    fn the_last_assignment_wins() {
        assert_eq!(get("A=1\nA=2\n", "A").as_deref(), Some("2"));
    }

    #[test]
    fn escapes_are_read_back() {
        assert_eq!(get("P=\"a\\\"b\\\\c\\$d\\`e\"\n", "P").as_deref(), Some("a\"b\\c$d`e"));
        assert_eq!(get("P=\"has # inside\"\n", "P").as_deref(), Some("has # inside"));
    }

    #[test]
    fn a_value_with_no_trailing_newline_is_read() {
        assert_eq!(get("A=\"x\"", "A").as_deref(), Some("x"));
    }

    #[test]
    fn apply_changes_only_the_named_line() {
        let out = apply(SAMPLE, &[("WAFLAVOR", "podman".into())]).unwrap();
        assert_eq!(out, SAMPLE.replace("WAFLAVOR='docker'", "WAFLAVOR=\"podman\""));
    }

    #[test]
    fn apply_keeps_a_trailing_comment_and_skips_commented_keys() {
        let out = apply(SAMPLE, &[("RDP_PORT", "47400".into())]).unwrap();
        assert!(out.contains("# RDP_PORT=\"1111\"\n"));
        assert!(out.contains("RDP_PORT=\"47400\" # host port\n"));
        assert_eq!(get(&out, "RDP_PORT").as_deref(), Some("47400"));
    }

    #[test]
    fn apply_adds_missing_keys_at_the_end() {
        let out = apply("A=\"1\"", &[("B", "2".into())]).unwrap();
        assert_eq!(out, "A=\"1\"\nB=\"2\"\n");
        assert_eq!(apply("", &[("B", "2".into())]).unwrap(), "B=\"2\"\n");
    }

    #[test]
    fn apply_quotes_what_the_shell_would_expand() {
        let out = apply("", &[("P", "a\"b$c`d\\e f".into())]).unwrap();
        assert_eq!(out, "P=\"a\\\"b\\$c\\`d\\\\e f\"\n");
        assert_eq!(get(&out, "P").as_deref(), Some("a\"b$c`d\\e f"));
    }

    #[test]
    fn apply_refuses_line_breaks_and_bad_keys() {
        assert!(apply("", &[("P", "a\nb".into())]).is_err());
        assert!(apply("", &[("P Q", "x".into())]).is_err());
        assert!(apply("", &[("1P", "x".into())]).is_err());
    }

    #[test]
    fn applying_the_same_values_twice_changes_nothing() {
        let once = apply(SAMPLE, &[("RDP_USER", "me".into()), ("RDP_IP", "127.0.0.1".into())]).unwrap();
        let twice = apply(&once, &[("RDP_USER", "me".into()), ("RDP_IP", "127.0.0.1".into())]).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn changes_lists_only_what_differs() {
        let entries = vec![("RDP_USER", "MyWindowsUser".to_string()), ("RDP_PORT", "47400".to_string()), ("NEW", "x".to_string())];
        let list = changes(SAMPLE, &entries);
        assert_eq!(
            list,
            vec![
                Change { key: "RDP_PORT".into(), from: Some("3389".into()), to: "47400".into() },
                Change { key: "NEW".into(), from: None, to: "x".into() },
            ]
        );
    }

    #[test]
    fn the_password_is_never_described() {
        let text = "RDP_USER=\"u\"\nRDP_PASS=\"secret\"\n";
        let d = describe(std::path::Path::new("/x/winapps.conf"), Some(text));
        assert!(d.has_password);
        assert!(!serde_json::to_string(&d).unwrap().contains("secret"));
        assert_eq!(d.values.get("RDP_USER").map(String::as_str), Some("u"));
    }

    #[test]
    fn a_missing_file_is_described_as_missing() {
        let d = describe(std::path::Path::new("/x/winapps.conf"), None);
        assert!(!d.exists && !d.has_password && d.values.is_empty());
    }

    #[test]
    fn machine_entries_name_the_back_end_the_machine_uses() {
        let cfg = MachineConfig {
            username: "me".into(),
            rdp_port: 47400,
            keyring: false,
            ..MachineConfig::default_for("/home/me/.local/share/winapps-manager")
        };
        let e = machine_entries(&cfg, std::path::Path::new("/usr/bin/winapps-manager"));
        assert!(e.contains(&("WAFLAVOR", "podman".to_string())));
        let docker = machine_entries(&MachineConfig { engine: crate::engine::EngineKind::Docker, ..cfg }, std::path::Path::new("/x"));
        assert!(docker.contains(&("WAFLAVOR", "docker".to_string())));
        assert!(e.contains(&("RDP_PORT", "47400".to_string())));
        assert!(e.contains(&("RDP_IP", "127.0.0.1".to_string())));
    }

    #[test]
    fn the_password_is_written_as_a_quoted_private_line() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wam-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("winapps.conf");
        std::fs::write(&file, "# mine\nRDP_PASS=\"old\"\nDEBUG=true\n").unwrap();
        set_password_in(&file, "p@ss \"w$rd").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, "# mine\nRDP_PASS=\"p@ss \\\"w\\$rd\"\nDEBUG=true\n");
        assert_eq!(get(&text, "RDP_PASS").as_deref(), Some("p@ss \"w$rd"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn with_the_keyring_the_file_runs_askpass_and_loses_the_clear_text_password() {
        let cfg = MachineConfig { keyring: true, ..MachineConfig::default_for("/x") };
        let e = machine_entries(&cfg, std::path::Path::new("/usr/bin/winapps-manager"));
        assert!(e.iter().any(|(k, v)| *k == "RDP_ASKPASS" && v.starts_with("'/usr/bin/winapps-manager' --askpass '")));
        assert!(e.contains(&(PASSWORD_KEY, String::new())));
        let plain = machine_entries(&MachineConfig { keyring: false, ..cfg }, std::path::Path::new("/x"));
        assert!(plain.iter().all(|(k, _)| *k != "RDP_ASKPASS" && *k != PASSWORD_KEY));
    }

    #[test]
    fn each_machine_has_its_own_keyring_entry_in_the_file() {
        let first = MachineConfig { keyring: true, username: "nick".into(), ..MachineConfig::default_for("/x") };
        let other = MachineConfig { id: "m1a2b3c".into(), container: crate::machine::container_name("m1a2b3c"), ..first.clone() };
        let ask = |c: &MachineConfig| {
            machine_entries(c, std::path::Path::new("/bin/x")).into_iter().find(|(k, _)| *k == "RDP_ASKPASS").unwrap().1
        };
        assert_eq!(ask(&first), "'/bin/x' --askpass 'nick'");
        assert_eq!(ask(&other), "'/bin/x' --askpass 'nick@m1a2b3c'");
    }

    #[test]
    fn the_change_list_never_shows_the_old_password() {
        let list = changes("RDP_PASS=\"hunter2\"\n", &[(PASSWORD_KEY, String::new())]);
        assert_eq!(list, vec![Change { key: PASSWORD_KEY.into(), from: Some("(hidden)".into()), to: String::new() }]);
        assert!(!serde_json::to_string(&list).unwrap().contains("hunter2"));
    }

    #[test]
    fn syncing_a_file_keeps_a_backup_once_and_stays_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wam-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("winapps.conf");
        std::fs::write(&file, SAMPLE).unwrap();
        let cfg = MachineConfig { username: "me".into(), rdp_port: 47400, ..MachineConfig::default_for("/x") };
        let program = std::path::Path::new("/usr/bin/winapps-manager");
        let done = sync_file(&file, &cfg, program).unwrap();
        assert_eq!(done.len(), 4);
        let backup = dir.join("winapps.conf.wam-backup");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), SAMPLE);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# my notes") && text.contains("RDP_PORT=\"47400\" # host port") && text.contains("WAFLAVOR=\"podman\""));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        // Nothing left to change: no write, and the backup still holds the original.
        assert!(sync_file(&file, &cfg, program).unwrap().is_empty());
        let again = MachineConfig { rdp_port: 47500, ..cfg };
        sync_file(&file, &again, program).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), SAMPLE);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
