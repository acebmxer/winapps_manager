// The Devices page: the folder shared with Windows, smart cards and USB devices.
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, selectedMachine, type MachineConfig, type UsbRow, type UsbView } from "./api";
import { askChange } from "./machine_change";
import { machineExists } from "./machine";
import { settings, onSettings } from "./prefs";
import { el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** How often the USB list is read again while the page is open, so plugging a device in or out shows. */
const POLL_MS = 3000;

let config: MachineConfig | null = null;
/** A box asking to make a change is open: the page is not redrawn under it. */
let asking = false;

function switchInput(on: boolean, label: string): HTMLInputElement {
  const box = el("input", "switch");
  box.type = "checkbox";
  box.checked = on;
  box.setAttribute("role", "switch");
  box.setAttribute("aria-label", label);
  return box;
}

// ---- Shared folder ---------------------------------------------------------------

async function chooseFolder(): Promise<string | null> {
  const r = await open({ directory: true, multiple: false, title: "Choose the folder to share with Windows" });
  return typeof r === "string" ? r : null;
}

function renderShare(cfg: MachineConfig) {
  const box = $("devices-share");
  const confirm = el("div", "confirm");
  confirm.hidden = true;
  const ask = (patch: { share_dir: string | null }, what: string) => {
    asking = true;
    askChange(confirm, cfg, patch, what, () => {
      asking = false;
      void refresh();
    });
  };

  const on = switchInput(cfg.share_dir !== null, "Share a folder with Windows");
  const share = row("Share a folder with Windows", cfg.share_dir ? "Windows sees it as \\\\host.lan\\Data" : "Off");
  share.append(on);
  on.addEventListener("change", async () => {
    if (!on.checked) return ask({ share_dir: null }, "Stop sharing the folder with Windows?");
    const dir = await chooseFolder();
    if (dir === null) on.checked = false;
    else ask({ share_dir: dir }, `Share ${dir} with Windows?`);
  });
  const rows: HTMLElement[] = [share];
  if (cfg.share_dir) {
    const folder = row("Folder", cfg.share_dir);
    const change = el("button", "btn", "Change…");
    change.type = "button";
    change.addEventListener("click", async () => {
      const dir = await chooseFolder();
      if (dir !== null && dir !== cfg.share_dir) ask({ share_dir: dir }, `Share ${dir} with Windows instead?`);
    });
    folder.append(change);
    rows.push(folder);
  }
  rows.push(confirm);
  box.replaceChildren(...rows);
}

// ---- Smart card ------------------------------------------------------------------

/** Says whether the smart card service runs on this computer (it is the reader's door). */
async function smartcardNote() {
  const note = $("smartcard-note");
  note.textContent = (await api.smartcardService().catch(() => false))
    ? "The smart card service (pcscd) is running on this computer"
    : "The smart card service (pcscd) is not running on this computer, so no card will be found. Install it and start it with your package manager";
}

// ---- USB devices -----------------------------------------------------------------

function hex(n: number): string {
  return n.toString(16).padStart(4, "0");
}

function usbDescription(d: UsbRow): string {
  const id = `${hex(d.vendor_id)}:${hex(d.product_id)}`;
  if (!d.plugged) return `${id} · Not plugged in. It goes to Windows when you plug it in`;
  if (!d.allowed) return `${id} · This computer does not let you use it yet`;
  return `${id} · ${d.in_windows ? "In Windows" : "Available"}`;
}

/** The one command that gives this user the right to open the device. */
function allowCommand(d: UsbRow, file: string): string {
  return `echo '${d.rule}' | sudo tee -a ${file} && sudo udevadm control --reload && sudo udevadm trigger`;
}

function usbRow(d: UsbRow, view: UsbView, error: HTMLElement): HTMLElement[] {
  const r = row(d.name, usbDescription(d));
  if (!d.allowed) {
    const confirm = el("div", "confirm");
    confirm.hidden = true;
    const button = el("button", "btn", "Allow access…");
    button.type = "button";
    r.append(button);
    button.addEventListener("click", () => {
      if (!confirm.hidden) {
        confirm.hidden = true;
        asking = false;
        return;
      }
      asking = true;
      const command = allowCommand(d, view.rule_file);
      const code = el("pre", "log", command);
      const copy = el("button", "btn", "Copy the command");
      copy.type = "button";
      copy.addEventListener("click", () => void navigator.clipboard.writeText(command).then(() => (copy.textContent = "Copied")));
      confirm.replaceChildren(
        el("p", "", "Windows can only use a device that this computer lets you open. This one is not set up for that."),
        el("p", "muted", "Run this once, in a terminal on this computer (it asks for your password). Then unplug the device and plug it in again."),
        code,
        copy,
      );
      confirm.hidden = false;
    });
    return [r, confirm];
  }
  const on = switchInput(d.in_windows, `Give ${d.name} to Windows`);
  on.addEventListener("change", async () => {
    on.disabled = true;
    error.hidden = true;
    try {
      await api.usbSet(d, on.checked, selectedMachine());
    } catch (e) {
      on.checked = !on.checked;
      error.textContent = errorText(e);
      error.hidden = false;
    }
    on.disabled = false;
    void refresh();
  });
  r.append(on);
  return [r];
}

function renderUsb(cfg: MachineConfig, view: UsbView | null) {
  const box = $("devices-usb");
  if (!view?.enabled) {
    const r = row("Pass USB devices to Windows", settings.experimental ? "Off for this machine" : "An experimental feature: turn on \"Experimental features\" in Settings → Advanced first");
    const turnOn = el("button", "btn", "Turn on…");
    turnOn.type = "button";
    turnOn.disabled = !settings.experimental;
    r.append(turnOn);
    const confirm = el("div", "confirm");
    confirm.hidden = true;
    turnOn.addEventListener("click", () => {
      asking = true;
      askChange(confirm, cfg, { usb_passthrough: true }, "Turn on USB devices for this machine?", () => {
        asking = false;
        void refresh();
      });
    });
    box.replaceChildren(r, confirm);
    return;
  }
  const error = el("p", "error");
  error.hidden = true;
  error.setAttribute("role", "alert");
  const rows: HTMLElement[] = [];
  for (const d of view.devices) rows.push(...usbRow(d, view, error));
  if (view.devices.length === 0) rows.push(row("No USB devices found", "Devices that are plugged into this computer are listed here"));
  const off = row("Turn USB devices off", view.running ? "Makes the machine again, so Windows restarts" : "Makes the machine again");
  const turnOff = el("button", "btn", "Turn off…");
  turnOff.type = "button";
  off.append(turnOff);
  const confirm = el("div", "confirm");
  confirm.hidden = true;
  turnOff.addEventListener("click", () => {
    asking = true;
    askChange(confirm, cfg, { usb_passthrough: false }, "Turn off USB devices for this machine?", () => {
      asking = false;
      void refresh();
    });
  });
  const note = el("div", "confirm");
  note.append(el("p", "muted", "A device you give to Windows is remembered, and goes back to Windows each time the machine starts and the device is plugged in."));
  note.append(error);
  rows.push(off, confirm, note);
  box.replaceChildren(...rows);
}

// ---- The page --------------------------------------------------------------------

async function refresh(full = true) {
  const empty = $("devices-empty");
  const view = $("devices-view");
  if (!machineExists()) {
    empty.hidden = false;
    view.hidden = true;
    return;
  }
  const id = selectedMachine();
  const cfg = await api.machineConfig(id).catch(() => null);
  // Another machine was picked meanwhile: the page is drawn again for it.
  if (id !== selectedMachine()) return;
  if (cfg === null) {
    empty.hidden = false;
    view.hidden = true;
    return;
  }
  config = cfg;
  empty.hidden = true;
  view.hidden = false;
  if (asking) return;
  if (full) {
    renderShare(cfg);
    void smartcardNote();
  }
  const usb = await api.usbList(id).catch(() => null);
  if (!asking && id === selectedMachine()) renderUsb(cfg, usb);
}

export async function openDevices() {
  asking = false;
  await refresh();
}

export function startDevicesPage() {
  setInterval(() => {
    if (!$("devices").hidden && !asking && config !== null) void refresh(false);
  }, POLL_MS);
  onSettings(() => {
    if (!$("devices").hidden && !asking) void refresh();
  });
}
