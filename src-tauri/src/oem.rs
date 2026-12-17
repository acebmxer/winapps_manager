//! The OEM folder: files that Windows runs at the end of its own setup.
//!
//! The container mounts `<install folder>/oem` at `/oem`; the Windows image
//! copies it to `C:\OEM` and runs `install.bat`. This app puts four files
//! there: the two scripts (`oem/` in the source tree), the guest service
//! program, and the token that only this app and the guest service know.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::settings::write_private;

const INSTALL_BAT: &str = include_str!("../oem/install.bat");
const SETUP_PS1: &str = include_str!("../oem/setup.ps1");

/// The guest service program, as the app bundles it.
pub const GUEST_EXE: &str = "guest/guest-service.exe";

const TOKEN_FILE: &str = "token.txt";

/// A new random token: 32 bytes from the system, as 64 hex characters.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("Could not get random bytes: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Windows batch and PowerShell files want CRLF line ends.
fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Fills `<install_dir>/oem`: scripts, guest service program, token.
pub fn write(install_dir: &Path, guest_exe: &Path, token: &str) -> Result<(), String> {
    if token.len() < 32 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("The guest token is not valid".to_string());
    }
    let dir = install_dir.join("oem");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    std::fs::copy(guest_exe, dir.join("guest-service.exe"))
        .map_err(|e| format!("Could not copy the guest service ({}): {e}", guest_exe.display()))?;
    std::fs::write(dir.join("install.bat"), crlf(INSTALL_BAT)).map_err(|e| format!("Could not write install.bat: {e}"))?;
    std::fs::write(dir.join("setup.ps1"), crlf(SETUP_PS1)).map_err(|e| format!("Could not write setup.ps1: {e}"))?;
    write_private(&dir.join(TOKEN_FILE), token)
}

/// Removes the token copy once Windows has its own (after a finished install).
pub fn remove_token(install_dir: &Path) {
    let _ = std::fs::remove_file(install_dir.join("oem").join(TOKEN_FILE));
}

/// Where the bundled guest service program is.
pub fn guest_exe_path(resource_dir: &Path) -> PathBuf {
    resource_dir.join(GUEST_EXE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-oem-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tokens_are_long_hex_and_differ() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn crlf_is_added_once() {
        assert_eq!(crlf("a\nb\n"), "a\r\nb\r\n");
        assert_eq!(crlf("a\r\nb"), "a\r\nb");
    }

    #[test]
    fn the_folder_gets_scripts_program_and_token() {
        let dir = temp("write");
        let exe = dir.join("guest.exe");
        std::fs::write(&exe, b"MZ fake").unwrap();
        let token = new_token().unwrap();
        write(&dir, &exe, &token).unwrap();
        let oem = dir.join("oem");
        assert_eq!(std::fs::read(oem.join("guest-service.exe")).unwrap(), b"MZ fake");
        assert_eq!(std::fs::read_to_string(oem.join("token.txt")).unwrap(), token);
        assert_eq!(std::fs::metadata(oem.join("token.txt")).unwrap().permissions().mode() & 0o777, 0o600);
        let bat = std::fs::read_to_string(oem.join("install.bat")).unwrap();
        assert!(bat.contains("setup.ps1") && bat.contains("\r\n") && !bat.replace("\r\n", "").contains('\n'));
        let ps1 = std::fs::read_to_string(oem.join("setup.ps1")).unwrap();
        assert!(ps1.contains("guest-service.exe") && ps1.contains("token.txt") && ps1.contains("7148"));
        remove_token(&dir);
        assert!(!oem.join("token.txt").exists());
        assert!(oem.join("setup.ps1").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bad_token_or_missing_program_is_refused() {
        let dir = temp("bad");
        let exe = dir.join("guest.exe");
        std::fs::write(&exe, b"x").unwrap();
        assert!(write(&dir, &exe, "short").is_err());
        assert!(write(&dir, &exe, &"z".repeat(64)).is_err());
        assert!(write(&dir, &dir.join("missing.exe"), &new_token().unwrap()).unwrap_err().contains("guest service"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
