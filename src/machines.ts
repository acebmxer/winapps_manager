// The Windows machines: the list, which one the pages work with, and the
// picker in the top bar (shown once there is more than one).
import { api, selectedMachine, setSelectedMachine, type MachineConfig } from "./api";
import { saveSettings, settings, settingsLoaded } from "./prefs";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let machines: MachineConfig[] = [];
const listeners: (() => void)[] = [];

/** Every machine, by name. */
export const machineList = (): MachineConfig[] => machines;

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

function renderPicker() {
  const picker = $<HTMLSelectElement>("machine-picker");
  picker.hidden = machines.length < 2;
  picker.replaceChildren(
    ...machines.map((m) => {
      const option = document.createElement("option");
      option.value = m.id;
      option.textContent = pickerLabel(m, machines);
      return option;
    }),
  );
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
  const changed = apply(chooseMachine(machines.map((m) => m.id), selectedMachine(), settings.machine));
  renderPicker();
  // Remember a pick that was made for the person (the first machine), so the next start opens it too.
  if (changed && selectedMachine() !== "" && settings.machine !== selectedMachine()) void saveSettings({ machine: selectedMachine() });
  return changed;
}

/** The person picks a machine in the top bar. */
export async function pickMachine(id: string) {
  if (!machines.some((m) => m.id === id) || id === selectedMachine()) return;
  apply(id);
  renderPicker();
  await saveSettings({ machine: id });
}

export function startMachinePicker() {
  $<HTMLSelectElement>("machine-picker").addEventListener("change", (e) => void pickMachine((e.target as HTMLSelectElement).value));
}
