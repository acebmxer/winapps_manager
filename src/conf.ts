// winapps.conf as the settings pages see it: one copy, read from the file and written back to it.
import { api, errorText, type WinappsConf } from "./api";

/** The file as it was last read or saved; null until it was read, or when it could not be. */
export let conf: WinappsConf | null = null;

const listeners: (() => void)[] = [];

/** Calls `fn` whenever the file was read or saved. */
export function onConf(fn: () => void) {
  listeners.push(fn);
}

function changed() {
  for (const fn of listeners) fn();
}

/** Reads the file again. Returns what went wrong, or null. */
export async function loadConf(): Promise<string | null> {
  try {
    conf = await api.winappsConf();
  } catch (e) {
    conf = null;
    changed();
    return errorText(e);
  }
  changed();
  return null;
}

/** Writes settings to the file (an empty value takes a setting out, so WinApps uses its default). Returns what went wrong, or null. */
export async function saveConf(values: Record<string, string>): Promise<string | null> {
  try {
    conf = await api.saveWinappsConf(values);
  } catch (e) {
    return `Could not save winapps.conf: ${errorText(e)}`;
  }
  changed();
  return null;
}

/** The value of a setting in the file, or "" when it is not set. */
export function confValue(key: string): string {
  return conf?.values[key] ?? "";
}

/** FreeRDP arguments as the file keeps them (separated by spaces), one per line for a text box. */
export function flagsToLines(value: string): string {
  return value.split(/\s+/).filter(Boolean).join("\n");
}

/** The lines of a text box as the file keeps them. WinApps splits the value at spaces, so a line cannot contain one. */
export function linesToFlags(text: string): string {
  const lines = text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  const spaced = lines.find((l) => /\s/.test(l));
  if (spaced !== undefined) {
    throw new Error(`"${spaced}" has a space in it. WinApps reads this setting split at spaces, so one argument cannot contain a space`);
  }
  return lines.join(" ");
}
