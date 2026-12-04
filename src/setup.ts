// Setup page: the wizard that sets up the Windows machine, and what the page
// shows once Windows is installed or while it is being installed.
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, type Check, type EngineId, type InstalledEngine, type InstallStatus, type MachineConfig, type SetupOptions } from "./api";
import { loadMachines, machineList, pickMachine, suggestName } from "./machines";
import { editionName, engineName, loadOptions } from "./options";
import { settings } from "./prefs";
import { el } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

interface Draft {
  /** What the machine is called; empty until typed (then the edition's name, made different from the others'). */
  name: string;
  /** The program that runs the container: the one picked in Settings (or the only one found); none until then. */
  engine: EngineId | null;
  installDir: string;
  edition: string;
  language: string;
  iso: string | null;
  username: string;
  password: string;
  confirm: string;
  cores: number;
  ram: number;
  disk: number;
  shareDir: string | null;
}

const STEPS = ["Check this computer", "Where to install", "Windows", "Account", "Resources", "Folder sharing", "Install"] as const;

let draft: Draft;
/** `draft` holds what the person is filling in (it is kept while they look at other pages). */
let hasDraft = false;
let base: MachineConfig;
let options: SetupOptions;
let checks: Check[] = [];
/** The container programs found on this computer by the last check. */
let engines: InstalledEngine[] = [];
let checking = false;
let current = 0;
let reached = 0;
let poll: number | undefined;
/** Shown under the buttons when the install could not be started. */
let problem = "";
/** Why the chosen install folder cannot be used, from the last check. */
let folderProblem = "";
/** The wizard was opened to add a machine next to the ones that exist (so it can be left again). */
let adding = false;

const view = () => $("setup-view");

// ---- Small form pieces ------------------------------------------------------------

function field(name: string, control: HTMLElement, hint?: string): HTMLLabelElement {
  const f = el("label", "field");
  f.append(el("span", "name", name), control);
  if (hint) f.append(el("span", "hint", hint));
  return f;
}

function textInput(value: string, onInput: (v: string) => void, type: "text" | "password" = "text"): HTMLInputElement {
  const i = el("input");
  i.type = type;
  i.value = value;
  i.autocomplete = "off";
  i.spellcheck = false;
  i.addEventListener("input", () => onInput(i.value));
  return i;
}

function numberInput(value: number, min: number, max: number, onInput: (v: number) => void): HTMLInputElement {
  const i = el("input");
  i.type = "number";
  i.min = String(min);
  i.max = String(max);
  i.value = String(value);
  i.addEventListener("input", () => onInput(Math.floor(Number(i.value))));
  return i;
}

function button(text: string, className: string, onClick: () => void): HTMLButtonElement {
  const b = el("button", className, text);
  b.type = "button";
  b.addEventListener("click", onClick);
  return b;
}

/** A path box with a Choose… button that opens the desktop's own chooser. */
function pathField(name: string, value: string, hint: string, pick: () => Promise<string | null>, onChange: (v: string) => void): HTMLElement {
  const box = el("div", "with-button");
  const input = textInput(value, onChange);
  box.append(
    input,
    button("Choose…", "btn", async () => {
      const chosen = await pick();
      if (chosen) {
        input.value = chosen;
        onChange(chosen);
      }
    }),
  );
  return field(name, box, hint);
}

async function chooseFolder(title: string): Promise<string | null> {
  const r = await open({ directory: true, multiple: false, title });
  return typeof r === "string" ? r : null;
}

async function chooseIso(): Promise<string | null> {
  const r = await open({ multiple: false, title: "Choose a Windows ISO file", filters: [{ name: "ISO image", extensions: ["iso", "ISO"] }] });
  return typeof r === "string" ? r : null;
}

// ---- What each step needs before "Next" ---------------------------------------------

