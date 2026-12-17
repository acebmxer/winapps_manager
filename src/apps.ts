// The Apps page: search and open the programs of the Windows machine. The list
// (Start menu programs and Store apps) is read from Windows and kept on disk, so
// it shows while Windows is off; custom apps the person added, favourites and how
// often each app was opened are kept by the Rust side.
import { api, errorText, selectedMachine, type App, type AppsView } from "./api";
import { confirmRemove, openAppForm } from "./custom_app";
import { machineExists, machineState, startMachine } from "./machine";
import { iconFor } from "./icon";
import { el } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

type Mode = "grid" | "list";
type Sort = "usage" | "name";

const RECENT_SHOWN = 6;
const POLL_MS = 5000;

const SOURCE_NAME: Record<string, string> = { windows: "Windows", store: "Store", custom: "Custom" };
const sourceName = (source: string) => SOURCE_NAME[source] ?? source;

// What the person chose last time, kept by the window (a view setting, not a machine one).
function remembered<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const value = localStorage.getItem(`wam.apps.${key}`) as T | null;
    if (value && allowed.includes(value)) return value;
  } catch {
    // No storage: the default stays.
  }
  return fallback;
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(`wam.apps.${key}`, value);
  } catch {
    // Not remembered; it still works.
  }
}

let view: AppsView = { apps: [], fetched_at: 0, favourites: [], usage: {} };
let mode: Mode = remembered("mode", ["grid", "list"], "grid");
let sort: Sort = remembered("sort", ["usage", "name"], "usage");
let source = "all";
let query = "";
let highlight: string | null = null;
/** Apps shown right now, in the order the arrow keys walk them. */
let order: App[] = [];
let busy = false;
let loaded = false;
/** The list was asked for once since the machine last started running. */
let autoAsked = false;
let problem: { text: string; action?: { label: string; run: () => void } } | null = null;
let note = "";
/** The machine's state when the page was last drawn: a change means drawing it again. */
let drawnFor = machineState();

// ---- Small helpers -------------------------------------------------------------

/** Words of the search, lower case. An app matches when its name has all of them. */
export function searchWords(text: string): string[] {
  return text.toLowerCase().split(/\s+/).filter(Boolean);
}

export function matches(app: App, words: string[]): boolean {
  const name = app.name.toLowerCase();
  return words.every((w) => name.includes(w));
}

const byName = (a: App, b: App) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" });

/** Most opened first; apps opened equally often, and never opened, by name. */
export function sortApps(apps: App[], by: Sort, usage: AppsView["usage"]): App[] {
  const list = [...apps];
  if (by === "name") return list.sort(byName);
  return list.sort((a, b) => (usage[b.id]?.count ?? 0) - (usage[a.id]?.count ?? 0) || byName(a, b));
}

