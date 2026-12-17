// Logs page: this app's own log and the Windows machine's container log.
import { api, errorText } from "./api";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

type Which = "app" | "machine";

let which: Which = "app";
let text = "";

const NOTE: Record<Which, string> = {
  app: "What this app did and what went wrong, newest at the bottom.",
  machine: "What the Windows container printed: Windows setup, start-up and shutdown messages.",
};

async function load() {
  $("log-note").textContent = NOTE[which];
  try {
    text = which === "app" ? await api.appLog() : await api.containerLog(400);
    if (text.trim() === "") text = which === "app" ? "Nothing has been logged yet." : "The container has printed nothing (there is no machine, or it has not started).";
  } catch (e) {
    text = `Could not read the log: ${errorText(e)}`;
  }
  const box = $("log-text");
  box.textContent = text;
  box.scrollTop = box.scrollHeight;
}

function choose(next: Which) {
  which = next;
  $("log-app").setAttribute("aria-pressed", String(next === "app"));
  $("log-machine").setAttribute("aria-pressed", String(next === "machine"));
  void load();
}

/** Puts the shown log on the clipboard. */
async function copy() {
  const button = $("log-copy");
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // The clipboard interface can be unavailable in the window; the old way still works.
    const area = document.createElement("textarea");
    area.value = text;
    document.body.append(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
  button.textContent = "Copied";
  window.setTimeout(() => (button.textContent = "Copy"), 1500);
}

export function startLogsPage() {
  $("log-app").addEventListener("click", () => choose("app"));
  $("log-machine").addEventListener("click", () => choose("machine"));
  $("log-refresh").addEventListener("click", () => void load());
  $("log-copy").addEventListener("click", () => void copy());
}

/** Called each time the Logs page is opened. */
export function openLogs() {
  void load();
}
