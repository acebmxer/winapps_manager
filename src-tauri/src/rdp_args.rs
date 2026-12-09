//! The FreeRDP arguments the user chooses in Settings (display scale, monitors,
//! smart cards) and the ones in winapps.conf (`RDP_FLAGS` and its two
//! variants, see `winapps_conf::launch_flags`), added to what the app already
//! sends.
//!
//! FreeRDP reads one argument per line from its standard input. An argument is
//! known by its name: `/sound`, `/sound:rate:44100` and `-sound` are all
//! "sound". A line of the user's with the name of one the app sends takes its
//! place; any other line is added.

use crate::checks::{output_of, Launcher};
use crate::settings::Settings;

/// What FreeRDP is told about the screens, for the whole desktop.
pub const MONITOR_MODES: [&str; 3] = ["none", "multi", "span"];

/// `/scale` takes only these three sizes.
pub const DISPLAY_SCALES: [u32; 3] = [100, 140, 180];

/// Arguments that say where to connect and who signs in. Changing them would
/// send the Windows password somewhere else or break opening apps.
const PROTECTED: [&str; 5] = ["v", "u", "p", "app", "args-from"];

const MAX_LINES: usize = 40;
const MAX_LINE: usize = 400;

/// The part of an argument that names it: no leading `/`, `+` or `-`, and
/// nothing from the first `:` or `=` on.
pub fn name_of(arg: &str) -> &str {
    let arg = arg.trim_start_matches(['/', '+', '-']);
    arg.split([':', '=']).next().unwrap_or("")
}

/// The user's own arguments, one per line, checked. Blank lines are dropped.
pub fn parse_extra(text: &str) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.chars().count() > MAX_LINE || line.contains(|c: char| c.is_control()) {
            return Err(format!("This FreeRDP argument is not valid: {}", line.chars().take(60).collect::<String>()));
        }
        if !line.starts_with(['/', '+', '-']) || name_of(line).is_empty() {
            return Err(format!("A FreeRDP argument starts with /, + or - and a name, for example /sound:rate:44100 (not \"{line}\")"));
        }
        if PROTECTED.contains(&name_of(line)) {
            return Err(format!("{line} cannot be changed here: it says where Windows is or who signs in"));
        }
        lines.push(line.to_string());
    }
    if lines.len() > MAX_LINES {
        return Err(format!("At most {MAX_LINES} FreeRDP arguments"));
    }
    Ok(lines)
}

/// `defaults` with each of `extra` in place of the default of the same name, or added at the end.
pub fn merge(defaults: Vec<String>, extra: &[String]) -> Vec<String> {
    let mut out = defaults;
    for line in extra {
        match out.iter().position(|d| name_of(d) == name_of(line)) {
            Some(i) => out[i] = line.clone(),
            None => out.push(line.clone()),
        }
    }
    out
}

/// One screen in FreeRDP's `/list:monitor` output: `      * [0] 2560x1440<tab>+2560+0`
/// (the `*` marks the main screen, which is of no use here).
struct Screen {
    id: u32,
    x: i32,
    y: i32,
}

fn parse_screens(list: &str) -> Vec<Screen> {
    list.lines()
        .filter_map(|line| {
            let rest = line.trim_start().trim_start_matches('*').trim_start().strip_prefix('[')?;
            let (id, rest) = rest.split_once(']')?;
            let offset = rest.split_whitespace().nth(1)?;
            let (x, y) = offset.strip_prefix('+')?.split_once('+')?;
            Some(Screen { id: id.parse().ok()?, x: x.parse().ok()?, y: y.parse().ok()? })
        })
        .collect()
}

/// The screens an app window may open on. FreeRDP draws app windows only on
/// the screens that are part of the Windows desktop, and the desktop (KDE, for
/// one) opens a new window on the screen where the mouse is, whichever the app
/// was started from. With one screen there is nothing to say. With several,
/// all of them are given to Windows, the one at the top-left corner (offset
/// +0+0) first: a window that opens on a screen left out of the desktop stays
/// empty and cannot be moved or closed.
pub fn app_screens(list: &str) -> Option<Vec<u32>> {
    let mut screens = parse_screens(list);
    if screens.len() < 2 {
        return None;
    }
    // The corner screen first, the rest in FreeRDP's own order.
    screens.sort_by_key(|s| !(s.x == 0 && s.y == 0));
    Some(screens.iter().map(|s| s.id).collect())
}

/// `/multimon` and `/monitors:` for an app window on this computer's screens,
/// or nothing.
pub fn app_screen_argument(launcher: &Launcher) -> String {
    let args: Vec<&str> = launcher.args.iter().map(String::as_str).chain(["/list:monitor"]).collect();
    match output_of(&launcher.program, &args).as_deref().and_then(app_screens) {
        Some(ids) => {
            let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!("/multimon\n/monitors:{}\n", ids.join(","))
        }
        None => String::new(),
    }
}

/// What the settings add to the arguments of a window: `desktop` is the whole
/// Windows desktop, otherwise one app. The screens only matter for the desktop.
fn chosen(settings: &Settings, desktop: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if desktop {
        if settings.display_scale != 100 {
            lines.push(format!("/scale:{}", settings.display_scale));
        }
        match settings.multi_monitor.as_str() {
            "multi" => lines.push("/multimon".to_string()),
            "span" => lines.push("/span".to_string()),
            _ => {}
        }
    }
    if settings.smartcard {
        lines.push("/smartcard".to_string());
    }
    lines
}

