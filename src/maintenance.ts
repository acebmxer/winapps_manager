// Settings → Maintenance: taking the Windows machine away.
import { api, errorText, selectedMachine, type MachineConfig } from "./api";
import { refreshMachine } from "./machine";
import { ask, button, el, field, row, textInput } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** The question before the machine is removed. Resolves with true when it was. */
function confirmRemove(cfg: MachineConfig): Promise<boolean | null> {
  const dialog = $<HTMLDialogElement>("remove-dialog");
  // What the person types to confirm: the container's own name.
  const confirmWord = cfg.container;
  return ask<boolean>(dialog, (finish) => {
    const folder = `${cfg.install_dir}/storage`;
    const title = el("h1", "", `Remove ${cfg.name}?`);
    const what = el("p", "muted", "Windows is stopped if it is running, and its container is removed. This app forgets the machine and the Windows password it kept. Your favourites and custom apps stay, and so do winapps.conf, the other Windows machines and the folder shared with Windows.");
    const box = el("input");
    box.type = "checkbox";
    box.id = "remove-data";
    const boxLabel = el("label", "check-line");
    boxLabel.htmlFor = "remove-data";
    boxLabel.append(box, el("span", "", `Also delete the Windows disk: everything installed in Windows and every file kept in it (${folder}). This cannot be undone.`));
    const word = textInput("", confirmWord);
    word.setAttribute("aria-label", `Type ${confirmWord} to confirm`);
    const problem = el("p", "problem");
    problem.hidden = true;
    problem.setAttribute("role", "alert");
    const remove = button("Remove the machine", "btn danger");
    remove.disabled = true;
    const cancel = button("Cancel");
    const nav = el("div", "nav");
    nav.append(remove, cancel);
    const sync = () => {
      remove.disabled = word.value.trim() !== confirmWord;
      remove.textContent = box.checked ? "Remove the machine and delete its disk" : "Remove the machine";
    };
    word.addEventListener("input", sync);
    box.addEventListener("change", sync);
    remove.addEventListener("click", async () => {
      remove.disabled = cancel.disabled = word.disabled = box.disabled = true;
      remove.textContent = "Removing… this can take up to two minutes";
      problem.hidden = true;
      try {
        await api.machineRemove(box.checked, cfg.id);
        finish(true);
      } catch (e) {
        problem.textContent = errorText(e);
        problem.hidden = false;
        cancel.disabled = word.disabled = box.disabled = false;
        sync();
      }
    });
    cancel.addEventListener("click", () => dialog.close());
    dialog.replaceChildren(title, what, boxLabel, field(`Type ${confirmWord} to confirm`, word), problem, nav);
    word.focus();
  });
}

export async function renderMaintenance(note = "") {
  const box = $("maintenance-rows");
  const id = selectedMachine();
  let cfg: MachineConfig | null;
  try {
    cfg = await api.machineConfig(id);
  } catch (e) {
    box.replaceChildren(row("Windows machine", errorText(e)));
    return;
  }
  const r = row(
    cfg ? `Remove ${cfg.name}` : "Remove the Windows machine",
    cfg ? "Stops Windows and removes its container. You choose whether its disk is deleted too" : note || "There is no Windows machine to remove",
  );
  if (cfg) {
    const machine = cfg;
    const open = button("Remove…", "btn danger");
    open.addEventListener("click", async () => {
      if (!(await confirmRemove(machine))) return;
      await api.installReset(machine.id).catch(() => undefined);
      await refreshMachine();
      await renderMaintenance("The machine was removed. Set up a new one on the Setup page.");
    });
    r.append(open);
  }
  box.replaceChildren(r);
}