/** "Today 09:12", "Yesterday", "Mon", or the date, for a moment in seconds since 1970. */
export function whenText(seconds: number, now = new Date()): string {
  const then = new Date(seconds * 1000);
  const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(then)) / 86_400_000);
  if (days <= 0) return `Today ${then.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
  if (days === 1) return "Yesterday";
  if (days < 7) return then.toLocaleDateString([], { weekday: "short" });
  return then.toLocaleDateString([], { day: "numeric", month: "short" });
}

/** "just now", "5 minutes ago", "3 hours ago", or the date. */
export function agoText(seconds: number, nowMs = Date.now()): string {
  const minutes = Math.floor((nowMs / 1000 - seconds) / 60);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  return new Date(seconds * 1000).toLocaleDateString([], { day: "numeric", month: "short" });
}

const isFavourite = (app: App) => view.favourites.includes(app.id);

/** Whether the list has been read from Windows (custom apps are not part of it). */
const hasWindowsApps = () => view.apps.some((a) => a.source !== "custom");

// ---- Drawing ---------------------------------------------------------------------

function tileFor(app: App, subtitle: string): HTMLElement {
  const tile = el("div", "tile");
  tile.dataset.id = app.id;
  const open = el("button", "open");
  open.type = "button";
  open.id = `app-${app.id}`;
  open.tabIndex = -1;
  open.title = app.name;
  const text = el("span", "text");
  text.append(el("span", "n", app.name), el("span", "s", subtitle));
  open.append(iconFor(app.name, app.icon), text);
  open.addEventListener("click", () => void launch(app));

  const fav = isFavourite(app);
  const star = el("button", "star", fav ? "★" : "☆");
  star.type = "button";
  star.setAttribute("aria-pressed", String(fav));
  star.setAttribute("aria-label", fav ? `Remove ${app.name} from favourites` : `Add ${app.name} to favourites`);
  star.title = fav ? "Remove from favourites" : "Add to favourites";
  star.addEventListener("click", () => void setFavourite(app, !fav));
  tile.append(open, star);
  tile.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    showMenu(app, e.clientX, e.clientY);
  });
  tile.addEventListener("mousemove", () => {
    if (highlight !== app.id) setHighlight(app.id, false);
  });
  return tile;
}

function section(title: string, apps: App[], subtitle: (a: App) => string): HTMLElement | null {
  if (apps.length === 0) return null;
  const box = el("div", "apps-section");
  box.append(el("h2", "", title));
  const tiles = el("div", `tiles ${mode}`);
  for (const app of apps) tiles.append(tileFor(app, subtitle(app)));
  box.append(tiles);
  order.push(...apps);
  return box;
}

function renderChips() {
  const chips = $("apps-chips");
  const counts = new Map<string, number>();
  for (const a of view.apps) counts.set(a.source, (counts.get(a.source) ?? 0) + 1);
  if (source !== "all" && !counts.has(source)) source = "all";
  chips.replaceChildren();
  // One kind of app needs no filter.
  chips.hidden = counts.size < 2;
  if (counts.size < 2) return;
  const add = (id: string, label: string, count: number) => {
    const pill = el("button", "pill", `${label} ${count}`);
    pill.type = "button";
    pill.setAttribute("aria-pressed", String(source === id));
    pill.addEventListener("click", () => {
      source = id;
      renderContent();
      renderChips();
    });
    chips.append(pill);
  };
  add("all", "All", view.apps.length);
  for (const [id, count] of [...counts].sort((a, b) => sourceName(a[0]).localeCompare(sourceName(b[0])))) add(id, sourceName(id), count);
}

function renderContent() {
  const box = $("apps-content");
  box.replaceChildren();
  order = [];
  const words = searchWords(query);
  const pool = view.apps.filter((a) => (source === "all" || a.source === source) && matches(a, words));

  if (words.length > 0) {
    // A search shows one list: the best matches first, then the rest of the apps in the chosen order.
    const found = sortApps(pool, sort, view.usage);
    const starts = found.filter((a) => a.name.toLowerCase().startsWith(words[0]));
    const rest = found.filter((a) => !starts.includes(a));
    const list = section(`${found.length} found`, [...starts, ...rest], (a) => sourceName(a.source));
    if (list) box.append(list);
    else box.append(el("p", "muted", `No app matches “${query.trim()}”.`));
  } else {
    const favourites = pool.filter(isFavourite).sort(byName);
    const recent = pool
      .filter((a) => !isFavourite(a) && (view.usage[a.id]?.last ?? 0) > 0)
      .sort((a, b) => view.usage[b.id].last - view.usage[a.id].last)
      .slice(0, RECENT_SHOWN);
    const shown = new Set([...favourites, ...recent].map((a) => a.id));
    const all = sortApps(
      pool.filter((a) => !shown.has(a.id)),
      sort,
      view.usage,
    );
    for (const part of [
      section("Favourites", favourites, (a) => sourceName(a.source)),
      section("Recently used", recent, (a) => whenText(view.usage[a.id].last)),
      section("All apps", all, (a) => sourceName(a.source)),
    ]) {
      if (part) box.append(part);
    }
    if (order.length === 0) box.append(el("p", "muted", "No apps in this group."));
  }
  if (!order.some((a) => a.id === highlight)) highlight = order[0]?.id ?? null;
  paintHighlight();
}

function paintHighlight() {
  for (const tile of document.querySelectorAll<HTMLElement>("#apps-content .tile")) tile.classList.toggle("hl", tile.dataset.id === highlight);
  const search = $<HTMLInputElement>("apps-search");
  if (highlight) search.setAttribute("aria-activedescendant", `app-${highlight}`);
  else search.removeAttribute("aria-activedescendant");
}

function setHighlight(id: string | null, scroll: boolean) {
  highlight = id;
  paintHighlight();
  if (scroll && id) document.getElementById(`app-${id}`)?.scrollIntoView({ block: "nearest" });
}

function renderEmpty(): boolean {
  const state = machineState();
  const empty = $("apps-empty");
  const exists = machineExists();
  const noList = view.apps.length === 0;
  empty.hidden = !(!exists || noList);
  $("apps-view").hidden = !empty.hidden;
  if (empty.hidden) return false;

  const action = $<HTMLButtonElement>("apps-empty-action");
  action.hidden = true;
  $("apps-empty-add").hidden = !exists;
  let title = "No Windows apps yet";
  let text = "Once Windows is set up, its apps are listed here and open in their own windows.";
  if (exists && state === "running") {
    title = busy ? "Reading the apps from Windows…" : "No apps to show yet";
    text = busy ? "This takes a few seconds." : problem ? problem.text : "The list is read from Windows when it is ready.";
    if (!busy) {
      action.textContent = "Read the apps from Windows";
      action.hidden = false;
    }
  } else if (exists) {
    title = "Start Windows to see its apps";
    text = "The list of apps is read from Windows the first time it runs.";
    if (state === "created" || state === "stopped" || state === "failed") {
      action.textContent = "Start Windows";
      action.hidden = false;
    }
  }
  $("apps-empty-title").textContent = title;
  $("apps-empty-text").textContent = text;
  return true;
}

function renderProblem() {
  const box = $("apps-problem");
  box.hidden = problem === null;
  $("apps-problem-text").textContent = problem?.text ?? "";
  const action = $<HTMLButtonElement>("apps-problem-action");
  action.hidden = !problem?.action;
  action.textContent = problem?.action?.label ?? "";
}

function renderNote() {
  let text = note;
  if (!text && view.apps.length > 0) {
    text = `${view.apps.length} app${view.apps.length === 1 ? "" : "s"}`;
    if (view.fetched_at > 0) text += `, read from Windows ${agoText(view.fetched_at)}`;
  }
  $("apps-note").textContent = text;
}

function renderControls() {
  $("apps-mode").textContent = mode === "grid" ? "List" : "Grid";
  $("apps-mode").setAttribute("aria-label", mode === "grid" ? "Show the apps as a list" : "Show the apps as a grid");
  $<HTMLSelectElement>("apps-sort").value = sort;
  const refresh = $<HTMLButtonElement>("apps-refresh");
  refresh.disabled = busy || machineState() !== "running";
  refresh.textContent = busy ? "Reading…" : "Refresh";
  refresh.title = machineState() === "running" ? "Read the apps from Windows again" : "Windows must be running to read its apps";
}

function render() {
  drawnFor = machineState();
  if (renderEmpty()) {
    renderProblem();
    return;
  }
  renderControls();
  renderChips();
  renderContent();
  renderProblem();
  renderNote();
}

// ---- Actions -------------------------------------------------------------------

function showProblem(text: string, action?: { label: string; run: () => void }) {
  problem = { text, action };
  render();
}

async function refreshList() {
  if (busy) return;
  const id = selectedMachine();
  busy = true;
  problem = null;
  note = "Reading the apps from Windows…";
  render();
  try {
    const next = await api.appsRefresh(id);
    // Another machine was picked meanwhile: its page was reset, and this list is not its own.
    if (id !== selectedMachine()) return;
    view = next;
    note = "";
  } catch (e) {
    if (id !== selectedMachine()) return;
    note = "";
    problem = { text: errorText(e) };
  } finally {
    // After a pick the page was reset (and may be reading for the new machine): leave `busy` to that.
    if (id === selectedMachine()) busy = false;
  }
  render();
}

async function launch(app: App) {
  const state = machineState();
  if (state !== "running") {
    const startable = state === "created" || state === "stopped" || state === "failed" || state === "paused";
    showProblem(
      state === "paused" ? `Windows is paused. Resume it to open ${app.name}.` : `Windows is not running. Start it to open ${app.name}.`,
      startable ? { label: state === "paused" ? "Resume Windows" : "Start Windows", run: startMachine } : undefined,
    );
    return;
  }
  problem = null;
  note = `Opening ${app.name}…`;
  renderProblem();
  renderNote();
  const id = selectedMachine();
  try {
    await api.appLaunch(app.id, id);
    if (id !== selectedMachine()) return;
    const before = view.usage[app.id];
    view.usage[app.id] = { count: (before?.count ?? 0) + 1, last: Math.floor(Date.now() / 1000) };
    note = "";
  } catch (e) {
    if (id !== selectedMachine()) return;
    note = "";
    problem = { text: errorText(e) };
  }
  render();
}

async function setFavourite(app: App, favourite: boolean) {
  try {
    await api.appSetFavourite(app.id, favourite);
    view.favourites = view.favourites.filter((f) => f !== app.id);
    if (favourite) view.favourites.push(app.id);
    problem = null;
  } catch (e) {
    problem = { text: errorText(e) };
  }
  render();
}

/** Opens the form for a custom app, and takes the new list when it is saved. */
async function editApp(start: { edit?: App; copyOf?: App }) {
  hideMenu();
  const saved = await openAppForm(start);
  if (!saved) return;
  view = saved;
  problem = null;
  note = "";
  render();
}

async function removeApp(app: App) {
  const saved = await confirmRemove(app);
  if (!saved) return;
  view = saved;
  problem = null;
  render();
}

// ---- The right-click menu --------------------------------------------------------

function hideMenu() {
  $("apps-menu").hidden = true;
}

function showMenu(app: App, x: number, y: number) {
  const menu = $("apps-menu");
  menu.replaceChildren();
  const item = (label: string, run: () => void) => {
    const button = el("button", "", label);
    button.type = "button";
    button.setAttribute("role", "menuitem");
    button.addEventListener("click", () => {
      hideMenu();
      run();
    });
    menu.append(button);
  };
  item(`Open ${app.name}`, () => void launch(app));
  item(isFavourite(app) ? "Remove from favourites" : "Add to favourites", () => void setFavourite(app, !isFavourite(app)));
  if (app.source === "custom") {
    item("Edit…", () => void editApp({ edit: app }));
    item("Remove…", () => void removeApp(app));
  }
  item("Make a custom app from this…", () => void editApp({ copyOf: app }));
  menu.hidden = false;
  // Keep the whole menu on screen.
  const box = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(4, Math.min(x, window.innerWidth - box.width - 4))}px`;
  menu.style.top = `${Math.max(4, Math.min(y, window.innerHeight - box.height - 4))}px`;
  menu.querySelector("button")?.focus();
}