/** Why the step cannot be left yet, or null. */
function stepProblem(i: number): string | null {
  switch (i) {
    case 0:
      if (checking) return "Checking…";
      if (checks.length === 0) return "The checks have not run yet.";
      if (draft.engine === null && engines.length > 0) return "Choose the program that runs Windows in Settings, under Machine.";
      return checks.some((c) => c.status === "fail") ? "Fix the failed checks, then check again." : null;
    case 1: {
      const disk = checks.find((c) => c.id === "disk");
      if (!draft.installDir.startsWith("/")) return "Enter the full path of the install folder.";
      if (folderProblem) return folderProblem;
      return disk?.status === "fail" ? disk.detail : null;
    }
    case 2: {
      if (draft.name.length > 40) return "The name can be at most 40 characters.";
      const name = machineName().toLowerCase();
      const same = machineList().find((m) => m.name.trim().toLowerCase() === name);
      if (same) return `Another Windows machine is already called ${same.name}. Choose another name.`;
      return draft.edition === options.custom_edition && !draft.iso ? "Choose your ISO file, or pick one of the editions." : null;
    }
    case 3:
      if (draft.username.trim() === "") return "Enter a user name.";
      if (draft.password === "") return "Enter a password.";
      return draft.password === draft.confirm ? null : "The two passwords are different.";
    case 4: {
      const threads = navigator.hardwareConcurrency || 2;
      if (!(draft.cores >= 1 && draft.cores <= threads)) return `Processor cores must be between 1 and ${threads}.`;
      if (!(draft.ram >= 2)) return "Windows needs at least 2 GB of memory.";
      if (!(draft.disk >= 32)) return "The disk must be at least 32 GB.";
      return null;
    }
    case 5:
      return draft.shareDir === "" ? "Enter the folder to share, or choose not to share one." : null;
    default:
      return null;
  }
}

/** The name the machine gets: the one typed, else one made from its edition (different from the others'). */
function machineName(): string {
  const typed = draft.name.trim();
  return typed || suggestName(editionName(draft.edition), machineList().map((m) => m.name));
}

function toConfig(): MachineConfig {
  return {
    ...base,
    name: machineName(),
    engine: draft.engine ?? base.engine,
    edition: draft.edition,
    language: draft.language,
    username: draft.username.trim(),
    cpu_cores: draft.cores,
    ram_gb: draft.ram,
    disk_gb: draft.disk,
    install_dir: draft.installDir.replace(/\/+$/, "") || "/",
    share_dir: draft.shareDir,
  };
}

// ---- The steps ------------------------------------------------------------------------

function checkRow(c: Check): HTMLElement {
  const r = el("div", `row check ${c.status}`);
  const mark = el("span", "mark", c.status === "ok" ? "✓" : c.status === "warn" ? "!" : "✕");
  mark.setAttribute("role", "img");
  mark.setAttribute("aria-label", { ok: "Passed", warn: "Warning", fail: "Failed" }[c.status]);
  const label = el("div", "label");
  label.append(el("span", "title", c.title), el("span", "", c.detail));
  if (c.help) label.append(el("span", "help", c.help));
  r.append(mark, label);
  return r;
}

async function runChecks() {
  checking = true;
  render();
  try {
    engines = await api.containerEngines().catch(() => []);
    // A program that was picked and is gone now stays picked: its check says so.
    draft.engine = chosenEngine();
    checks = await api.runChecks(draft.installDir || null, draft.engine);
  } catch (e) {
    checks = [{ id: "run", title: "Checks", status: "fail", detail: `The checks could not run: ${errorText(e)}`, help: "" }];
  }
  checking = false;
  render();
}

/** The program that will run Windows: the one picked in Settings, or the only one this computer has. */
function chosenEngine(): EngineId | null {
  return settings.engine || (engines.length === 1 ? engines[0].id : null);
}

/** Which program runs Windows, and where it is chosen (Settings → Machine). */
function engineNote(): HTMLElement {
  const box = el("p", "muted");
  const found = engines.find((e) => e.id === draft.engine);
  const where = button("Open Settings", "btn", () => {
    $("tab-settings").click();
    document.querySelector<HTMLButtonElement>('#settings-cats .cat[data-cat="machine"]')?.click();
  });
  box.append(
    draft.engine
      ? `${found ? `${found.name} ${found.version}` : engineName(draft.engine)} will run Windows. The program is chosen in Settings, under Machine. `
      : "Choose the program that runs Windows in Settings, under Machine. ",
    where,
  );
  return box;
}

