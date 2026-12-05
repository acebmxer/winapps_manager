// The Windows machine: the state chip and power button in the top bar, and the
// Machine page. The state comes from the container program (Podman or Docker) every few seconds.
import { api, errorText, selectedMachine, type MachineAction, type MachineConfig, type MachineState, type MachineStatus } from "./api";
import { lineChart } from "./chart";
import { editionName, engineName, loadOptions } from "./options";
import { getEvents, getHistory, getInfo, getLive, HISTORY_SLOTS, noteState, startLive, syncClock } from "./live";
import { updateGuest } from "./guest_update";
import { showInstall, stopInstallView } from "./install_view";
import { installOf, loadMachines } from "./machines";
import { retrySetup } from "./setup";
import { button, el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const STATE_TEXT: Record<MachineState, string> = {
  none: "Not set up",
  created: "Not started",
  running: "Running",
  paused: "Paused",
  stopped: "Stopped",
  failed: "Stopped with an error",
  busy: "Working…",
  foreign: "Name in use",
  "no-engine": "Container program missing",
};

// Dot colour: green (default) running, amber waiting, red wrong, grey off.
const STATE_DOT: Record<MachineState, string> = {
  none: "off",
  created: "off",
  running: "",
  paused: "warn",
  stopped: "off",
  failed: "bad",
  busy: "warn",
  foreign: "bad",
  "no-engine": "bad",
};

const WORKING_TEXT: Record<MachineAction, string> = {
  start: "Starting Windows…",
  stop: "Stopping Windows… this can take up to two minutes",
  restart: "Restarting Windows…",
  pause: "Pausing Windows…",
  unpause: "Resuming Windows…",
};

const POLL_MS = 5000;

let status: MachineStatus = { state: "none", exit_code: null, detail: "" };
let config: MachineConfig | null = null;
/** The action running right now on each machine (by id). */
const actions = new Map<string, MachineAction>();
let actionError = "";
/** The machine the page shows is being installed: the page shows its install, not the controls of a running machine. */
let installing = false;

/** The action running now on the machine the page shows, if any. */
const working = (): MachineAction | null => actions.get(selectedMachine()) ?? null;

/** The states in which a container exists that belongs to this app. */
function hasMachine(s: MachineStatus): boolean {
  return ["created", "running", "paused", "stopped", "busy"].includes(s.state) || (s.state === "failed" && s.exit_code !== null);
}

/** How the machine stands now, for the other pages. */
export const machineState = (): MachineState => status.state;

/** Whether a Windows machine exists (running or not). */
export const machineExists = (): boolean => hasMachine(status);

/** Starts the machine, as the power button does. */
export function startMachine() {
  if (powerAction(status) === "start") void run("start");
}

/** The one action the power button does in this state, or null when it does nothing. */
function powerAction(s: MachineStatus): MachineAction | null {
  if (working()) return null;
  switch (s.state) {
    case "created":
    case "stopped":
    case "failed":
      return hasMachine(s) ? "start" : null;
    case "running":
      return "stop";
    case "paused":
      return "unpause";
    default:
      return null;
  }
}

const POWER_LABEL: Record<MachineAction, string> = {
  start: "Start the Windows machine",
  stop: "Stop the Windows machine",
  restart: "Restart the Windows machine",
  pause: "Pause the Windows machine",
  unpause: "Resume the Windows machine",
};

function setDot(dot: HTMLElement, kind: string) {
  dot.className = dot.className.replace(/\b(off|warn|bad)\b/g, "").trim();
  if (kind) dot.classList.add(kind);
}

function renderBar() {
  const busy = working();
  const text = installing ? "Installing…" : busy ? WORKING_TEXT[busy].split("…")[0] + "…" : STATE_TEXT[status.state];
  $("state-text").textContent = text;
  setDot($("state").querySelector(".dot")!, busy || installing ? "warn" : STATE_DOT[status.state]);

  const power = $<HTMLButtonElement>("power");
  const action = powerAction(status);
  power.disabled = action === null;
  const label = action
    ? POWER_LABEL[action]
    : busy
      ? WORKING_TEXT[busy]
      : installing
        ? "Windows is being installed"
        : status.state === "none"
          ? "There is no Windows machine yet"
          : STATE_TEXT[status.state];
  power.setAttribute("aria-label", label);
  power.title = label;
  power.dataset.action = action ?? "";
}

function renderEmpty() {
  let title = "No Windows machine yet";
  let text = "Once Windows is set up, you start, stop and watch it from here.";
  const program = config ? engineName(config.engine) : "Podman";
  if (status.state === "no-engine") {
    title = `${program} is not installed`;
    text = `This Windows machine runs in a ${program} container, so ${program} has to be installed to start it.`;
  } else if (status.state === "foreign" || (status.state === "failed" && status.exit_code === null)) {
    title = status.state === "foreign" ? "The machine's name is taken" : `${program} did not answer`;
    text = status.detail;
  }
  $("machine-empty-title").textContent = title;
  $("machine-empty-text").textContent = text;
}

function renderDetails() {
  const box = $("machine-details");
  box.replaceChildren();
  if (!config) {
    box.append(row("Settings", "This machine was not set up by this app, so its settings are not known.", ""));
    return;
  }
  const c = config;
  const rows: [string, string][] = [
    ["Name", c.name],
    ["Windows", `${editionName(c.edition)}, ${c.language}`],
    ["User", c.username],
    ["Processor", `${c.cpu_cores} cores`],
    ["Memory", `${c.ram_gb} GB`],
    ["Disk", `${c.disk_gb} GB`],
    ["Install folder", c.install_dir],
    ["Remote Desktop port", `127.0.0.1:${c.rdp_port}`],
    ["Browser view port", `127.0.0.1:${c.web_port}`],
    ["WinApps service port", `127.0.0.1:${c.guest_port}`],
    ["Shared folder", c.share_dir ?? "None"],
    ["Windows password", c.keyring ? "In the desktop keyring" : "In winapps.conf"],
  ];
  for (const [name, value] of rows) box.append(row(name, undefined, value));
}

const fmt = {
  percent: (v: number) => `${Math.round(v)}%`,
  gb: (mb: number) => `${(mb / 1024).toFixed(1)} GB`,
};

function renderNow() {
  const box = $("machine-now");
  box.replaceChildren();
  const live = getLive();
  const info = getInfo();
  const running = status.state === "running";
  const windows = info?.windows ? `${info.windows.product} ${info.windows.version}, build ${info.windows.build}` : config ? editionName(config.edition) : "Unknown";
  box.append(row("Windows", undefined, windows));
  const program = config ? engineName(config.engine) : "Podman";
  box.append(row("Container runtime", undefined, info?.runtime ? `${program} ${info.runtime}` : program));
  if (!running) {
    box.append(row("WinApps service", "Reports how the machine is doing", status.state === "paused" ? "Paused" : "Not running"));
    return;
  }
  if (live === null) {
    box.append(row("WinApps service", "Reports how the machine is doing", "Checking…"));
    return;
  }
  const service = row("WinApps service", live.guest_online ? (info?.guest_version ? `Version ${info.guest_version}` : "Reports how the machine is doing") : "Windows may still be starting. If this stays offline, watch the machine in the browser to see what Windows shows.", live.guest_online ? "Online" : "Offline");
  box.append(service);
  if (info?.guest_current === false) {
    const update = row("WinApps service update", "The service in Windows is not the version this app carries");
    const go = button("Update…");
    go.addEventListener("click", () => void updateGuest());
    update.append(go);
    box.append(update);
  }
  if (live.rdp_connected !== null) box.append(row("Remote Desktop session", "Someone signed in to Windows through a window on this computer", live.rdp_connected ? "Connected" : "None"));
  const m = live.metrics;
  if (m) {
    box.append(row("Processor", undefined, `${fmt.percent(m.cpu_percent)} of ${config?.cpu_cores ?? "?"} cores${m.cpu_mhz > 0 ? `, ${(m.cpu_mhz / 1000).toFixed(2)} GHz` : ""}`));
    box.append(row("Memory", undefined, `${fmt.gb(m.ram_used_mb)} of ${fmt.gb(m.ram_total_mb)}`));
    box.append(row("Disk", undefined, `${m.disk_used_gb.toFixed(1)} GB of ${m.disk_total_gb.toFixed(1)} GB`));
  }
}

function renderCharts() {
  const box = $("machine-charts");
  box.replaceChildren();
  const history = getHistory();
  const m = getLive()?.metrics;
  const specs: [string, string, number[], string][] = [
    ["Processor", m ? fmt.percent(m.cpu_percent) : "", history.map((s) => s.cpu), "Processor use"],
    ["Memory", m ? `${fmt.gb(m.ram_used_mb)} of ${fmt.gb(m.ram_total_mb)}` : "", history.map((s) => s.ram), "Memory use"],
    ["Disk", m ? `${m.disk_used_gb.toFixed(1)} of ${m.disk_total_gb.toFixed(1)} GB` : "", history.map((s) => s.disk), "Disk use"],
  ];
  for (const [title, value, values, what] of specs) {
    const card = el("div", "card chartcard");
    const head = el("div", "chart-head");
    head.append(el("span", "title", title), el("span", "value", value));
    const latest = values.length > 0 ? `${Math.round(values[values.length - 1])}%` : "no data yet";
    card.append(head, lineChart(values, 100, HISTORY_SLOTS, `${what}, now ${latest}, over the last ten minutes`));
    box.append(card);
  }
  if (history.length === 0) box.append(el("p", "muted", status.state === "running" ? "Waiting for the WinApps service to report." : "Charts fill in while the machine runs."));
}

function renderEvents() {
  const box = $("machine-events");
  box.replaceChildren();
  const events = getEvents();
  if (events.length === 0) {
    box.append(el("p", "muted pad", "Nothing yet. Starting, pausing and stopping Windows, and sessions connecting, are listed here."));
    return;
  }
  const list = el("ul", "timeline");
  for (const e of events) {
    const li = el("li");
    li.append(el("time", "", e.time.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })), el("span", "", e.text));
    list.append(li);
  }
  box.append(list);
}

