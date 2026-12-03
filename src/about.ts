// Settings → About: the version, the licence, and looking for a newer version.
import { listen } from "@tauri-apps/api/event";
import { api, errorText, type AppUpdate } from "./api";
import { ask, button, el, row } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const PROJECT = "https://github.com/acebmxer/winapps_manager";

let version = "";
/** The newer version found, if any. */
let available: AppUpdate | null = null;
/** What the update row says right now. */
let message = "";
let messageIsError = false;
let checking = false;

/** The dot on the Settings tab while a newer version is waiting. */
function markTab() {
  const tab = $("tab-settings");
  if (available) tab.dataset.update = "true";
  else delete tab.dataset.update;
}

/**
 * Looks for a newer version. At start-up a failure stays quiet (no network is
 * normal); from the button it is shown.
 */
export async function checkForUpdate(manual: boolean) {
  if (checking) return;
  checking = true;
  if (manual) {
    message = "Checking…";
    messageIsError = false;
    void renderAbout();
  }
  try {
    available = await api.checkUpdate();
    message = available ? "" : manual ? "This is the latest version." : "";
    messageIsError = false;
  } catch (e) {
    available = null;
    message = manual ? errorText(e) : "";
    messageIsError = manual;
  } finally {
    checking = false;
  }
  markTab();
  void renderAbout();
}

/** The notes of the newer version, and the button that installs it. */
function showUpdate(update: AppUpdate): Promise<boolean | null> {
  const dialog = $<HTMLDialogElement>("update-dialog");
  return ask<boolean>(dialog, (finish) => {
    const title = el("h1", "", `WinApps-Manager ${update.version}`);
    const how = el("p", "muted", update.note);
    const notes = el("pre", "notes", update.notes.trim() || "No release notes.");
    const status = el("p", "muted");
    status.setAttribute("role", "status");
    status.hidden = true;
    const problem = el("p", "problem");
    problem.hidden = true;
    problem.setAttribute("role", "alert");
    const install = button("Download and install", "btn primary");
    install.hidden = !update.can_install;
    const page = button("Release page");
    const close = button("Close");
    const nav = el("div", "nav");
    nav.append(install, page, close);
    page.addEventListener("click", () => void api.openProjectPage(update.page).catch((e) => ((problem.textContent = errorText(e)), (problem.hidden = false))));
    close.addEventListener("click", () => dialog.close());
    install.addEventListener("click", async () => {
      install.disabled = true;
      close.textContent = "Cancel";
      close.onclick = () => void api.cancelUpdate();
      problem.hidden = true;
      status.hidden = false;
      status.textContent = "Starting…";
      const stop = await listen<string>("update-progress", (e) => (status.textContent = e.payload));
      try {
        await api.installUpdate(update.version);
        status.textContent = `Version ${update.version} is installed. Close WinApps-Manager and open it again to use it.`;
        install.hidden = true;
        finish(true);
        return;
      } catch (e) {
        status.hidden = true;
        problem.textContent = errorText(e) === "Cancelled" ? "Cancelled. Nothing was installed." : errorText(e);
        problem.hidden = false;
        install.disabled = false;
        install.textContent = "Try again";
      } finally {
        stop();
        close.textContent = "Close";
        close.onclick = null;
      }
    });
    dialog.replaceChildren(title, how, notes, status, problem, nav);
    (update.can_install ? install : close).focus();
  });
}

function link(title: string, description: string, label: string, url: string): HTMLDivElement {
  const r = row(title, description);
  const open = button(label);
  const problem = el("span", "block error");
  problem.hidden = true;
  open.addEventListener("click", async () => {
    problem.hidden = true;
    try {
      await api.openProjectPage(url);
    } catch (e) {
      problem.textContent = errorText(e);
      problem.hidden = false;
    }
  });
  r.querySelector(".label")!.append(problem);
  r.append(open);
  return r;
}

export async function renderAbout() {
  const box = $("about-rows");
  if (!version) version = await api.appVersion().catch(() => "");
  const rows: HTMLElement[] = [row("WinApps-Manager", "Run Windows applications on Linux in their own windows", version ? `Version ${version}` : "")];

  const check = button("Check for updates");
  check.disabled = checking;
  check.addEventListener("click", () => void checkForUpdate(true));
  const update = row(
    "Updates",
    available ? `Version ${available.version} is available` : "Looks at this project's releases on GitHub. Nothing is downloaded until you ask",
  );
  if (message) {
    const line = el("span", messageIsError ? "block error" : "block", message);
    line.setAttribute("role", messageIsError ? "alert" : "status");
    update.querySelector(".label")!.append(line);
  }
  if (available) {
    const view = button("View…", "btn primary");
    const shown = available;
    view.addEventListener("click", async () => {
      if (await showUpdate(shown)) {
        available = null;
        message = `Version ${shown.version} is installed. Close WinApps-Manager and open it again to use it.`;
        markTab();
        void renderAbout();
      }
    });
    update.append(view);
  }
  update.append(check);
  rows.push(update);

  rows.push(link("Licence", "MIT: free to use, change and share", "Read it", `${PROJECT}/blob/main/LICENSE`));
  rows.push(link("Project page", "The source code, the releases, and where to report a problem", "Open", PROJECT));
  rows.push(row("Not affiliated with Microsoft", "WinApps-Manager is not made, endorsed or sponsored by Microsoft. Windows is a trademark of Microsoft Corporation. Windows is not part of this app: the machine downloads it when you set it up, and using it needs a Windows licence"));
  // The first row, the start-up switch, is in the page itself and stays.
  const fixed = box.querySelector(":scope > .row.fixed");
  box.replaceChildren(...(fixed ? [fixed] : []), ...rows);
}
