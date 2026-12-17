// Settings → WinApps: the winapps.conf file the command-line WinApps reads.
import { api, errorText, selectedMachine, type Change, type WinappsConf } from "./api";
import { saveConf } from "./conf";
import { currentMachine } from "./machines";
import { el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** What follows the Windows machine: shown here, written by "Update…" below. */
const MACHINE: [key: string, name: string][] = [
  ["RDP_USER", "Windows user"],
  ["RDP_IP", "Address"],
  ["RDP_PORT", "Port"],
  ["WAFLAVOR", "Back end"],
];

interface Field {
  key: string;
  name: string;
  hint: string;
  /** What WinApps uses when the line is not in the file. */
  fallback: string;
  /** A choice between these values; free text when missing. */
  choices?: string[];
  numeric?: boolean;
}

/** The settings of the command-line WinApps that are edited here. The scaling and the FreeRDP arguments, which this app uses too, are in Display and Remote Desktop. */
const FIELDS: Field[] = [
  { key: "RDP_DOMAIN", name: "Windows domain", hint: "Leave empty unless the Windows machine is joined to a domain", fallback: "" },
  { key: "VM_NAME", name: "Virtual machine name", hint: "Only for a libvirt virtual machine: its name", fallback: "RDPWindows" },
  { key: "RDP_DESKTOP_SCALE", name: "Desktop scaling", hint: "How large \"winapps windows\" is drawn: inherit (the same as the apps), or 100 to 500", fallback: "inherit" },
  { key: "REMOVABLE_MEDIA", name: "Removable media folder", hint: "Where removable drives are mounted on this computer", fallback: "/run/media" },
  { key: "FREERDP_COMMAND", name: "FreeRDP command", hint: "The program that runs FreeRDP. Empty lets WinApps find it", fallback: "" },
  { key: "DEBUG", name: "Log", hint: "Whether WinApps writes ~/.local/share/winapps/winapps.log", fallback: "true", choices: ["true", "false"] },
  { key: "AUTOPAUSE", name: "Pause Windows when idle", hint: "Pauses the machine when no app is open. Does not work with a machine set to manual", fallback: "off", choices: ["on", "off"] },
  { key: "AUTOPAUSE_TIME", name: "Idle time before pausing", hint: "Seconds, at least 20", fallback: "300", numeric: true },
  { key: "PORT_TIMEOUT", name: "Port check timeout", hint: "Seconds to wait for the Remote Desktop port of Windows", fallback: "5", numeric: true },
  { key: "RDP_TIMEOUT", name: "Connection test timeout", hint: "Seconds to wait when testing the first Remote Desktop connection", fallback: "30", numeric: true },
  { key: "APP_SCAN_TIMEOUT", name: "App scan timeout", hint: "Seconds to wait for the scan of the installed apps", fallback: "60", numeric: true },
  { key: "BOOT_TIMEOUT", name: "Boot timeout", hint: "Seconds to wait for Windows to start before an app is opened", fallback: "120", numeric: true },
  { key: "HIDEF", name: "High-definition app windows", hint: "Turning it off can fix maximised windows that are misplaced", fallback: "on", choices: ["on", "off"] },
];

/** A row to change one setting of the file. An empty box (or "Not set") takes the line out, so WinApps uses its own value. */
function fieldRow(f: Field, value: string): HTMLElement {
  const r = row(f.name, `${f.hint}. Kept in winapps.conf as ${f.key}`);
  let control: HTMLInputElement | HTMLSelectElement;
  if (f.choices) {
    const select = el("select");
    for (const [v, text] of [["", `Not set (${f.fallback})`], ...f.choices.map((c) => [c, c])]) {
      const o = el("option", "", text);
      o.value = v;
      select.append(o);
    }
    select.value = value;
    control = select;
  } else {
    const input = el("input");
    input.type = "text";
    input.value = value;
    input.placeholder = f.fallback;
    input.autocomplete = "off";
    input.spellcheck = false;
    input.className = f.numeric ? "narrow" : "wide";
    control = input;
  }
  control.setAttribute("aria-label", f.name);
  const problem = el("span", "block error");
  problem.hidden = true;
  r.querySelector(".label")!.append(problem);
  control.addEventListener("change", async () => {
    const failed = await saveConf({ [f.key]: control.value });
    problem.textContent = failed ?? "";
    problem.hidden = failed === null;
    if (failed === null) await renderWinapps();
  });
  r.append(control);
  return r;
}

function describeChange(c: Change): string {
  return c.from === null ? `${c.key}: add "${c.to}"` : `${c.key}: "${c.from}" becomes "${c.to}"`;
}

/** The row that offers to bring winapps.conf in step with the picked machine, and the box that asks first. */
async function syncRows(conf: WinappsConf): Promise<HTMLElement[]> {
  const machine = selectedMachine();
  const name = currentMachine()?.name;
  const r = row(
    name ? `Point it at ${name}` : "Keep in step with this machine",
    "The command-line WinApps reads one machine from this file. This writes the machine's user, address, port and back end (Podman or Docker) into it",
  );
  const button = el("button", "btn", "Update…");
  button.type = "button";
  const output = el("div", "confirm");
  output.hidden = true;
  r.append(button);

  let changes: Change[] | null = null;
  try {
    changes = await api.previewWinappsSync(machine);
  } catch (e) {
    button.disabled = true;
    r.querySelector(".label")!.append(el("span", "block", errorText(e)));
  }
  if (changes && changes.length === 0) {
    button.disabled = true;
    button.textContent = "Up to date";
  }

  button.addEventListener("click", async () => {
    const fresh = await api.previewWinappsSync(machine).catch(() => [] as Change[]);
    if (fresh.length === 0) return;
    output.replaceChildren();
    output.append(el("p", "", "This changes these lines in winapps.conf:"));
    const list = el("ul");
    for (const c of fresh) list.append(el("li", "", describeChange(c)));
    output.append(list);
    output.append(
      el(
        "p",
        "muted",
        conf.exists
          ? "Nothing else in the file changes. The first time, a copy of the original is saved next to it as winapps.conf.wam-backup."
          : "The file does not exist yet, so it is created (readable by you only).",
      ),
    );
    const actions = el("div", "actions");
    const apply = el("button", "btn primary", "Update winapps.conf");
    apply.type = "button";
    const cancel = el("button", "btn", "Cancel");
    cancel.type = "button";
    actions.append(apply, cancel);
    output.append(actions);
    output.hidden = false;
    cancel.addEventListener("click", () => (output.hidden = true));
    apply.addEventListener("click", async () => {
      apply.disabled = true;
      try {
        await api.syncWinappsConf(machine);
        await renderWinapps();
      } catch (e) {
        output.append(el("p", "error", `Could not update the file: ${errorText(e)}`));
        apply.disabled = false;
      }
    });
  });
  return [r, output];
}

export async function renderWinapps() {
  const box = $("winapps-rows");
  let conf: WinappsConf;
  try {
    conf = await api.winappsConf();
  } catch (e) {
    box.replaceChildren(row("winapps.conf", errorText(e)));
    return;
  }
  const rows: HTMLElement[] = [
    row(
      "winapps.conf",
      conf.exists
        ? "The settings below are the ones in this file. A change here is written to it, and a change made to the file by hand shows here the next time this page is opened"
        : "The file is created when a setting here is changed, or when the machine is pointed at below",
      conf.exists ? conf.path : `${conf.path} (not found)`,
    ),
  ];
  for (const [key, name] of MACHINE) {
    const value = conf.values[key];
    if (value !== undefined) rows.push(row(name, key, value));
  }
  if (conf.exists) rows.push(row("Windows password", "RDP_PASS", conf.has_password ? "Saved in the file" : "Not set"));
  rows.push(...(await syncRows(conf)));
  for (const f of FIELDS) rows.push(fieldRow(f, conf.values[f.key] ?? ""));
  box.replaceChildren(...rows);
}
