import "./style.css";
import { applyTheme, type Theme } from "./theme";
import { refreshMachine, resetMachinePage, startMachinePage } from "./machine";
import { loadMachines, onMachinePicked, startMachinePicker } from "./machines";
import { openApps, resetApps, startAppsPage } from "./apps";
import { openLogs, startLogsPage } from "./logs";
import { openSetup } from "./setup";
import { renderWinapps } from "./winapps";
import { loadSettings, onSettings, saveSettings, settings, type Settings } from "./prefs";
import { confValue, flagsToLines, linesToFlags, loadConf, onConf, saveConf } from "./conf";
import { openDevices, startDevicesPage } from "./devices";
import { renderMachineSettings } from "./machine_settings";
import { renderMaintenance } from "./maintenance";
import { checkForUpdate, renderAbout } from "./about";
import { updateGuest } from "./guest_update";
import { onGuestOutdated, resetLive } from "./live";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

// ---- Page tabs -------------------------------------------------------------

const tabs = Array.from(document.querySelectorAll<HTMLButtonElement>('.tabs [role="tab"]'));

// Pages that read the computer fresh each time they are opened.
const onShow: Record<string, () => void> = {
  "tab-apps": () => void openApps(),
  "tab-machine": () => void refreshMachine(),
  "tab-setup": () => void openSetup(),
  "tab-devices": () => void openDevices(),
  "tab-settings": () => {
    void reloadFile();
    void renderMachineSettings();
    void renderWinapps();
    void renderMaintenance();
    void renderAbout();
  },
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

/** Draws the page that is open again (what it shows depends on the picked machine). */
function showAgain() {
  const open = tabs.find((t) => t.getAttribute("aria-selected") === "true");
  if (open) onShow[open.id]?.();
}

// Another Windows machine was picked: nothing shown about the last one stays.
onMachinePicked(() => {
  resetLive();
  resetMachinePage();
  resetApps();
  void refreshMachine().then(showAgain);
});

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

// Paint the last theme straight away; the saved settings confirm it below.
applyTheme(settings.theme);

const themeSelect = $<HTMLSelectElement>("theme");
const settingsError = $<HTMLParagraphElement>("settings-error");

/** Saves a change and shows what went wrong. Returns whether it was saved. */
async function save(patch: Partial<Settings>): Promise<boolean> {
  const problem = await saveSettings(patch);
  settingsError.textContent = problem ?? "";
  settingsError.hidden = problem === null;
  return problem === null;
}

themeSelect.addEventListener("change", async () => {
  const theme = themeSelect.value as Theme;
  applyTheme(theme);
  await save({ theme });
});

// Every row with a data-setting saves its own value when it changes.
for (const input of Array.from(document.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("[data-setting]"))) {
  const key = input.dataset.setting as keyof Settings;
  input.addEventListener("change", async () => {
    const value = input instanceof HTMLInputElement && input.type === "checkbox" ? input.checked : input.dataset.type === "number" ? Number(input.value) : input.value;
    await save({ [key]: value });
    showSetting(input, key);
    // Beta versions on or off changes which release is the newest: look again.
    if (key === "beta_updates") void checkForUpdate(false);
  });
}

function showSetting(input: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement, key: keyof Settings) {
  const value = settings[key];
  if (input instanceof HTMLInputElement && input.type === "checkbox") input.checked = value === true;
  else input.value = String(value);
}

function showSettings() {
  for (const input of Array.from(document.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("[data-setting]"))) {
    showSetting(input, input.dataset.setting as keyof Settings);
  }
}

// ---- The settings that live in winapps.conf ----------------------------------

/** Saves settings of winapps.conf and shows what went wrong. Returns whether they were saved. */
async function saveFile(values: Record<string, string>): Promise<boolean> {
  const problem = await saveConf(values);
  settingsError.textContent = problem ?? "";
  settingsError.hidden = problem === null;
  return problem === null;
}

/** Reads winapps.conf again, in case it was changed outside this app, and shows what went wrong. */
async function reloadFile() {
  const problem = await loadConf();
  settingsError.textContent = problem ?? "";
  settingsError.hidden = problem === null;
}

// Application scaling (RDP_SCALE): the sizes people usually want, and the one in the file when it is another.
const APP_SCALES = [100, 125, 140, 150, 175, 180, 200, 250, 300, 400, 500];
const appScaleSelect = $<HTMLSelectElement>("app-scale");

function appScale(): number {
  const n = Number(confValue("RDP_SCALE"));
  return Number.isInteger(n) && n >= 100 && n <= 500 ? n : 100;
}

function fillAppScale() {
  const current = appScale();
  const sizes = APP_SCALES.includes(current) ? APP_SCALES : [...APP_SCALES, current].sort((a, b) => a - b);
  appScaleSelect.replaceChildren(
    ...sizes.map((size) => {
      const option = document.createElement("option");
      option.value = String(size);
      option.textContent = `${size}%`;
      return option;
    }),
  );
  appScaleSelect.value = String(current);
}

appScaleSelect.addEventListener("change", async () => {
  // 100% is what WinApps uses when the line is missing, so the line is taken out instead of written.
  await saveFile({ RDP_SCALE: appScaleSelect.value === "100" ? "" : appScaleSelect.value });
  // A refused change leaves the saved size showing.
  fillAppScale();
});

// FreeRDP arguments (RDP_FLAGS and its two variants): one per line here, separated by spaces in the file.
const flagBoxes = Array.from(document.querySelectorAll<HTMLTextAreaElement>("[data-conf]"));

function showFlags() {
  for (const box of flagBoxes) box.value = flagsToLines(confValue(box.dataset.conf!));
}

for (const box of flagBoxes) {
  box.addEventListener("change", async () => {
    let value: string;
    try {
      value = linesToFlags(box.value);
    } catch (e) {
      settingsError.textContent = (e as Error).message;
      settingsError.hidden = false;
      return;
    }
    await saveFile({ [box.dataset.conf!]: value });
    showFlags();
  });
}

onConf(() => {
  fillAppScale();
  showFlags();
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
    // Advanced groups stay out of sight, and out of the results, until they are switched on.
    const off = group.classList.contains("adv") && !settings.advanced;
    const name = (group.querySelector("h2")?.textContent ?? "").toLowerCase();
    for (const row of Array.from(group.querySelectorAll<HTMLElement>(".row"))) {
      const text = name + " " + (row.querySelector(".label")?.textContent ?? "").toLowerCase();
      row.hidden = !words.every((w) => text.includes(w));
      if (!row.hidden) shown++;
    }
    group.hidden = off || shown === 0;
    cats.find((c) => c.dataset.cat === group.dataset.cat)!.hidden = off || shown === 0;
    any ||= !off && shown > 0;
  }
  $("settings-none").hidden = any;
});

// ---- Start-up ----------------------------------------------------------------

async function start() {
  await loadSettings();
  startMachinePicker();
  await loadMachines();
  themeSelect.value = settings.theme;
  applyTheme(settings.theme);
  await reloadFile();
  fillAppScale();
  showSettings();
  // A failed check at start-up stays quiet: having no network is normal.
  if (settings.check_updates) void checkForUpdate(false);
}

onSettings(showSettings);
onGuestOutdated(() => void updateGuest());
startMachinePage();
startLogsPage();
startAppsPage();
startDevicesPage();
void start();