// ---- Keyboard -------------------------------------------------------------------

/** The app one step along `step` (-1 or 1) in reading order. */
function neighbour(step: number): string | null {
  if (order.length === 0) return null;
  const at = order.findIndex((a) => a.id === highlight);
  return order[Math.max(0, Math.min(order.length - 1, at + step))].id;
}

/** The app in the row above or below the highlighted one, nearest across. */
function vertical(direction: -1 | 1): string | null {
  const rect = (id: string | null) => (id ? document.getElementById(`app-${id}`)?.parentElement?.getBoundingClientRect() : undefined);
  const here = rect(highlight);
  if (!here) return neighbour(direction);
  let best: { id: string; dy: number; dx: number } | null = null;
  for (const app of order) {
    const r = rect(app.id);
    if (!r) continue;
    const dy = (r.top - here.top) * direction;
    if (dy < 4) continue;
    const dx = Math.abs(r.left - here.left);
    if (!best || dy < best.dy - 4 || (Math.abs(dy - best.dy) <= 4 && dx < best.dx)) best = { id: app.id, dy, dx };
  }
  return best?.id ?? highlight;
}

function onSearchKey(e: KeyboardEvent) {
  const next: Record<string, () => string | null> = {
    ArrowDown: () => vertical(1),
    ArrowUp: () => vertical(-1),
    // Left and right move through the apps only when there is no text to move through.
    ArrowRight: () => (query === "" ? neighbour(1) : highlight),
    ArrowLeft: () => (query === "" ? neighbour(-1) : highlight),
  };
  if (e.key in next) {
    if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && query !== "") return;
    e.preventDefault();
    setHighlight(next[e.key](), true);
  } else if (e.key === "Enter") {
    e.preventDefault();
    const app = order.find((a) => a.id === highlight);
    if (app) void launch(app);
  } else if (e.key === "Escape" && query !== "") {
    e.preventDefault();
    (e.target as HTMLInputElement).value = "";
    query = "";
    renderContent();
  }
}

