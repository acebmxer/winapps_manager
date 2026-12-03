// Setup page: whether this computer can run the Windows machine.
import { api, errorText, type Check } from "./api";
import { el } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let running = false;

function checkRow(c: Check): HTMLElement {
  const r = el("div", `row check ${c.status}`);
  const mark = el("span", "mark", c.status === "ok" ? "✓" : "✕");
  mark.setAttribute("role", "img");
  mark.setAttribute("aria-label", c.status === "ok" ? "Passed" : "Failed");
  const label = el("div", "label");
  label.append(el("span", "title", c.title), el("span", "", c.detail));
  if (c.help) label.append(el("span", "help", c.help));
  r.append(mark, label);
  return r;
}

/** Where the machine will be installed: its saved folder, else the default one. */
async function installDir(): Promise<string> {
  const saved = await api.machineConfig().catch(() => null);
  return saved?.install_dir ?? (await api.defaultMachineConfig()).install_dir;
}

export async function runChecks() {
  if (running) return;
  running = true;
  const list = $("checks");
  const button = $<HTMLButtonElement>("checks-again");
  const summary = $("checks-summary");
  button.disabled = true;
  summary.textContent = "Checking…";
  try {
    const checks = await api.runChecks(await installDir());
    list.replaceChildren(...checks.map(checkRow));
    const failed = checks.filter((c) => c.status === "fail").length;
    summary.textContent = failed === 0 ? "This computer can run Windows." : failed === 1 ? "1 check failed." : `${failed} checks failed.`;
  } catch (e) {
    list.replaceChildren();
    summary.textContent = `The checks could not run: ${errorText(e)}`;
  } finally {
    button.disabled = false;
    running = false;
  }
}

export function startSetupPage() {
  $("checks-again").addEventListener("click", () => void runChecks());
}