/// `text` (FreeRDP's arguments, one per line) with the settings' arguments
/// added and the user's own `flags` (from winapps.conf, already checked)
/// applied last. `span` is for the whole desktop only: FreeRDP refuses to
/// connect an app window with it, so it is left out of an app's arguments.
pub fn apply(text: &str, settings: &Settings, flags: &[String], desktop: bool) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    lines.extend(chosen(settings, desktop));
    let mut lines = merge(lines, flags);
    if !desktop {
        lines.retain(|line| name_of(line) != "span");
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(change: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = Settings::default();
        change(&mut s);
        s
    }

    #[test]
    fn an_argument_is_known_by_its_name() {
        assert_eq!(name_of("/sound"), "sound");
        assert_eq!(name_of("/sound:rate:44100"), "sound");
        assert_eq!(name_of("+clipboard"), "clipboard");
        assert_eq!(name_of("-clipboard"), "clipboard");
        assert_eq!(name_of("/scale-desktop:200"), "scale-desktop");
        assert_eq!(name_of("/title=x"), "title");
    }

    #[test]
    fn the_users_lines_are_checked() {
        assert_eq!(parse_extra("/sound:rate:44100\n\n  +fonts  \n").unwrap(), ["/sound:rate:44100", "+fonts"]);
        assert_eq!(parse_extra("").unwrap(), Vec::<String>::new());
        for bad in ["sound", "/", "+", "/v:evil", "/u:x", "/p:x", "+app", "/args-from:file", "/x\u{7}y"] {
            assert!(parse_extra(bad).is_err(), "{bad:?}");
        }
        assert!(parse_extra(&"/x\n".repeat(41)).is_err());
        assert!(parse_extra(&format!("/{}", "a".repeat(401))).is_err());
    }

    #[test]
    fn a_line_with_the_name_of_a_default_replaces_it() {
        let defaults = ["/v:1", "/sound", "+clipboard", "+auto-reconnect"].map(String::from).to_vec();
        let merged = merge(defaults, &["/sound:rate:44100".to_string(), "-clipboard".to_string(), "/gfx:AVC444".to_string()]);
        assert_eq!(merged, ["/v:1", "/sound:rate:44100", "-clipboard", "+auto-reconnect", "/gfx:AVC444"]);
    }

    #[test]
    fn apps_may_open_on_every_screen_with_the_top_left_one_first() {
        let main_right = "      * [0] 2560x1440\t+2560+0\n        [1] 2560x1440\t+0+0\n";
        assert_eq!(app_screens(main_right), Some(vec![1, 0]));
        // The screen that opens windows is the one with the mouse, so the main screen being at the corner changes nothing.
        assert_eq!(app_screens("      * [0] 2560x1440\t+0+0\n        [1] 2560x1440\t+2560+0\n"), Some(vec![0, 1]));
        assert_eq!(
            app_screens("      * [0] 1920x1080\t+0+0\n        [1] 1920x1080\t+1920+0\n        [2] 1920x1080\t+3840+0\n"),
            Some(vec![0, 1, 2])
        );
        // One screen, no output, or no screen at the corner (they stay in FreeRDP's order).
        assert_eq!(app_screens("      * [0] 1920x1080\t+0+0\n"), None);
        assert_eq!(app_screens(""), None);
        assert_eq!(app_screens("      * [0] 1920x1080\t+100+0\n        [1] 1920x1080\t+2020+0\n"), Some(vec![0, 1]));
    }

    #[test]
    fn nothing_is_added_by_default() {
        assert_eq!(apply("/v:1\n+clipboard\n", &Settings::default(), &[], true), "/v:1\n+clipboard\n");
        assert_eq!(apply("/v:1\n", &Settings::default(), &[], false), "/v:1\n");
    }

    #[test]
    fn the_screens_and_scale_are_for_the_desktop_only() {
        let s = with(|s| {
            s.display_scale = 140;
            s.multi_monitor = "multi".into();
        });
        assert_eq!(apply("/v:1\n", &s, &[], true), "/v:1\n/scale:140\n/multimon\n");
        assert_eq!(apply("/v:1\n", &s, &[], false), "/v:1\n");
        let span = with(|s| s.multi_monitor = "span".into());
        assert_eq!(apply("/v:1\n", &span, &[], true), "/v:1\n/span\n");
    }

    #[test]
    fn smart_cards_are_passed_through_for_desktop_and_apps() {
        let s = with(|s| s.smartcard = true);
        assert_eq!(apply("/v:1\n", &s, &[], true), "/v:1\n/smartcard\n");
        assert_eq!(apply("/v:1\n", &s, &[], false), "/v:1\n/smartcard\n");
    }

    #[test]
    fn span_is_never_sent_with_an_app_window() {
        // winapps.conf's own sample puts +span in RDP_FLAGS; FreeRDP refuses it together with /app.
        let flags = ["+span", "/monitors:1,0", "/sound"].map(String::from);
        assert_eq!(apply("/v:1\n/app:x\n", &Settings::default(), &flags, false), "/v:1\n/app:x\n/monitors:1,0\n/sound\n");
        assert_eq!(apply("/v:1\n", &Settings::default(), &flags, true), "/v:1\n+span\n/monitors:1,0\n/sound\n");
    }

    #[test]
    fn the_users_lines_come_last_and_win() {
        let s = with(|s| s.display_scale = 180);
        let flags = ["/scale:140", "/sound:sys:alsa"].map(String::from);
        assert_eq!(apply("/v:1\n/sound\n", &s, &flags, true), "/v:1\n/sound:sys:alsa\n/scale:140\n");
    }
}
