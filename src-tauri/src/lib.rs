mod accent;
mod applog;
mod apps;
mod autostart;
mod change;
mod checks;
mod engine;
mod guest;
mod guest_update;
mod install;
mod live;
mod machine;
mod maintenance;
mod oem;
mod rdp_args;
mod secret;
mod settings;
mod update;
mod usb;
mod winapps_conf;
mod window_state;

use tauri::Manager;

/// `winapps-manager --askpass <user>`: see `secret.rs`.
pub fn askpass(args: &[String]) -> i32 {
    secret::run_askpass(args)
}

pub fn run() {
    // On Wayland, KDE finds the window's icon by matching its application ID to
    // a .desktop file name. GTK uses the program name as the ID, and the
    // package installs "WinApps-Manager.desktop", so the two have to match.
    #[cfg(target_os = "linux")]
    glib::set_prgname(Some("WinApps-Manager"));

    // WebKitGTK's DMA-BUF renderer crashes the window on some Wayland + NVIDIA
    // setups ("Error 71 (Protocol error) dispatching to Wayland display").
    // Respect an explicit setting from the user's environment.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    tauri::Builder::default()
        // A second start of the app (from the menu, or at sign-in while it is
        // open) brings the open window forward instead of opening another.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // The sign-in entry is not a person opening the app: leave the window as it is.
            if autostart::in_args(args.into_iter()) {
                return;
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(std::sync::Arc::new(update::UpdateState::default()))
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                window_state::restore(&window);
            }
            settings::move_legacy_to_winapps_conf(app.handle());
            if autostart::requested() {
                autostart::run(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                if let Some(w) = window.app_handle().get_webview_window(window.label()) {
                    window_state::save(&w);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            settings::get_settings,
            settings::save_settings,
            accent::system_accent,
            checks::run_checks,
            checks::container_engines,
            machine::list_machines,
            machine::get_machine_config,
            machine::default_machine_config,
            machine::setup_options,
            machine::validate_machine_config,
            engine::machine_status,
            install::install_start,
            install::install_status,
            install::install_list,
            install::install_cancel,
            install::install_reset,
            install::open_browser_view,
            install::check_install_dir,
            applog::get_app_log,
            live::machine_info,
            live::machine_live,
            live::container_log,
            live::sync_clock,
            live::open_desktop,
            guest_update::guest_update,
            guest_update::guest_update_files,
            update::app_version,
            update::check_update,
            update::install_update,
            update::cancel_update,
            update::open_project_page,
            apps::apps_load,
            apps::apps_refresh,
            apps::app_launch,
            apps::app_set_favourite,
            apps::custom_app_save,
            apps::custom_app_remove,
            apps::app_icon_from_file,
            apps::app_icon_from_windows,
            engine::machine_start,
            engine::machine_stop,
            engine::machine_restart,
            engine::machine_pause,
            engine::machine_unpause,
            engine::machine_remove,
            change::machine_change,
            change::host_resources,
            change::smartcard_service,
            usb::usb_list,
            usb::usb_set,
            autostart::get_autostart,
            autostart::set_autostart,
            winapps_conf::get_winapps_conf,
            winapps_conf::save_winapps_conf,
            winapps_conf::preview_winapps_sync,
            winapps_conf::sync_winapps_conf,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WinApps-Manager");
}

/// Helpers for tests that stand in for programs with shell scripts.
#[cfg(test)]
pub(crate) mod test_support {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Writes an executable shell script. A script run right after it was
    /// written can fail with "text file busy" when another test thread forked
    /// while the file was open, so this waits until it can really be run. The
    /// script answers a probe (`WAM_PROBE` set) by exiting at once.
    pub fn write_script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n[ -n \"$WAM_PROBE\" ] && exit 0\n{body}")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..200 {
            match std::process::Command::new(path).env("WAM_PROBE", "1").status() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(std::time::Duration::from_millis(10)),
                _ => return,
            }
        }
        panic!("{} stayed busy", path.display());
    }
}