function renderReadout() {
  const m = status.state === "running" ? getLive()?.metrics : null;
  const box = $("readout");
  box.hidden = !m;
  if (!m) return;
  $("readout-cpu").textContent = fmt.percent(m.cpu_percent);
  $("readout-ram").textContent = `${(m.ram_used_mb / 1024).toFixed(1)} / ${(m.ram_total_mb / 1024).toFixed(0)} GB`;
}

function renderPage() {
  const show = hasMachine(status) && !installing;
  $("machine-installing").hidden = !installing;
  $("machine-empty").hidden = show || installing;
  $("machine-view").hidden = !show;
  if (!show) {
    renderEmpty();
    return;
  }
  const busy = working();
  setDot($("machine-dot"), busy ? "warn" : STATE_DOT[status.state]);
  $("machine-title").textContent = busy ? WORKING_TEXT[busy] : STATE_TEXT[status.state];
  const sub = $("machine-sub");
  if (status.state === "failed") {
    sub.textContent = `Windows stopped with code ${status.exit_code}. ${status.detail}`.trim();
  } else if (config) {
    const where = `${editionName(config.edition)} in the ${engineName(config.engine)} container "${config.container}"`;
    sub.textContent = config.name === editionName(config.edition) ? where : `${config.name}: ${where}`;
  } else {
    sub.textContent = "";
  }

  const idle = !busy;
  const s = status.state;
  const startable = idle && (s === "created" || s === "stopped" || s === "failed");
  const live = idle && (s === "running" || s === "paused");
  $<HTMLButtonElement>("machine-start").hidden = !startable;
  $<HTMLButtonElement>("machine-stop").hidden = !live;
  $<HTMLButtonElement>("machine-restart").hidden = !(idle && s === "running");
  const pause = $<HTMLButtonElement>("machine-pause");
  pause.hidden = !live;
  pause.textContent = s === "paused" ? "Resume" : "Pause";
  pause.dataset.action = s === "paused" ? "unpause" : "pause";

  const viewers = $("machine-view").querySelector<HTMLElement>(".viewers")!;
  viewers.hidden = !(idle && s === "running");

  const error = $("machine-error");
  error.textContent = actionError;
  error.hidden = actionError === "";
  renderNow();
  renderCharts();
  renderEvents();
  renderDetails();
}

