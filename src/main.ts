import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { applyTheme, cachedTheme, type Theme } from "./theme";
import { refreshMachine, startMachinePage } from "./machine";
import { openApps, startAppsPage } from "./apps";
import { openLogs, startLogsPage } from "./logs";
import { openSetup } from "./setup";
import { renderWinapps } from "./winapps";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

// ---- Page tabs -------------------------------------------------------------

const tabs = Array.from(document.querySelectorAll<HTMLButtonElement>('.tabs [role="tab"]'));

// Pages that read the computer fresh each time they are opened.
const onShow: Record<string, () => void> = {
  "tab-apps": () => void openApps(),
  "tab-machine": () => void refreshMachine(),
  "tab-setup": () => void openSetup(),
  "tab-settings": () => void renderWinapps(),
  "tab-logs": openLogs,
};

function showTab(tab: HTMLButtonElement, focus = false) {
  for (const t of tabs) {
    const on = t === tab;
    t.setAttribute("aria-selected", String(on));
    t.tabIndex = on ? 0 : -1;
    $(t.getAttribute("aria-controls")!).hidden = !on;
  }
  if (focus) tab.focus();
  onShow[tab.id]?.();
}

for (const tab of tabs) tab.addEventListener("click", () => showTab(tab));

// Arrow keys, Home and End move between tabs, as in any tab bar.
$("tab-apps").parentElement!.addEventListener("keydown", (e) => {
  const i = tabs.indexOf(document.activeElement as HTMLButtonElement);
  if (i < 0) return;
  const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  showTab(tabs[(next + tabs.length) % tabs.length], true);
});

// ---- Settings --------------------------------------------------------------

interface Settings {
  theme: Theme;
  /** How large app windows are drawn, in percent. */
  app_scale: number;
}

let settings: Settings = { theme: cachedTheme(), app_scale: 100 };

// Paint the last theme straight away; the saved settings confirm it below.
applyTheme(settings.theme);

const themeSelect = $<HTMLSelectElement>("theme");
const settingsError = $<HTMLParagraphElement>("settings-error");

async function save(next: Settings) {
  try {
    await invoke("save_settings", { settings: next });
    settings = next;
    settingsError.hidden = true;
  } catch (e) {
    settingsError.textContent = `Could not save the settings: ${e}`;
    settingsError.hidden = false;
  }
}

themeSelect.addEventListener("change", async () => {
  const theme = themeSelect.value as Theme;
  applyTheme(theme);
  await save({ ...settings, theme });
});

// Application scaling: the sizes people usually want, and the saved one when it is another.
const APP_SCALES = [100, 125, 140, 150, 175, 180, 200, 250, 300, 400, 500];
const appScaleSelect = $<HTMLSelectElement>("app-scale");

function fillAppScale() {
  const sizes = APP_SCALES.includes(settings.app_scale) ? APP_SCALES : [...APP_SCALES, settings.app_scale].sort((a, b) => a - b);
  appScaleSelect.replaceChildren(
    ...sizes.map((size) => {
      const option = document.createElement("option");
      option.value = String(size);
      option.textContent = `${size}%`;
      return option;
    }),
  );
  appScaleSelect.value = String(settings.app_scale);
}

appScaleSelect.addEventListener("change", async () => {
  await save({ ...settings, app_scale: Number(appScaleSelect.value) });
  // A refused change leaves the saved size showing.
  appScaleSelect.value = String(settings.app_scale);
});

// Groups on the left: clicking one scrolls its rows into view.
const cats = Array.from(document.querySelectorAll<HTMLButtonElement>("#settings-cats .cat"));
const groups = Array.from(document.querySelectorAll<HTMLElement>("#settings-groups .group"));

for (const cat of cats) {
  cat.addEventListener("click", () => {
    for (const c of cats) c.setAttribute("aria-current", String(c === cat));
    groups.find((g) => g.dataset.cat === cat.dataset.cat)?.scrollIntoView({ block: "start", behavior: "smooth" });
  });
}

// Search hides the rows whose name and description don't contain the text,
// and the groups left with no rows. Typing a group's name shows all of it.
$<HTMLInputElement>("settings-search").addEventListener("input", (e) => {
  const words = (e.target as HTMLInputElement).value.toLowerCase().split(/\s+/).filter(Boolean);
  let any = false;
  for (const group of groups) {
    let shown = 0;
    const name = (group.querySelector("h2")?.textContent ?? "").toLowerCase();
    for (const row of Array.from(group.querySelectorAll<HTMLElement>(".row"))) {
      const text = name + " " + (row.querySelector(".label")?.textContent ?? "").toLowerCase();
      row.hidden = !words.every((w) => text.includes(w));
      if (!row.hidden) shown++;
    }
    group.hidden = shown === 0;
    cats.find((c) => c.dataset.cat === group.dataset.cat)!.hidden = shown === 0;
    any ||= shown > 0;
  }
  $("settings-none").hidden = any;
});

// ---- Start-up ----------------------------------------------------------------

async function start() {
  try {
    settings = await invoke<Settings>("get_settings");
  } catch {
    // Defaults stay; a saved change will write a fresh file.
  }
  themeSelect.value = settings.theme;
  applyTheme(settings.theme);
  fillAppScale();
}

startMachinePage();
startLogsPage();
startAppsPage();
void start();
