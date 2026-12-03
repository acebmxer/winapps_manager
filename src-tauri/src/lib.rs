mod accent;
mod checks;
mod machine;
mod podman;
mod settings;
mod winapps_conf;
mod window_state;

use tauri::Manager;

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
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                window_state::restore(&window);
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
            machine::get_machine_config,
            machine::default_machine_config,
            podman::machine_status,
            podman::machine_create,
            podman::machine_start,
            podman::machine_stop,
            podman::machine_restart,
            podman::machine_pause,
            podman::machine_unpause,
            podman::machine_remove,
            winapps_conf::get_winapps_conf,
            winapps_conf::preview_winapps_sync,
            winapps_conf::sync_winapps_conf,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WinApps-Manager");
}
