//! The desktop's accent colour, so the app's highlights match the rest of the
//! desktop.
//!
//! Asked first from the XDG desktop portal (`org.freedesktop.appearance
//! accent-color`), which KDE Plasma 6, GNOME 47 and later and other desktops
//! answer. On KDE without that answer, read from `kdeglobals` instead. `None`
//! means the desktop sets no accent; the page then keeps its own colour.

use std::path::PathBuf;

/// How long to wait for the portal. Its first start can take a moment.
#[cfg(target_os = "linux")]
const PORTAL_TIMEOUT_MS: i32 = 2000;

#[derive(Debug, PartialEq, Clone, Copy)]
struct Rgb(u8, u8, u8);

impl Rgb {
    fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// From the portal's three 0.0-1.0 channels. The portal sends values
    /// outside that range when the user has chosen no accent.
    fn from_unit(r: f64, g: f64, b: f64) -> Option<Rgb> {
        let channel = |v: f64| (v.is_finite() && (0.0..=1.0).contains(&v)).then(|| (v * 255.0).round() as u8);
        Some(Rgb(channel(r)?, channel(g)?, channel(b)?))
    }

    /// From a KDE colour value: `r,g,b` (an alpha after them is ignored) or `#rrggbb`.
    fn from_kde(value: &str) -> Option<Rgb> {
        let value = value.trim();
        if let Some(hex) = value.strip_prefix('#') {
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            return Some(Rgb(byte(0)?, byte(2)?, byte(4)?));
        }
        let parts: Vec<&str> = value.split(',').map(str::trim).collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let channel = |s: &str| s.parse::<u8>().ok();
        Some(Rgb(channel(parts[0])?, channel(parts[1])?, channel(parts[2])?))
    }
}

/// Whether `XDG_CURRENT_DESKTOP` (a `:`-separated list) names KDE.
fn is_kde(current_desktop: &str) -> bool {
    current_desktop.split(':').any(|d| d.trim().eq_ignore_ascii_case("KDE"))
}

/// The accent in a `kdeglobals` file: `[General] AccentColor` when the user
/// picked one, else the colour scheme's selection colour, which is what KDE
/// uses as the accent then.
fn from_kdeglobals(text: &str) -> Option<Rgb> {
    let mut section = "";
    let (mut accent, mut selection) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        match (section, key.trim()) {
            ("General", "AccentColor") => accent = Rgb::from_kde(value),
            ("Colors:Selection", "BackgroundNormal") => selection = Rgb::from_kde(value),
            _ => {}
        }
    }
    accent.or(selection)
}

fn kdeglobals_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("kdeglobals"))
}

/// Asks the desktop portal. `None` when there is no portal, it does not know
/// the setting, or the user chose no accent.
#[cfg(target_os = "linux")]
fn from_portal() -> Option<Rgb> {
    use gio::prelude::*;

    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let ask = |method: &str| {
        bus.call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            method,
            Some(&("org.freedesktop.appearance", "accent-color").to_variant()),
            Some(glib::VariantTy::new("(v)").ok()?),
            gio::DBusCallFlags::NONE,
            PORTAL_TIMEOUT_MS,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    // ReadOne is portal version 2; older portals only have Read, which wraps
    // the value in one more variant.
    let reply = ask("ReadOne").or_else(|| ask("Read"))?;
    let mut value = reply.child_value(0);
    while value.type_() == glib::VariantTy::VARIANT {
        value = value.as_variant()?;
    }
    let (r, g, b) = value.get::<(f64, f64, f64)>()?;
    Rgb::from_unit(r, g, b)
}

#[cfg(not(target_os = "linux"))]
fn from_portal() -> Option<Rgb> {
    None
}

/// The desktop's accent colour as `#rrggbb`, or `None` when it sets none.
#[tauri::command]
pub async fn system_accent() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        from_portal()
            .or_else(|| {
                let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
                is_kde(&desktop).then(|| std::fs::read_to_string(kdeglobals_path()?).ok()).flatten().and_then(|t| from_kdeglobals(&t))
            })
            .map(Rgb::hex)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_channels() {
        assert_eq!(Rgb::from_unit(0.0, 0.5, 1.0), Some(Rgb(0, 128, 255)));
        assert_eq!(Rgb::from_unit(0.2392, 0.6824, 0.9137).map(Rgb::hex).as_deref(), Some("#3daee9"));
        // No accent chosen: the portal sends values out of range.
        assert_eq!(Rgb::from_unit(-1.0, -1.0, -1.0), None);
        assert_eq!(Rgb::from_unit(1.5, 0.0, 0.0), None);
        assert_eq!(Rgb::from_unit(f64::NAN, 0.0, 0.0), None);
    }

    #[test]
    fn kde_colour_values() {
        assert_eq!(Rgb::from_kde("61,174,233"), Some(Rgb(61, 174, 233)));
        assert_eq!(Rgb::from_kde(" 61, 174, 233 "), Some(Rgb(61, 174, 233)));
        assert_eq!(Rgb::from_kde("61,174,233,255"), Some(Rgb(61, 174, 233)));
        assert_eq!(Rgb::from_kde("#3DAEE9"), Some(Rgb(61, 174, 233)));
        for bad in ["", "61,174", "61,174,256", "a,b,c", "#3daee", "#3daeeg", "1,2,3,4,5", "#ééé"] {
            assert_eq!(Rgb::from_kde(bad), None, "{bad}");
        }
    }

    #[test]
    fn kdeglobals_prefers_the_chosen_accent() {
        let text = "[Colors:Selection]\nBackgroundNormal=61,174,233\n\n[General]\nAccentColor=233,100,61\nColorScheme=BreezeDark\n";
        assert_eq!(from_kdeglobals(text), Some(Rgb(233, 100, 61)));
    }

    #[test]
    fn kdeglobals_falls_back_to_the_selection_colour() {
        let text =
            "[General]\nColorScheme=BreezeClassic\n\n[Colors:Selection]\nBackgroundAlternate=30,87,116\nBackgroundNormal=61,174,233\n";
        assert_eq!(from_kdeglobals(text), Some(Rgb(61, 174, 233)));
    }

    #[test]
    fn kdeglobals_keys_count_only_in_their_section() {
        let text = "[Colors:View]\nBackgroundNormal=1,2,3\n[WM]\nAccentColor=4,5,6\n";
        assert_eq!(from_kdeglobals(text), None);
        assert_eq!(from_kdeglobals(""), None);
    }

    #[test]
    fn kde_desktop_names() {
        assert!(is_kde("KDE"));
        assert!(is_kde("kde"));
        assert!(is_kde("ubuntu:KDE"));
        assert!(!is_kde("GNOME"));
        assert!(!is_kde("KDEish"));
        assert!(!is_kde(""));
    }

    #[test]
    fn hex_is_lower_case_and_padded() {
        assert_eq!(Rgb(0, 10, 255).hex(), "#000aff");
    }
}