function stepCheck(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Check this computer"), el("p", "lead", "Windows runs in a container on this computer. These checks show whether it can."));
  if (engines.length > 0) box.append(engineNote());
  const list = el("div", "card rows");
  list.setAttribute("aria-live", "polite");
  list.append(...checks.map(checkRow));
  if (checking) list.append(el("div", "row", "Checking…"));
  box.append(list);
  return box;
}

function stepWhere(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Where to install"), el("p", "lead", "The Windows disk and the install files live in this folder. It needs at least 32 GB free."));
  const status = el("p", "muted", "");
  const check = async () => {
    try {
      await api.checkInstallDir(draft.installDir);
      folderProblem = "";
    } catch (e) {
      folderProblem = errorText(e);
    }
    checks = await api.runChecks(draft.installDir || null, draft.engine).catch(() => checks);
    status.textContent = checks.find((c) => c.id === "disk")?.detail ?? "";
    renderSummary();
    showProblem(true);
  };
  box.append(
    pathField("Install folder", draft.installDir, "A folder that does not exist yet is created.", () => chooseFolder("Choose the install folder"), (v) => {
      draft.installDir = v;
      void check();
    }),
    status,
  );
  void check();
  return box;
}

function stepWindows(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Windows"), el("p", "lead", "Windows is downloaded from Microsoft when you install. You need a licence to use it after the trial period."));
  const grid = el("div", "options");
  grid.setAttribute("role", "group");
  grid.setAttribute("aria-label", "Edition");
  for (const [id, name] of options.editions.filter(([id]) => id !== options.custom_edition)) {
    const b = el("button", "option", name);
    b.type = "button";
    b.setAttribute("aria-pressed", String(draft.edition === id));
    b.addEventListener("click", () => {
      draft.edition = id;
      draft.iso = null;
      render();
    });
    grid.append(b);
  }
  const lang = el("select");
  for (const l of options.languages) {
    const o = el("option", "", l);
    o.value = l;
    lang.append(o);
  }
  lang.value = draft.language;
  lang.addEventListener("change", () => {
    draft.language = lang.value;
    renderSummary();
  });
  const iso = el("div", "with-button");
  const isoBox = textInput(draft.iso ?? "", (v) => {
    draft.iso = v.trim() === "" ? null : v.trim();
    draft.edition = draft.iso ? options.custom_edition : "11";
    renderSummary();
    showProblem(true);
  });
  isoBox.placeholder = "No file chosen";
  iso.append(
    isoBox,
    button("Choose…", "btn", async () => {
      const chosen = await chooseIso();
      if (chosen) {
        draft.iso = chosen;
        draft.edition = options.custom_edition;
        render();
      }
    }),
  );
  const name = textInput(draft.name, (v) => {
    draft.name = v;
    renderSummary();
    showProblem(true);
  });
  name.placeholder = machineName();
  name.maxLength = 40;
  box.append(
    field("Name", name, "What this machine is called in the window. Leave it empty to use the edition's name."),
    el("h2", "", "Edition"),
    grid,
    field("Language", lang),
    field("Or use your own ISO file", iso, "Used for this install only; it is not kept in the machine afterwards."),
  );
  return box;
}

function stepAccount(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Account"), el("p", "lead", "The Windows account your apps run under. You will not type this password every time: it is kept for you."));
  const refresh = () => showProblem(true);
  box.append(
    field("User name", textInput(draft.username, (v) => ((draft.username = v), renderSummary(), refresh())), "Up to 20 characters."),
    field("Password", textInput(draft.password, (v) => ((draft.password = v), refresh()), "password")),
    field("Password again", textInput(draft.confirm, (v) => ((draft.confirm = v), refresh()), "password")),
  );
  return box;
}

