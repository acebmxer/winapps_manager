#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // FreeRDP runs "winapps-manager --askpass <user>" to get the Windows
    // password out of the keyring; that must not open a window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--askpass") {
        std::process::exit(winapps_manager_lib::askpass(&args[1..]));
    }
    winapps_manager_lib::run()
}
