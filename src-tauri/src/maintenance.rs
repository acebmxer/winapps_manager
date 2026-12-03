//! Taking the Windows machine away: what is deleted when the person removes it.

use std::path::Path;

use crate::podman::Podman;

/// The folders in the install folder that this app made and mounts into the
/// container: the Windows disk, and the files Windows setup runs.
const OWN_FOLDERS: [&str; 2] = ["storage", "oem"];

/// Deletes the Windows disk and the setup files in `install_dir`, and the
/// folder itself when nothing else is left in it. Only these two folders are
/// touched, never anything else in the install folder, and never through a
/// link. The folder shared with Windows is not inside the install folder
/// unless the person chose it so, and is never deleted.
pub fn delete_data(install_dir: &Path) -> Result<(), String> {
    check_folder(install_dir)?;
    for name in OWN_FOLDERS {
        let dir = install_dir.join(name);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a link, so it was not deleted. Delete what it points to yourself if you want it gone.",
                    dir.display()
                ));
            }
            Ok(meta) if !meta.is_dir() => return Err(format!("{} is not a folder, so it was not deleted", dir.display())),
            Ok(_) => remove_tree(&dir)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not look at {}: {e}", dir.display())),
        }
    }
    // Only succeeds when it is empty: anything else in there is the person's.
    let _ = std::fs::remove_dir(install_dir);
    Ok(())
}

/// A folder that is safe to take a machine's files from: an absolute path with
/// at least two parts (not `/`, not `/home`), that is not the home folder itself.
fn check_folder(dir: &Path) -> Result<(), String> {
    let parts = dir.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if !dir.is_absolute()
        || parts < 2
        || home.as_deref() == Some(dir)
        || dir.components().any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("{} does not look like the machine's install folder, so nothing was deleted", dir.display()));
    }
    Ok(())
}

/// Deletes `dir` and everything in it. The Windows disk is written by the
/// container, and Podman can map some of its files to another user, which the
/// person's own account cannot delete; then Podman does it, as that same user.
fn remove_tree(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(first) => {
            let target = dir.display().to_string();
            let out = Podman::new()
                .run(&["unshare", "rm", "-rf", "--", &target], None)
                .map_err(|_| format!("Could not delete {target}: {first}"))?;
            if out.status.success() && !dir.exists() {
                Ok(())
            } else {
                Err(format!("Could not delete {}: {first}", dir.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wam-maint-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_disk_and_setup_files_go_and_the_empty_folder_with_them() {
        let dir = temp("all");
        let install = dir.join("winapps");
        std::fs::create_dir_all(install.join("storage/sub")).unwrap();
        std::fs::write(install.join("storage/data.img"), "disk").unwrap();
        std::fs::create_dir_all(install.join("oem")).unwrap();
        std::fs::write(install.join("oem/token.txt"), "t").unwrap();
        delete_data(&install).unwrap();
        assert!(!install.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn anything_else_in_the_install_folder_is_left_alone() {
        let dir = temp("else");
        let install = dir.join("winapps");
        std::fs::create_dir_all(install.join("storage")).unwrap();
        std::fs::create_dir_all(install.join("photos")).unwrap();
        std::fs::write(install.join("photos/a.jpg"), "mine").unwrap();
        std::fs::write(install.join("notes.txt"), "mine").unwrap();
        delete_data(&install).unwrap();
        assert!(!install.join("storage").exists());
        assert_eq!(std::fs::read_to_string(install.join("photos/a.jpg")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(install.join("notes.txt")).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_there_is_fine() {
        let dir = temp("none");
        delete_data(&dir.join("never-made")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_is_never_followed() {
        let dir = temp("link");
        let install = dir.join("winapps");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(&elsewhere, install.join("storage")).unwrap();
        assert!(delete_data(&install).unwrap_err().contains("is a link"));
        assert_eq!(std::fs::read_to_string(elsewhere.join("keep.txt")).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_that_cannot_be_an_install_folder_are_refused() {
        for bad in ["/", "/home", "relative/dir", "/home/../etc/x"] {
            assert!(delete_data(Path::new(bad)).unwrap_err().contains("does not look like"), "{bad}");
        }
        if let Some(home) = std::env::var_os("HOME") {
            assert!(delete_data(Path::new(&home)).unwrap_err().contains("does not look like"));
        }
    }
}
