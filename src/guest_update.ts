// Keeping the WinApps service inside Windows the same as the copy this app
// carries: updated by the app when it can be, by hand (with the files put in
// the shared folder) when the service in Windows is too old to take it.
import { api, errorText, type ManualGuestUpdate } from "./api";
import { ask, button, el } from "./ui";
import { note, reloadInfo } from "./live";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** Shown when the app could not update the service by itself: what to do by hand. */
function showManual(reason: string): Promise<boolean | null> {
  const dialog = $<HTMLDialogElement>("guest-dialog");
  return ask<boolean>(dialog, (finish) => {
    const title = el("h1", "", "Update the WinApps service in Windows");
    const why = el("p", "muted", `${reason} It reports how the machine is doing and opens your apps, so it should be the version this app carries. It takes one step in Windows.`);
    const steps = el("ol", "howto");
    const problem = el("p", "problem");
    problem.hidden = true;
    problem.setAttribute("role", "alert");
    const prepare = button("Prepare the files", "btn primary");
    const done = button("I did it: check again");
    done.hidden = true;
    const desktop = button("Open the Windows desktop");
    desktop.hidden = true;
    const close = button("Close");
    const nav = el("div", "nav");
    nav.append(prepare, desktop, done, close);

    const showSteps = (m: ManualGuestUpdate) => {
      const command = el("pre", "notes", m.command);
      const copy = button("Copy the command");
      copy.addEventListener("click", () => void navigator.clipboard.writeText(m.command));
      steps.replaceChildren(
        el("li", "", `Two files were put in ${m.host_folder} (in Windows: ${m.folder}).`),
        el("li", "", "Open the Windows desktop. Right-click the Start button and choose Terminal (Admin), or Windows PowerShell (Admin)."),
        (() => {
          const li = el("li", "", "Paste this and press Enter:");
          li.append(command, copy);
          return li;
        })(),
        el("li", "", "When it says the service was updated, come back here and check again."),
      );
      prepare.hidden = true;
      desktop.hidden = false;
      done.hidden = false;
    };

    prepare.addEventListener("click", async () => {
      prepare.disabled = true;
      problem.hidden = true;
      try {
        showSteps(await api.guestUpdateFiles());
      } catch (e) {
        problem.textContent = errorText(e);
        problem.hidden = false;
      }
      prepare.disabled = false;
    });
    desktop.addEventListener("click", () =>
      api.openDesktop().catch((e) => {
        problem.textContent = errorText(e);
        problem.hidden = false;
      }),
    );
    done.addEventListener("click", async () => {
      done.disabled = true;
      problem.hidden = true;
      try {
        const info = await api.machineInfo();
        if (info.guest_current === false) {
          problem.textContent = "The service in Windows is still the old one. Run the command in an administrator window and check again.";
          problem.hidden = false;
        } else {
          note("The WinApps service was updated");
          reloadInfo();
          finish(true);
        }
      } catch (e) {
        problem.textContent = errorText(e);
        problem.hidden = false;
      }
      done.disabled = false;
    });
    close.addEventListener("click", () => dialog.close());
    dialog.replaceChildren(title, why, steps, problem, nav);
    prepare.focus();
  });
}

let running = false;

/**
 * Updates the service in Windows to the program this app carries: by itself
 * when the service can take it, otherwise by showing the steps to do by hand.
 */
export async function updateGuest() {
  if (running) return;
  running = true;
  note("Updating the WinApps service in Windows…");
  try {
    const result = await api.guestUpdate();
    if (result.outcome === "updated") {
      note("The WinApps service was updated");
      reloadInfo();
    } else if (result.outcome === "manual") {
      note("The WinApps service has to be updated by hand");
      await showManual(result.detail);
    }
  } catch (e) {
    note(`The WinApps service could not be updated: ${errorText(e)}`);
  } finally {
    running = false;
  }
}
