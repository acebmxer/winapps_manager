// Changing CPU, memory, the shared folder or USB passthrough of a machine that
// exists. The machine is made again, so the page asks first, and says what happens.
import { api, errorText, type MachineChange, type MachineConfig } from "./api";
import { machineState, refreshMachine } from "./machine";
import { el } from "./ui";

/** What the machine has now, as the change the Rust side takes. */
export function currentChange(cfg: MachineConfig): MachineChange {
  return { cpu_cores: cfg.cpu_cores, ram_gb: cfg.ram_gb, share_dir: cfg.share_dir, usb_passthrough: cfg.usb_passthrough };
}

/**
 * Fills `box` (a `.confirm` block) with the question "make this change?", and
 * does it when the person agrees. `done` runs after the machine was changed.
 */
export function askChange(box: HTMLElement, cfg: MachineConfig, patch: Partial<MachineChange>, what: string, done: () => void) {
  const running = machineState() === "running" || machineState() === "paused";
  box.replaceChildren(
    el("p", "", what),
    el(
      "p",
      "muted",
      running
        ? "Windows restarts to do this, which takes a minute or two. Windows apps that are open close. Your files in Windows are not touched."
        : "The machine is not running, so nothing restarts. The change is used the next time you start it.",
    ),
  );
  const problem = el("p", "error");
  problem.hidden = true;
  problem.setAttribute("role", "alert");
  const actions = el("div", "actions");
  const apply = el("button", "btn primary", "Make the change");
  apply.type = "button";
  const cancel = el("button", "btn", "Cancel");
  cancel.type = "button";
  actions.append(apply, cancel);
  box.append(problem, actions);
  box.hidden = false;
  cancel.addEventListener("click", () => {
    box.hidden = true;
    done();
  });
  apply.addEventListener("click", async () => {
    apply.disabled = cancel.disabled = true;
    apply.textContent = running ? "Restarting Windows…" : "Saving…";
    problem.hidden = true;
    try {
      // For the machine the question was about, even if another one is picked meanwhile.
      await api.machineChange({ ...currentChange(cfg), ...patch }, cfg.id);
      box.hidden = true;
      await refreshMachine();
      done();
    } catch (e) {
      problem.textContent = errorText(e);
      problem.hidden = false;
      apply.disabled = cancel.disabled = false;
      apply.textContent = "Try again";
    }
  });
  apply.focus();
}
