// The Windows machines: the list, which one the pages work with, and the
// picker in the top bar (shown once there is more than one).
import { api, selectedMachine, setSelectedMachine, type InstallStatus, type MachineConfig } from "./api";
import { saveSettings, settings, settingsLoaded } from "./prefs";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let machines: MachineConfig[] = [];
let installs: InstallStatus[] = [];
const listeners: (() => void)[] = [];

/** Every machine that is set up, by name. */
export const machineList = (): MachineConfig[] => machines;

/** The installs of this run of the app (running, stopped with an error, or finished and not yet looked at). */
export const installList = (): InstallStatus[] => installs;

/** The install of the machine `id`, if there is one to show. */
export const installOf = (id: string): InstallStatus | null => installs.find((i) => i.machine === id) ?? null;

/** The installs of machines that are not set up yet: running, or stopped with an error (a finished one is a machine already). */
export const unfinishedInstalls = (): InstallStatus[] => installs.filter((i) => i.machine !== null && !i.done && !machines.some((m) => m.id === i.machine));

/** The names of every machine, set up or installing (a new machine must have another). */
export const machineNames = (): string[] => [...machines.map((m) => m.name), ...unfinishedInstalls().map((i) => i.name)];

/** The machine the pages work with, or null when there is none. */
export const currentMachine = (): MachineConfig | null => machines.find((m) => m.id === selectedMachine()) ?? null;

/** Calls `fn` each time another machine becomes the one the pages work with, or the last one is gone. */
export function onMachinePicked(fn: () => void) {
  listeners.push(fn);
}

/** The first of `wanted` that is one of `ids`, else the first of `ids`, else none (""). */
export function chooseMachine(ids: string[], ...wanted: string[]): string {
  return wanted.find((id) => id !== "" && ids.includes(id)) ?? ids[0] ?? "";
}

/** `wanted`, or `wanted 2`, `wanted 3`... when another machine already has that name (ignoring capitals). */
export function suggestName(wanted: string, taken: string[]): string {
  const used = new Set(taken.map((t) => t.trim().toLowerCase()));
  let name = wanted;
  for (let n = 2; used.has(name.toLowerCase()); n++) name = `${wanted} ${n}`;
  return name;
}

/** The name the picker shows. Two machines with the same name (one was renamed by hand) still differ by their id. */
export function pickerLabel(machine: MachineConfig, all: MachineConfig[]): string {
  return all.some((m) => m.id !== machine.id && m.name === machine.name) ? `${machine.name} (${machine.id})` : machine.name;
}

/** What the picker says about an install that is not a machine yet. */
export function installLabel(i: InstallStatus): string {
  return `${i.name} (${i.error ? "install stopped" : "installing"})`;
}

function renderPicker() {
  const picker = $<HTMLSelectElement>("machine-picker");
  const waiting = unfinishedInstalls();
  picker.hidden = machines.length + waiting.length < 2;
  const option = (value: string, text: string) => {
    const o = document.createElement("option");
    o.value = value;
    o.textContent = text;
    return o;
  };
  picker.replaceChildren(...machines.map((m) => option(m.id, pickerLabel(m, machines))), ...waiting.map((i) => option(i.machine!, installLabel(i))));
  picker.value = selectedMachine();
}

/** Makes `id` the picked machine, tells the pages when that changed it. Returns whether it changed. */
function apply(id: string): boolean {
  if (id === selectedMachine()) return false;
  setSelectedMachine(id);
  for (const fn of listeners) fn();
  return true;
}

/**
 * Reads the list of machines again. The picked machine stays picked while it
 * exists; otherwise the one saved in the settings, else the first. Returns
 * whether the picked machine changed (the pages were told).
 */
export async function loadMachines(): Promise<boolean> {
  // The machine picked last time is in the settings: not before they are read.
  await settingsLoaded;
  try {
    machines = await api.machines();
  } catch {
    // The list stays as it was; the page that needs the machine shows why it cannot be read.
    return false;
  }
  installs = await api.installs().catch(() => installs);
  const changed = apply(chooseMachine([...machines.map((m) => m.id), ...unfinishedInstalls().map((i) => i.machine!)], selectedMachine(), settings.machine));
  renderPicker();
  // Remember a pick that was made for the person (the first machine), so the next start opens it too.
  if (changed && selectedMachine() !== "" && settings.machine !== selectedMachine()) void saveSettings({ machine: selectedMachine() });
  return changed;
}

/** The person picks a machine in the top bar. */
export async function pickMachine(id: string) {
  if (!(machines.some((m) => m.id === id) || unfinishedInstalls().some((i) => i.machine === id)) || id === selectedMachine()) return;
  apply(id);
  renderPicker();
  await saveSettings({ machine: id });
}

export function startMachinePicker() {
  $<HTMLSelectElement>("machine-picker").addEventListener("change", (e) => void pickMachine((e.target as HTMLSelectElement).value));
}
