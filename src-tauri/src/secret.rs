//! The Windows password, kept in the desktop's keyring (KWallet, GNOME
//! Keyring, or anything else that speaks the Secret Service) through the
//! `secret-tool` program. The password goes to it on standard input, never on
//! a command line.
//!
//! winapps.conf then holds no password: it names a command, `winapps-manager
//! --askpass`, that FreeRDP runs to get it (`RDP_ASKPASS`). That command is this
//! same program with a flag, so nothing else has to be installed to read it.
//!
//! A computer without a keyring keeps the password of each machine in a file
//! that only the person can read, in the machine's own folder (`file_store`).

use std::io::Write;
use std::process::{Command, Stdio};

const TOOL: &str = "secret-tool";
const APPLICATION: &str = "winapps-manager";

const LABEL: &str = "WinApps-Manager Windows password";

fn attributes(user: &str) -> [String; 4] {
    ["application".into(), APPLICATION.into(), "account".into(), user.into()]
}

fn missing_tool(tool: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        format!("{tool} is not installed")
    } else {
        format!("Could not run {tool}: {e}")
    }
}

/// Whether the keyring can be used: `secret-tool` runs and a service answers.
/// Looking up something that does not exist exits 1 with nothing on stderr when
/// the service works; a missing or locked service prints an error.
fn available_with(tool: &str) -> Result<(), String> {
    let out = Command::new(tool)
        .args(["lookup", "application", APPLICATION, "account", "availability-probe"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| missing_tool(tool, &e))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.trim().is_empty() {
        Ok(())
    } else {
        Err(format!("The keyring did not answer: {}", stderr.trim()))
    }
}

/// Saves the password for `user`, replacing an earlier one.
fn store_with(tool: &str, user: &str, password: &str) -> Result<(), String> {
    let mut args = vec!["store".to_string(), "--label".into(), LABEL.into()];
    args.extend(attributes(user));
    let mut child = Command::new(tool)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| missing_tool(tool, &e))?;
    child
        .stdin
        .take()
        .ok_or("No input for the keyring program")?
        .write_all(password.as_bytes())
        .map_err(|e| format!("Could not give the password to {tool}: {e}"))?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("The keyring refused the password: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn lookup_with(tool: &str, user: &str) -> Result<String, String> {
    let mut args = vec!["lookup".to_string()];
    args.extend(attributes(user));
    let out = Command::new(tool).args(&args).stdin(Stdio::null()).output().map_err(|e| missing_tool(tool, &e))?;
    if out.status.success() && !out.stdout.is_empty() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err("No password is saved in the keyring".to_string())
    }
}

fn forget_with(tool: &str, user: &str) -> Result<(), String> {
    let mut args = vec!["clear".to_string()];
    args.extend(attributes(user));
    Command::new(tool).args(&args).stdin(Stdio::null()).output().map(|_| ()).map_err(|e| missing_tool(tool, &e))
}

pub fn available() -> Result<(), String> {
    available_with(TOOL)
}

pub fn store(user: &str, password: &str) -> Result<(), String> {
    store_with(TOOL, user, password)
}

pub fn lookup(user: &str) -> Result<String, String> {
    lookup_with(TOOL, user)
}

/// Removes the saved password for `user` (nothing to remove is fine).
pub fn forget(user: &str) -> Result<(), String> {
    forget_with(TOOL, user)
}

/// What goes after `RDP_ASKPASS=` so FreeRDP can fetch the password: this
/// program with `--askpass` and the keyring entry's name (`account`). The path
/// is quoted for the shell that WinApps runs it in.
pub fn askpass_command(program: &std::path::Path, account: &str) -> String {
    format!("{} --askpass {}", shell_quote(&program.display().to_string()), shell_quote(account))
}

const PASSWORD_FILE: &str = "password";

/// Keeps the password in a file in `dir` that only the person can read, for a
/// computer with no keyring.
pub fn file_store(dir: &std::path::Path, password: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    crate::settings::write_private(&dir.join(PASSWORD_FILE), password)
}

