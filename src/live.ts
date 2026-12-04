// What the running machine reports every few seconds (CPU, memory, disk, whether
// the WinApps service answers, whether someone is signed in), kept as a short
// history for the charts, plus a list of what happened and when.
import { api, errorText, selectedMachine, type Live, type MachineInfo, type MachineState, type Metrics } from "./api";

export interface Sample {
  cpu: number;
  ram: number;
  disk: number;
}

export interface Event {
  time: Date;
  text: string;
}

/** Samples kept: five seconds apart, so this is ten minutes. */
export const HISTORY_SLOTS = 120;
const POLL_MS = 5000;
const EVENTS_KEPT = 60;
/// A gap this long between two ticks means the computer slept.
const SLEEP_GAP_MS = 30_000;

let live: Live | null = null;
let info: MachineInfo | null = null;
let history: Sample[] = [];
let events: Event[] = [];
let lastState: MachineState | null = null;
let lastTick = Date.now();
let busy = false;
let onChange: () => void = () => {};
/** The WinApps service was found to differ from the one this app carries; asked once per start of the machine. */
let outdatedOffered = false;
let onOutdated: () => void = () => {};

export const getLive = () => live;
export const getInfo = () => info;
export const getHistory = () => history;
export const getEvents = () => events;

/** Calls `fn` once each time the machine comes up with a WinApps service that should be updated. */
export function onGuestOutdated(fn: () => void) {
  onOutdated = fn;
}

/** Forgets what was read about the machine, so the next tick reads it again. */
export function reloadInfo() {
  info = null;
}

/** Forgets what was read about the machine that was shown, when another one is picked. */
export function resetLive() {
  live = null;
  info = null;
  history = [];
  events = [];
  lastState = null;
  outdatedOffered = false;
}

export function note(text: string) {
  events = [{ time: new Date(), text }, ...events].slice(0, EVENTS_KEPT);
}

const STATE_EVENT: Partial<Record<MachineState, string>> = {
  running: "Windows is running",
  paused: "Windows was paused",
  stopped: "Windows stopped",
  failed: "Windows stopped with an error",
  created: "The machine was created",
};

/** Called with every state the machine is seen in; records the changes. */
export function noteState(state: MachineState) {
  if (state === lastState) return;
  const text = STATE_EVENT[state];
  // The first state seen after the app opens is not something that happened.
  if (lastState !== null && text) note(text);
  if (state !== "running") {
    live = null;
    if (state !== "paused") {
      info = null;
      outdatedOffered = false;
    }
  }
  lastState = state;
}

function sample(m: Metrics): Sample {
  return { cpu: m.cpu_percent, ram: m.ram_total_mb > 0 ? (m.ram_used_mb / m.ram_total_mb) * 100 : 0, disk: m.disk_total_gb > 0 ? (m.disk_used_gb / m.disk_total_gb) * 100 : 0 };
}

async function pull() {
  const id = selectedMachine();
  let next: Live;
  try {
    next = await api.machineLive(id);
  } catch {
    return;
  }
  // Another machine was picked while this one was asked: its numbers are not the shown machine's.
  if (id !== selectedMachine()) return;
  if (live !== null && next.guest_online !== live.guest_online) note(next.guest_online ? "The WinApps service answered" : "The WinApps service stopped answering");
  if (live !== null && next.rdp_connected !== null && live.rdp_connected !== null && next.rdp_connected !== live.rdp_connected) {
    note(next.rdp_connected ? "A Remote Desktop session connected" : "The Remote Desktop session ended");
  }
  if (live === null && next.guest_online) note("The WinApps service answered");
  live = next;
  if (next.metrics) history = [...history, sample(next.metrics)].slice(-HISTORY_SLOTS);
  if (next.guest_online && !info) {
    try {
      const read = await api.machineInfo(id);
      if (id === selectedMachine()) info = read;
    } catch (e) {
      if (id === selectedMachine()) note(`Could not read the machine's details: ${errorText(e)}`);
    }
    if (id === selectedMachine() && info?.guest_current === false && !outdatedOffered) {
      outdatedOffered = true;
      onOutdated();
    }
  }
}

/** Sets Windows' clock from its time source, and says so. */
export async function syncClock(reason: string) {
  const id = selectedMachine();
  try {
    const set = await api.syncClock(id);
    if (set && id === selectedMachine()) note(`The Windows clock was set (${reason})`);
  } catch (e) {
    if (id === selectedMachine()) note(`The Windows clock could not be set: ${errorText(e)}`);
  }
  onChange();
}

/** Starts asking the running machine for its numbers. `state` says how the machine stands now. */
export function startLive(state: () => MachineState, changed: () => void) {
  onChange = changed;
  const tick = async () => {
    const now = Date.now();
    const slept = now - lastTick > SLEEP_GAP_MS;
    lastTick = now;
    if (busy || document.hidden) return;
    busy = true;
    try {
      if (state() === "running") {
        await pull();
        if (slept && live?.guest_online) await syncClock("the computer woke up");
      }
    } finally {
      busy = false;
    }
    changed();
  };
  window.setInterval(() => void tick(), POLL_MS);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void tick();
  });
}