function stepResources(): HTMLElement {
  const threads = navigator.hardwareConcurrency || 2;
  const box = el("div");
  box.append(el("h1", "", "Resources"), el("p", "lead", "What the Windows machine may use while it runs. You can change this later in Settings."));
  const refresh = () => {
    renderSummary();
    showProblem(true);
  };
  box.append(
    field("Processor cores", numberInput(draft.cores, 1, threads, (v) => ((draft.cores = v), refresh())), `This computer has ${threads} threads. 2 to 4 is usual.`),
    field("Memory (GB)", numberInput(draft.ram, 2, 1024, (v) => ((draft.ram = v), refresh())), "At least 2. 4 or more is comfortable."),
    field("Disk (GB)", numberInput(draft.disk, 32, 65536, (v) => ((draft.disk = v), refresh())), "At least 32. The disk file grows only as Windows fills it."),
  );
  return box;
}

function stepSharing(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Folder sharing"), el("p", "lead", "A Linux folder can show up inside Windows as a network drive. Windows apps can then open and save your files."));
  const mode = draft.shareDir === null ? "none" : draft.shareDir === options.home ? "home" : "other";
  const choose = (value: string, text: string, on: () => void) => {
    const label = el("label", "choice");
    const radio = el("input");
    radio.type = "radio";
    radio.name = "share";
    radio.checked = mode === value;
    radio.addEventListener("change", on);
    label.append(radio, text);
    return label;
  };
  box.append(
    choose("none", "Do not share a folder", () => ((draft.shareDir = null), render())),
    ...(options.home ? [choose("home", `Share my home folder (${options.home})`, () => ((draft.shareDir = options.home), render()))] : []),
    choose("other", "Share another folder", () => ((draft.shareDir = draft.shareDir && mode === "other" ? draft.shareDir : ""), render())),
  );
  if (mode === "other") {
    box.append(
      pathField("Folder to share", draft.shareDir ?? "", "Full path of an existing folder.", () => chooseFolder("Choose the folder to share"), (v) => {
        draft.shareDir = v;
        renderSummary();
        showProblem(true);
      }),
    );
  }
  return box;
}

function reviewRows(): [string, string][] {
  return [
    ["Name", machineName()],
    ["Container program", draft.engine ? engineName(draft.engine) : "—"],
    ["Windows", `${editionName(draft.edition)}, ${draft.language}`],
    ...(draft.iso ? ([["ISO file", draft.iso]] as [string, string][]) : []),
    ["User name", draft.username],
    ["Processor", `${draft.cores} cores`],
    ["Memory", `${draft.ram} GB`],
    ["Disk", `${draft.disk} GB`],
    ["Install folder", draft.installDir],
    ["Shared folder", draft.shareDir || "None"],
  ];
}

function stepInstall(): HTMLElement {
  const box = el("div");
  box.append(el("h1", "", "Install"), el("p", "lead", "Everything is ready. Installing downloads Windows (several gigabytes) and can take 30 minutes or more."));
  const list = el("div", "card rows");
  for (const [name, value] of reviewRows()) {
    const r = el("div", "row");
    const label = el("div", "label");
    label.append(el("span", "title", name));
    r.append(label, el("span", "value", value));
    list.append(r);
  }
  box.append(list);
  const notes = el("ul", "muted");
  notes.append(
    el("li", "", "The Windows password is kept in your desktop's keyring when there is one."),
    el(
      "li",
      "",
      machineList().length === 0
        ? "~/.config/winapps/winapps.conf is updated so the command-line WinApps keeps working. A copy of the original is kept next to it."
        : "~/.config/winapps/winapps.conf is left as it is, because the command-line WinApps reads one machine from it. Settings → WinApps can point it at this machine.",
    ),
  );
  box.append(notes);
  if (problem) box.append(el("p", "problem", problem));
  const nav = el("div", "nav");
  nav.append(
    button("Back", "btn", () => go(current - 1)),
    button("Install Windows", "btn primary", () => void install()),
  );
  box.append(nav);
  return box;
}

// ---- Wizard frame ---------------------------------------------------------------------

function nextButton(): HTMLButtonElement | null {
  return document.querySelector<HTMLButtonElement>("#wizard-nav .primary");
}