/// The password kept by `file_store` in `dir`, if there is one.
pub fn file_lookup(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(dir.join(PASSWORD_FILE)).ok().filter(|p| !p.is_empty())
}

/// The program FreeRDP should run: the AppImage when running from one (its
/// path stays valid, the unpacked copy does not), else this executable.
pub fn own_program() -> std::path::PathBuf {
    std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| "winapps-manager".into())
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `winapps-manager --askpass <user>`: prints the password and nothing else.
/// FreeRDP also passes its prompt as an argument; it is ignored.
pub fn run_askpass(args: &[String]) -> i32 {
    let Some(user) = args.first() else {
        eprintln!("usage: winapps-manager --askpass <account>");
        return 2;
    };
    match lookup(user) {
        Ok(password) => {
            print!("{password}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_askpass_command_is_quoted_for_the_shell() {
        assert_eq!(askpass_command(Path::new("/opt/Win Apps/winapps-manager"), "nick"), "'/opt/Win Apps/winapps-manager' --askpass 'nick'");
        assert_eq!(askpass_command(Path::new("/bin/x"), "o'brien"), r"'/bin/x' --askpass 'o'\''brien'");
    }

    #[test]
    fn a_password_kept_in_a_file_is_private_and_comes_back_exactly() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wam-secret-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(file_lookup(&dir), None);
        file_store(&dir, "p@ss w\"ord$1 \u{e9}").unwrap();
        assert_eq!(file_lookup(&dir).as_deref(), Some("p@ss w\"ord$1 \u{e9}"));
        assert_eq!(std::fs::metadata(dir.join(PASSWORD_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        file_store(&dir, "again").unwrap();
        assert_eq!(file_lookup(&dir).as_deref(), Some("again"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn askpass_needs_a_user() {
        assert_eq!(run_askpass(&[]), 2);
    }

    /// A stand-in `secret-tool`: logs its arguments, keeps what it is given on
    /// standard input as the "stored" password and prints it back on `lookup`.
    fn fake_tool(name: &str, stderr_on_lookup: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wam-secret-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = format!(
            "echo \"$*\" >> {d}/calls\ncase \"$1\" in\nstore) cat > {d}/secret ;;\nlookup) if [ -n '{e}' ]; then echo '{e}' >&2; exit 1; fi; [ -f {d}/secret ] && cat {d}/secret || exit 1 ;;\nclear) rm -f {d}/secret ;;\nesac\n",
            d = dir.display(),
            e = stderr_on_lookup
        );
        let tool = dir.join("secret-tool");
        crate::test_support::write_script(&tool, &script);
        (dir, tool)
    }

    #[test]
    fn the_password_goes_in_by_stdin_and_comes_back_exactly() {
        let (dir, tool) = fake_tool("roundtrip", "");
        let tool = tool.to_str().unwrap();
        let password = "p@ss w\"ord$1 \u{e9}";
        store_with(tool, "nick", password).unwrap();
        assert_eq!(lookup_with(tool, "nick").unwrap(), password);
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        assert!(!calls.contains("p@ss"), "the password must not be an argument: {calls}");
        assert!(calls.contains("store --label WinApps-Manager Windows password application winapps-manager account nick"));
        forget_with(tool, "nick").unwrap();
        assert!(lookup_with(tool, "nick").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_tool_or_service_is_reported() {
        assert_eq!(available_with("/nonexistent/secret-tool"), Err("/nonexistent/secret-tool is not installed".to_string()));
        assert_eq!(store_with("/nonexistent/secret-tool", "u", "p"), Err("/nonexistent/secret-tool is not installed".to_string()));
        let (dir, tool) = fake_tool("down", "Cannot autolaunch D-Bus");
        assert!(available_with(tool.to_str().unwrap()).unwrap_err().contains("Cannot autolaunch"));
        std::fs::remove_dir_all(&dir).unwrap();
        let (dir, tool) = fake_tool("up", "");
        assert_eq!(available_with(tool.to_str().unwrap()), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
