// Settings → WinApps: the winapps.conf file the command-line WinApps reads.
import { api, errorText, selectedMachine, type Change, type WinappsConf } from "./api";
import { currentMachine } from "./machines";
import { el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const NAMES: [key: string, name: string][] = [
  ["RDP_USER", "Windows user"],
  ["RDP_IP", "Address"],
  ["RDP_PORT", "Port"],
  ["WAFLAVOR", "Back end"],
  ["RDP_SCALE", "Display scale"],
  ["RDP_FLAGS", "FreeRDP options"],
  ["FREERDP_COMMAND", "FreeRDP command"],
];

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
  const rows: HTMLElement[] = [row("winapps.conf", conf.path, conf.exists ? "Found" : "Not found")];
  for (const [key, name] of NAMES) {
    const value = conf.values[key];
    if (value !== undefined) rows.push(row(name, key, value));
  }
  if (conf.exists) rows.push(row("Windows password", "RDP_PASS", conf.has_password ? "Saved in the file" : "Not set"));
  rows.push(...(await syncRows(conf)));
  box.replaceChildren(...rows);
}
