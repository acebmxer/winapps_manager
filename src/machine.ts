// The Windows machine: the state chip and power button in the top bar, and the
// Machine page. The state comes from Podman every few seconds.
import { api, errorText, type MachineAction, type MachineConfig, type MachineState, type MachineStatus } from "./api";
import { row } from "./ui";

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
  "no-podman": "Podman missing",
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
  "no-podman": "bad",
};

const WORKING_TEXT: Record<MachineAction, string> = {
  start: "Starting Windows…",
  stop: "Stopping Windows… this can take up to two minutes",
  restart: "Restarting Windows…",
  pause: "Pausing Windows…",
  unpause: "Resuming Windows…",
};

const EDITION_NAME: Record<string, string> = {
  "11": "Windows 11 Pro",
  "11l": "Windows 11 LTSC",
  "11e": "Windows 11 Enterprise",
  "10": "Windows 10 Pro",
  "10l": "Windows 10 LTSC",
  "10e": "Windows 10 Enterprise",
};

const POLL_MS = 5000;

let status: MachineStatus = { state: "none", exit_code: null, detail: "" };
let config: MachineConfig | null = null;
/** The action running right now, if any. */
let working: MachineAction | null = null;
let actionError = "";

/** The states in which a container exists that belongs to this app. */
function hasMachine(s: MachineStatus): boolean {
  return ["created", "running", "paused", "stopped", "busy"].includes(s.state) || (s.state === "failed" && s.exit_code !== null);
}

/** The one action the power button does in this state, or null when it does nothing. */
function powerAction(s: MachineStatus): MachineAction | null {
  if (working) return null;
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
  const text = working ? WORKING_TEXT[working].split("…")[0] + "…" : STATE_TEXT[status.state];
  $("state-text").textContent = text;
  setDot($("state").querySelector(".dot")!, working ? "warn" : STATE_DOT[status.state]);

  const power = $<HTMLButtonElement>("power");
  const action = powerAction(status);
  power.disabled = action === null;
  const label = action ? POWER_LABEL[action] : working ? WORKING_TEXT[working] : status.state === "none" ? "There is no Windows machine yet" : STATE_TEXT[status.state];
  power.setAttribute("aria-label", label);
  power.title = label;
  power.dataset.action = action ?? "";
}

function renderEmpty() {
  let title = "No Windows machine yet";
  let text = "Once Windows is set up, you start, stop and watch it from here.";
  if (status.state === "no-podman") {
    title = "Podman is not installed";
    text = "WinApps-Manager runs Windows in a Podman container. The Setup page shows how to install it.";
  } else if (status.state === "foreign" || (status.state === "failed" && status.exit_code === null)) {
    title = status.state === "foreign" ? "The machine's name is taken" : "Podman did not answer";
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
    ["Windows", `${EDITION_NAME[c.edition] ?? c.edition}, ${c.language}`],
    ["User", c.username],
    ["Processor", `${c.cpu_cores} cores`],
    ["Memory", `${c.ram_gb} GB`],
    ["Disk", `${c.disk_gb} GB`],
    ["Install folder", c.install_dir],
    ["Remote Desktop port", `127.0.0.1:${c.rdp_port}`],
    ["Browser view port", `127.0.0.1:${c.web_port}`],
    ["Home folder shared", c.share_home ? "Yes" : "No"],
  ];
  for (const [name, value] of rows) box.append(row(name, undefined, value));
}

function renderPage() {
  const show = hasMachine(status);
  $("machine-empty").hidden = show;
  $("machine-view").hidden = !show;
  if (!show) {
    renderEmpty();
    return;
  }
  setDot($("machine-dot"), working ? "warn" : STATE_DOT[status.state]);
  $("machine-title").textContent = working ? WORKING_TEXT[working] : STATE_TEXT[status.state];
  const sub = $("machine-sub");
  if (status.state === "failed") {
    sub.textContent = `Windows stopped with code ${status.exit_code}. ${status.detail}`.trim();
  } else {
    sub.textContent = config ? `${EDITION_NAME[config.edition] ?? config.edition} in the Podman container "winapps-manager"` : "";
  }

  const idle = !working;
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

  const error = $("machine-error");
  error.textContent = actionError;
  error.hidden = actionError === "";
  renderDetails();
}

function render() {
  renderBar();
  renderPage();
}

export async function refreshMachine() {
  if (working) return;
  try {
    const [next, saved] = await Promise.all([api.machineStatus(), api.machineConfig().catch(() => null)]);
    status = next;
    config = saved;
  } catch (e) {
    status = { state: "failed", exit_code: null, detail: errorText(e) };
  }
  render();
}

async function run(action: MachineAction) {
  if (working) return;
  working = action;
  actionError = "";
  render();
  try {
    await api.machineAction(action);
  } catch (e) {
    actionError = errorText(e);
  } finally {
    working = null;
  }
  await refreshMachine();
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

  render();
  void refreshMachine();
  setInterval(() => {
    if (!document.hidden) void refreshMachine();
  }, POLL_MS);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void refreshMachine();
  });
}
