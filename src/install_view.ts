// The progress of one machine's install: the steps, what the container printed,
// and the buttons. Shown on the Machine page while that machine is installing
// (each machine has its own, so several can install at once).
import { api, type InstallStatus } from "./api";
import { button as plainButton, el } from "./ui";

function button(label: string, className: string, onClick: () => void): HTMLButtonElement {
  const b = plainButton(label, className);
  b.addEventListener("click", onClick);
  return b;
}

const MARK: Record<string, string> = { waiting: "", running: "", done: "✓", failed: "✕", skipped: "–" };

export interface InstallActions {
  /** The finished install was looked at: the machine is an ordinary one from here on. */
  ready: (machine: string) => void;
  /** The install stopped with an error and the person wants to try again from the wizard. */
  retry: (machine: string) => void;
}

/** Draws the install of one machine into `root`. */
export function renderInstall(root: HTMLElement, status: InstallStatus, actions: InstallActions) {
  const machine = status.machine;
  const box = el("div", "wide");
  const name = status.name ? `: ${status.name}` : "";
  const title = status.done ? "Windows is ready" : status.error ? "The install stopped" : "Installing Windows";
  box.append(el("h1", "", `${title}${name}`));
  if (status.running) box.append(el("p", "lead muted", "This takes a while. You can use other pages and other machines meanwhile, and leave this one."));
  const list = el("ol", "card progress");
  for (const s of status.steps) {
    const li = el("li", s.state);
    li.append(el("span", "mark", MARK[s.state]));
    const text = el("div");
    text.append(s.title);
    if (s.detail) text.append(el("span", "detail", s.detail));
    li.append(text);
    list.append(li);
  }
  box.append(list);
  if (status.error) box.append(el("p", "problem", status.error));
  if (status.log.length > 0) {
    const log = el("pre", "log", status.log.join("\n"));
    log.setAttribute("aria-label", "What the install printed");
    box.append(log);
    queueMicrotask(() => (log.scrollTop = log.scrollHeight));
  }
  const buttons = el("div", "actions");
  if (machine && status.browser_url) buttons.append(button("Watch Windows in the browser", "btn", () => void api.openBrowserView(machine)));
  if (machine && status.running) buttons.append(button("Cancel install", "btn", () => void api.installCancel(machine)));
  if (machine && status.done) buttons.append(button("Open the machine", "btn primary", () => actions.ready(machine)));
  if (machine && status.error) buttons.append(button("Back to the setup", "btn", () => actions.retry(machine)));
  box.append(buttons);
  root.replaceChildren(box);
}

let poll: number | undefined;
let polling = "";

/** Stops watching an install. */
export function stopInstallView() {
  window.clearInterval(poll);
  polling = "";
}

/**
 * Shows the install of `machine` in `root` and keeps it up to date once a
 * second while it runs. Calling it again for the machine already shown does nothing.
 */
export function showInstall(root: HTMLElement, machine: string, actions: InstallActions) {
  if (polling === machine) return;
  stopInstallView();
  polling = machine;
  const tick = async () => {
    const status = await api.installStatus(machine).catch(() => null);
    // Another machine was picked meanwhile: this one is not shown any more.
    if (!status || polling !== machine) return;
    renderInstall(root, status, actions);
    if (!status.running) window.clearInterval(poll);
  };
  void tick();
  poll = window.setInterval(() => void tick(), 1000);
}