function render() {
  renderBar();
  renderPage();
  renderReadout();
}

/** Each look at the machine gets a number; only the newest one is shown. */
let lookNumber = 0;

export async function refreshMachine() {
  if (working()) return;
  const look = ++lookNumber;
  // The list of machines comes first: when the picked machine changed, the pages
  // were told and look again themselves.
  if (await loadMachines()) return;
  const id = selectedMachine();
  const install = installOf(id);
  // A finished install stays on screen ("Windows is ready") only where it was being watched.
  if (install?.done && !installing) await api.installReset(id).catch(() => {});
  if (install && (!install.done || installing)) {
    // The machine is installing (or its install just ended): its own install is shown, whatever the others do.
    status = { state: "none", exit_code: null, detail: "" };
    config = null;
    installing = true;
    noteState(status.state);
    render();
    showInstall($("machine-installing"), id, { ready: installReady, retry: installRetry });
    return;
  }
  if (installing) {
    installing = false;
    stopInstallView();
  }
  let next: MachineStatus;
  let saved: MachineConfig | null = null;
  try {
    [next, saved] = await Promise.all([api.machineStatus(id), api.machineConfig(id).catch(() => null)]);
  } catch (e) {
    next = { state: "failed", exit_code: null, detail: errorText(e) };
  }
  // Another machine was picked, or a newer look started, while this one waited.
  if (id !== selectedMachine() || look !== lookNumber || working()) return;
  status = next;
  config = saved;
  noteState(status.state);
  render();
}

