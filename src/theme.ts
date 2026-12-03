// Light / dark theme and the desktop's accent colour.
import { invoke } from "@tauri-apps/api/core";

export type Theme = "system" | "light" | "dark";

type Rgb = [number, number, number];

const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
let theme: Theme = "system";
let accent: Rgb | null = null;

function parseHex(hex: string): Rgb | null {
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
  return m ? [parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16)] : null;
}

const toHex = (c: Rgb) => "#" + c.map((v) => Math.round(v).toString(16).padStart(2, "0")).join("");

// `a` moved towards `b` by `t` (0 = a, 1 = b).
const mix = (a: Rgb, b: Rgb, t: number): Rgb => [0, 1, 2].map((i) => a[i] + (b[i] - a[i]) * t) as Rgb;

// WCAG relative luminance and contrast ratio.
function luminance(c: Rgb): number {
  const [r, g, b] = c.map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: Rgb, b: Rgb): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

const WHITE: Rgb = [255, 255, 255];
const BLACK: Rgb = [0, 0, 0];
// --panel in each theme (style.css): the background the soft accent sits on.
const PANEL_LIGHT: Rgb = [255, 255, 255];
const PANEL_DARK: Rgb = [35, 38, 41];

function isDark(): boolean {
  return theme === "dark" || (theme === "system" && darkQuery.matches);
}

// Sets the accent variables from the desktop's accent, worked out for the
// theme in use. Without a desktop accent, style.css's own colours stay.
function paintAccent() {
  const style = document.documentElement.style;
  const names = ["--accent", "--accent-soft", "--accent-text"];
  if (!accent) {
    for (const n of names) style.removeProperty(n);
    return;
  }
  const dark = isDark();
  const panel = dark ? PANEL_DARK : PANEL_LIGHT;
  const soft = mix(panel, accent, dark ? 0.28 : 0.16);
  // Text on the soft accent: the accent pushed towards black (light theme) or
  // white (dark theme) until it reads clearly.
  let text = accent;
  for (let t = 0.1; contrast(text, soft) < 4.5 && t <= 1; t += 0.1) text = mix(accent, dark ? WHITE : BLACK, t);
  style.setProperty("--accent", toHex(accent));
  style.setProperty("--accent-soft", toHex(soft));
  style.setProperty("--accent-text", toHex(text));
}

// The theme last applied, kept in the page's own storage so the next start
// can paint it before the saved settings have loaded.
const CACHE_KEY = "theme";

export function cachedTheme(): Theme {
  const t = localStorage.getItem(CACHE_KEY);
  return t === "light" || t === "dark" ? t : "system";
}

export function applyTheme(t: Theme) {
  theme = t;
  localStorage.setItem(CACHE_KEY, t);
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  paintAccent();
}

// Reads the desktop's accent again; it can change while the app is open.
async function refreshAccent() {
  try {
    const hex = await invoke<string | null>("system_accent");
    accent = hex ? parseHex(hex) : null;
  } catch {
    accent = null;
  }
  paintAccent();
}

darkQuery.addEventListener("change", paintAccent);
window.addEventListener("focus", refreshAccent);
void refreshAccent();
