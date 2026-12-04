// The app's own settings (settings.json on the Rust side): one copy for every page.
import { invoke } from "@tauri-apps/api/core";
import type { EngineId } from "./api";
import { cachedTheme, type Theme } from "./theme";

export interface Settings {
  theme: Theme;
  /** How large app windows are drawn, in percent. */
  app_scale: number;
  /** How large Windows draws its whole desktop: 100, 140 or 180. */
  display_scale: number;
  multi_monitor: "none" | "multi" | "span";
  smartcard: boolean;
  /** The user's own FreeRDP arguments, one per line. */
  freerdp_args: string;
  rdp_monitoring: boolean;
  advanced: boolean;
  experimental: boolean;
  reduce_motion: boolean;
  /** Look for a newer version of this app when it starts. */
  check_updates: boolean;
  /** Also offer beta versions (test builds) as updates. */
  beta_updates: boolean;
  /** The id of the Windows machine the pages work with; empty until one is picked. */
  machine: string;
  /** The container program a new Windows machine is made with; empty until one is picked. */
  engine: EngineId | "";
}

export let settings: Settings = {
  theme: cachedTheme(),
  app_scale: 100,
  display_scale: 100,
  multi_monitor: "none",
  smartcard: false,
  freerdp_args: "",
  rdp_monitoring: true,
  advanced: false,
  experimental: false,
  reduce_motion: false,
  check_updates: true,
  beta_updates: false,
  machine: "",
  engine: "",
};

const listeners: (() => void)[] = [];

let settingsRead: () => void = () => {};
/** Settles once the saved settings were read (or could not be): what must not run on the defaults waits for it. */
export const settingsLoaded = new Promise<void>((resolve) => (settingsRead = resolve));

/** Calls `fn` whenever the settings were loaded or saved. */
export function onSettings(fn: () => void) {
  listeners.push(fn);
}

function changed() {
  // Pages react to these with style rules only (see style.css).
  document.body.dataset.advanced = String(settings.advanced);
  document.body.dataset.experimental = String(settings.experimental);
  document.body.dataset.motion = settings.reduce_motion ? "reduced" : "normal";
  for (const fn of listeners) fn();
}

export async function loadSettings() {
  try {
    settings = await invoke<Settings>("get_settings");
  } catch {
    // Defaults stay; a saved change will write a fresh file.
  }
  changed();
  settingsRead();
}

/** Saves the settings with `patch` applied. Returns what went wrong, or null. */
export async function saveSettings(patch: Partial<Settings>): Promise<string | null> {
  const next = { ...settings, ...patch };
  try {
    await invoke("save_settings", { settings: next });
  } catch (e) {
    return `Could not save the settings: ${e}`;
  }
  settings = next;
  changed();
  return null;
}