/** Forgets what the page showed about the machine it showed, when another one is picked. */
export function resetMachinePage() {
  stopInstallView();
  installing = false;
  status = { state: "none", exit_code: null, detail: "" };
  config = null;
  actionError = "";
  render();
}

/** A finished install was looked at: the machine is shown as any other from here. */
async function installReady(machine: string) {
  await api.installReset(machine);
  stopInstallView();
  installing = false;
  await refreshMachine();
}

/** An install that stopped with an error: back to the wizard with what was filled in. */
async function installRetry(machine: string) {
  await api.installReset(machine);
  stopInstallView();
  installing = false;
  await loadMachines();
  await refreshMachine();
  await retrySetup(machine);
}

async function run(action: MachineAction) {
  const id = selectedMachine();
  if (actions.has(id)) return;
  actions.set(id, action);
  actionError = "";
  render();
  try {
    await api.machineAction(action, id);
  } catch (e) {
    // The error belongs to the machine it happened on.
    if (id === selectedMachine()) actionError = errorText(e);
  } finally {
    actions.delete(id);
  }
  await refreshMachine();
  // A machine that was paused kept the old time.
  if (action === "unpause" && actionError === "" && id === selectedMachine()) void syncClock("the machine was resumed");
}

/** Runs a button that starts a viewer, showing what went wrong in the page. */
async function viewer(open: () => Promise<void>) {
  actionError = "";
  try {
    await open();
  } catch (e) {
    actionError = errorText(e);
  }
  render();
}

export function startMachinePage() {
  $("power").addEventListener("click", () => {
    const action = powerAction(status);
    if (action) void run(action);
  });
  $("machine-start").addEventListener("click", () => void run("start"));
  $("machine-stop").addEventListener("click", () => void run("stop"));
  $("machine-restart").addEventListener("click", () => void run("restart"));
  $("machine-pause").addEventListener("click", (e) => void run((e.currentTarget as HTMLElement).dataset.action as MachineAction));

  $("machine-desktop").addEventListener("click", () => void viewer(api.openDesktop));
  $("machine-browser").addEventListener("click", () => void viewer(api.openBrowserView));

  render();
  startLive(() => status.state, render);
  void loadOptions().then(render);
  void refreshMachine();
  setInterval(() => {
    if (!document.hidden) void refreshMachine();
  }, POLL_MS);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void refreshMachine();
  });
}