/** Enables or disables Next for the current step, and says why when asked to. */
function showProblem(say: boolean) {
  const why = stepProblem(current);
  const next = nextButton();
  if (next) next.disabled = why !== null;
  const line = document.getElementById("wizard-problem");
  if (line) line.textContent = say || (current === 0 && !checking && checks.length > 0) || current === 1 ? (why ?? "") : "";
}

function go(i: number) {
  current = Math.max(0, Math.min(STEPS.length - 1, i));
  reached = Math.max(reached, current);
  problem = "";
  render();
}

function renderSummary() {
  const box = document.getElementById("wizard-summary");
  if (!box) return;
  box.replaceChildren(el("h2", "", "The new Windows machine"));
  const dl = el("dl");
  const rows: [string, string][] = [
    ["Name", machineName()],
    ["Container", draft.engine ? engineName(draft.engine) : "—"],
    ["Edition", editionName(draft.edition)],
    ["Language", draft.language],
    ["User", draft.username || "—"],
    ["CPU", `${draft.cores} cores`],
    ["Memory", `${draft.ram} GB`],
    ["Disk", `${draft.disk} GB`],
    ["Folder", draft.installDir],
    ["Sharing", draft.shareDir || "None"],
  ];
  for (const [k, v] of rows) dl.append(el("dt", "", k), el("dd", "", v));
  box.append(dl);
  if (checks.length > 0) {
    const bad = checks.filter((c) => c.status === "fail").length;
    box.append(el("p", "muted", bad === 0 ? "This computer can run Windows." : `${bad} check${bad === 1 ? "" : "s"} failed.`));
  }
}

function render() {
  const root = view();
  root.replaceChildren();
  const wizard = el("div", "wizard");

  const steps = el("ol", "steps");
  steps.setAttribute("aria-label", "Setup steps");
  STEPS.forEach((title, i) => {
    const li = el("li", i < current ? "done" : i === current ? "current" : "");
    const b = el("button");
    b.type = "button";
    b.disabled = i > reached;
    if (i === current) b.setAttribute("aria-current", "step");
    b.append(el("span", "num", i < current ? "✓" : String(i + 1)), title);
    b.addEventListener("click", () => go(i));
    li.append(b);
    steps.append(li);
  });

  const main = el("div");
  const body = [stepCheck, stepWhere, stepWindows, stepAccount, stepResources, stepSharing, stepInstall][current]();
  main.append(body);
  if (current < STEPS.length - 1) {
    const n = el("div", "nav");
    n.id = "wizard-nav";
    if (current > 0) n.append(button("Back", "btn", () => go(current - 1)));
    if (current === 0) {
      const again = button("Check again", "btn", () => void runChecks());
      again.disabled = checking;
      n.append(again);
      // With machines already set up, the wizard can be left without installing.
      if (adding) {
        n.append(
          button("Cancel", "btn", () => {
            adding = false;
            void openSetup();
          }),
        );
      }
    }
    const next = button(`Next: ${STEPS[current + 1]}`, "btn primary", () => go(current + 1));
    next.disabled = stepProblem(current) !== null;
    n.append(next);
    main.append(n);
    const why = el("p", "problem", "");
    why.id = "wizard-problem";
    main.append(why);
  }

  const summary = el("aside", "card summary");
  summary.id = "wizard-summary";
  wizard.append(steps, main, summary);
  root.append(wizard);
  renderSummary();
  if (current < STEPS.length - 1) showProblem(false);
}

// ---- Installing, installed ----------------------------------------------------------------

async function install() {
  problem = "";
  const config = toConfig();
  try {
    await api.validateMachineConfig(config);
    await api.installStart(config, draft.password, draft.iso);
  } catch (e) {
    problem = errorText(e);
    render();
    return;
  }
  draft.password = "";
  draft.confirm = "";
  showProgress();
}

const MARK: Record<string, string> = { waiting: "", running: "", done: "✓", failed: "✕", skipped: "–" };

