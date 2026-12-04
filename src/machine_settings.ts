// Settings → Machine: the container program for new machines, CPU cores, memory and starting the machine at sign-in.
import { api, errorText, selectedMachine, type EngineId, type HostResources, type InstalledEngine, type MachineConfig } from "./api";
import { askChange } from "./machine_change";
import { saveSettings, settings } from "./prefs";
import { engineName, loadOptions } from "./options";
import { el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function numberInput(id: string, value: number, min: number, max: number): HTMLInputElement {
  const input = el("input");
  input.type = "number";
  input.id = id;
  input.min = String(min);
  input.max = String(max);
  input.step = "1";
  input.value = String(value);
  input.className = "narrow";
  return input;
}

/** A row whose name is a label for `control`. */
function labelled(title: string, description: string, control: HTMLElement): HTMLDivElement {
  const r = row(title, description);
  const label = r.querySelector(".title")!;
  const l = el("label", "title", title);
  l.htmlFor = control.id;
  label.replaceWith(l);
  r.append(control);
  return r;
}

function switchInput(id: string, on: boolean): HTMLInputElement {
  const box = el("input", "switch");
  box.type = "checkbox";
  box.id = id;
  box.setAttribute("role", "switch");
  box.checked = on;
  return box;
}

/** The program a new Windows machine is made with: only the ones this computer has are offered. */
function engineRow(installed: InstalledEngine[], known: [EngineId, string][]): HTMLElement {
  if (installed.length === 0) return row("Container program", "Neither Podman nor Docker was found on this computer");
  const select = el("select");
  select.id = "machine-engine";
  if (!settings.engine && installed.length > 1) {
    const none = el("option", "", "Choose…");
    none.value = "";
    none.disabled = true;
    none.selected = true;
    select.append(none);
  }
  const saved = settings.engine as EngineId | "";
  const offered: [EngineId, string][] = installed.map((e) => [e.id, `${e.name} ${e.version}`]);
  // A program picked earlier that is gone now stays in the list, so the choice is not silently changed.
  if (saved && !installed.some((e) => e.id === saved)) offered.push([saved, `${engineName(saved)} (not found)`]);
  for (const [id, text] of offered) {
    const o = el("option", "", text);
    o.value = id;
    select.append(o);
  }
  select.value = saved || (installed.length === 1 ? installed[0].id : "");
  const missing = known.filter(([id]) => !installed.some((e) => e.id === id)).map(([, name]) => name);
  const note = missing.length > 0 ? `. ${missing.join(" and ")} ${missing.length === 1 ? "was" : "were"} not found on this computer` : "";
  const r = labelled("Container program", `The program that runs the Windows container of a machine set up from now on. A machine keeps the program it was made with${note}`, select);
  const problem = el("span", "block error");
  problem.hidden = true;
  r.querySelector(".label")!.append(problem);
  select.addEventListener("change", async () => {
    const failed = await saveSettings({ engine: select.value as EngineId });
    problem.textContent = failed ?? "";
    problem.hidden = failed === null;
  });
  return r;
}

export async function renderMachineSettings() {
  const box = $("machine-settings");
  const id = selectedMachine();
  let cfg: MachineConfig | null;
  try {
    cfg = await api.machineConfig(id);
  } catch (e) {
    box.replaceChildren(row("Windows machine", errorText(e)));
    return;
  }
  const known = (await loadOptions().catch(() => null))?.engines ?? [];
  const rows: HTMLElement[] = [engineRow(await api.containerEngines().catch(() => []), known)];
  if (cfg) {
    const machine = cfg;
    const host: HostResources = await api.hostResources().catch(() => ({ threads: 128, ram_gb: 2048 }));
    const cpu = numberInput("machine-cpu", machine.cpu_cores, 1, Math.max(host.threads, machine.cpu_cores));
    const ram = numberInput("machine-ram", machine.ram_gb, 2, Math.max(host.ram_gb, machine.ram_gb, 2));
    const confirm = el("div", "confirm");
    confirm.hidden = true;
    const apply = el("button", "btn", "Apply…");
    apply.type = "button";
    const check = () => {
      // The question was about the old numbers.
      confirm.hidden = true;
      const c = Number(cpu.value);
      const r = Number(ram.value);
      const valid = Number.isInteger(c) && Number.isInteger(r) && cpu.checkValidity() && ram.checkValidity();
      apply.disabled = !valid || (c === machine.cpu_cores && r === machine.ram_gb);
    };
    cpu.addEventListener("input", check);
    ram.addEventListener("input", check);
    check();
    apply.addEventListener("click", () => {
      askChange(confirm, machine, { cpu_cores: Number(cpu.value), ram_gb: Number(ram.value) }, `Give Windows ${cpu.value} CPU cores and ${ram.value} GB of memory?`, () => void renderMachineSettings());
    });
    rows.push(
      labelled("CPU cores", `Of ${host.threads} on this computer. Changing this makes ${machine.name} again`, cpu),
      labelled("Memory (GB)", `Of ${host.ram_gb} GB on this computer. At least 2; 4 or more is better`, ram),
    );
    const applyRow = el("div", "row");
    applyRow.append(el("div", "label"), apply);
    rows.push(applyRow, confirm);
  } else {
    rows.push(row("Windows machine", "CPU cores and memory can be changed once Windows is set up"));
  }

  const autostart = switchInput("autostart", await api.getAutostart().catch(() => false));
  const problem = el("span", "block error");
  problem.hidden = true;
  autostart.addEventListener("change", async () => {
    problem.hidden = true;
    try {
      await api.setAutostart(autostart.checked);
    } catch (e) {
      autostart.checked = !autostart.checked;
      problem.textContent = errorText(e);
      problem.hidden = false;
    }
  });
  const start = labelled(
    "Start with my session",
    "Starts the Windows machine that is picked at the top when you sign in to your desktop. Nothing opens on screen",
    autostart,
  );
  start.querySelector(".label")!.append(problem);
  rows.push(start);
  // Another machine was picked while this was read: its own settings are being drawn.
  if (id !== selectedMachine()) return;
  box.replaceChildren(...rows);
}