// ---- The page -------------------------------------------------------------------

function pageShown(): boolean {
  return !$("apps").hidden && !document.hidden;
}

/** Asks Windows for the list when there is none and Windows is up (once per start). */
function maybeRead() {
  if (machineState() !== "running") {
    autoAsked = false;
    return;
  }
  if (loaded && !hasWindowsApps() && !autoAsked && !busy) {
    autoAsked = true;
    void refreshList();
  }
}

export async function openApps() {
  const id = selectedMachine();
  try {
    const next = await api.appsLoad(id);
    if (id !== selectedMachine()) return;
    view = next;
  } catch (e) {
    if (id !== selectedMachine()) return;
    problem = { text: errorText(e) };
  }
  loaded = true;
  render();
  maybeRead();
  $<HTMLInputElement>("apps-search").focus();
}

/** Forgets the list shown, when another machine is picked: each machine has its own. */
export function resetApps() {
  view = { apps: [], fetched_at: 0, favourites: [], usage: {} };
  loaded = false;
  autoAsked = false;
  busy = false;
  problem = null;
  note = "";
  highlight = null;
  render();
}

export function startAppsPage() {
  const search = $<HTMLInputElement>("apps-search");
  search.addEventListener("input", () => {
    query = search.value;
    renderContent();
  });
  search.addEventListener("keydown", onSearchKey);

  $("apps-mode").addEventListener("click", () => {
    mode = mode === "grid" ? "list" : "grid";
    remember("mode", mode);
    render();
  });
  $<HTMLSelectElement>("apps-sort").addEventListener("change", (e) => {
    sort = (e.target as HTMLSelectElement).value as Sort;
    remember("sort", sort);
    renderContent();
  });
  $("apps-refresh").addEventListener("click", () => void refreshList());
  $("apps-add").addEventListener("click", () => void editApp({}));
  $("apps-empty-add").addEventListener("click", () => void editApp({}));
  $("apps-empty-action").addEventListener("click", () => {
    if (machineState() === "running") void refreshList();
    else startMachine();
  });
  $("apps-problem-action").addEventListener("click", () => problem?.action?.run());
  $("apps-problem-close").addEventListener("click", () => {
    problem = null;
    renderProblem();
  });

  // The menu goes away on any click elsewhere, Escape, scrolling or resizing.
  document.addEventListener("click", (e) => {
    if (!$("apps-menu").contains(e.target as Node)) hideMenu();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") hideMenu();
    // Typing anywhere on the Apps page goes to the search box.
    if (pageShown() && document.activeElement === document.body && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) search.focus();
  });
  window.addEventListener("resize", hideMenu);
  $("apps").addEventListener("scroll", hideMenu);

  // The machine starts and stops while this page is open.
  window.setInterval(() => {
    if (!pageShown()) return;
    maybeRead();
    if (machineState() !== drawnFor) render();
    else renderNote();
  }, POLL_MS);

  void openApps();
}