function renderProgress(status: InstallStatus) {
  const root = view();
  root.replaceChildren();
  const box = el("div", "wide");
  const title = status.done ? "Windows is ready" : status.error ? "The install stopped" : "Installing Windows";
  box.append(el("h1", "", title));
  if (status.running) box.append(el("p", "lead muted", "This takes a while. You can use other pages meanwhile, and leave this one."));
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
  const actions = el("div", "actions");
  if (status.browser_url) actions.append(button("Watch Windows in the browser", "btn", () => void api.openBrowserView()));
  if (status.running) actions.append(button("Cancel install", "btn", () => void api.installCancel()));
  if (status.done) {
    // The next machine starts from new defaults: this one's id, ports and folder are taken.
    adding = false;
    hasDraft = false;
    actions.append(
      button("Go to the Machine page", "btn primary", async () => {
        // The new machine is the one the pages work with from here on.
        await loadMachines();
        if (status.machine) await pickMachine(status.machine);
        $("tab-machine").click();
      }),
    );
  }
  if (status.error) {
    actions.append(
      button("Back to the setup", "btn", async () => {
        await api.installReset();
        await showWizard();
      }),
    );
  }
  box.append(actions);
  root.append(box);
}

function showProgress() {
  window.clearInterval(poll);
  const tick = async () => {
    const status = await api.installStatus().catch(() => null);
    if (!status) return;
    renderProgress(status);
    if (!status.running) window.clearInterval(poll);
  };
  void tick();
  poll = window.setInterval(() => void tick(), 1000);
}

/** The machines that are set up, and the button to set up another. */
function showInstalled(machines: MachineConfig[]) {
  const root = view();
  root.replaceChildren();
  const box = el("div", "wide");
  box.append(
    el("h1", "", machines.length === 1 ? "Windows is set up" : "Windows machines"),
    el("p", "lead", "Each machine has its own Windows, disk, resources and password. The pages work with the one picked at the top."),
  );
  const list = el("div", "card rows");
  for (const m of machines) {
    const r = el("div", "row");
    const label = el("div", "label");
    label.append(
      el("span", "title", m.name),
      el("span", "", `${editionName(m.edition)}, ${m.language} · ${engineName(m.engine)} container "${m.container}" · ${m.install_dir}`),
    );
    r.append(
      label,
      button("Open", "btn", async () => {
        await pickMachine(m.id);
        $("tab-machine").click();
      }),
    );
    list.append(r);
  }
  const more = el("div", "bar");
  more.append(
    button("Set up another Windows machine", "btn primary", () => {
      adding = true;
      void showWizard(true);
    }),
  );
  box.append(list, more);
  root.append(box);
}

async function showWizard(fresh = false) {
  window.clearInterval(poll);
  options = await loadOptions();
  // The id, ports and folder offered for the machine stay the same while the form is filled in, and for a
  // second try after a failed install: a new id each time would leave the failed one's container behind.
  if (fresh || !hasDraft) base = await api.defaultMachineConfig();
  if (fresh) {
    // A new machine starts from the new defaults, not from the last one that was filled in.
    checks = [];
    current = 0;
    reached = 0;
    problem = "";
    folderProblem = "";
    hasDraft = false;
  }
  if (!hasDraft) {
    draft = {
      name: "",
      engine: null,
      installDir: base.install_dir,
      edition: "11",
      language: "English",
      iso: null,
      username: base.username,
      password: "",
      confirm: "",
      cores: base.cpu_cores,
      ram: base.ram_gb,
      disk: base.disk_gb,
      shareDir: null,
    };
    hasDraft = true;
  }
  render();
  // The program may have been changed in Settings since the checks ran.
  if (checks.length === 0 || (settings.engine && settings.engine !== draft.engine)) void runChecks();
}

/** Called each time the Setup page is opened. */
export async function openSetup() {
  try {
    const status = await api.installStatus();
    if (status.running || status.error) {
      showProgress();
      return;
    }
    // Look at the list again: a machine may have finished installing, or been removed.
    await loadMachines();
    const machines = machineList();
    if (machines.length > 0 && !adding) {
      showInstalled(machines);
      return;
    }
    await showWizard();
  } catch (e) {
    view().replaceChildren(el("p", "error", `The setup could not start: ${errorText(e)}`));
  }
}
