// The boxes for custom apps: the form that adds, edits or copies one, and the
// question before one is removed. A custom app is a program in Windows the
// person points at by its path; it opens in its own window like any other app.
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, type App, type AppsView } from "./api";
import { iconFor, isIcon } from "./icon";
import { machineState } from "./machine";
import { el } from "./ui";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** Shows `dialog` and resolves with what `finish` was given (null when it was closed with Escape). */
function ask<T>(dialog: HTMLDialogElement, fill: (finish: (result: T | null) => void) => void): Promise<T | null> {
  return new Promise((resolve) => {
    let result: T | null = null;
    fill((r) => {
      result = r;
      dialog.close();
    });
    dialog.addEventListener("close", () => resolve(result), { once: true });
    dialog.showModal();
  });
}

function field(label: string, input: HTMLElement, hint?: string): HTMLElement {
  const box = el("label", "field");
  box.append(el("span", "name", label), input);
  if (hint) box.append(el("span", "hint", hint));
  return box;
}

function textInput(value: string, placeholder = ""): HTMLInputElement {
  const input = el("input");
  input.type = "text";
  input.value = value;
  input.placeholder = placeholder;
  input.autocomplete = "off";
  input.spellcheck = false;
  return input;
}

function button(label: string, className = "btn"): HTMLButtonElement {
  const b = el("button", className, label);
  b.type = "button";
  return b;
}

const PICTURE_TYPES = ["png", "jpg", "jpeg", "gif", "webp", "svg"];

/**
 * The form. `edit` changes that custom app; `copyOf` starts a new one with the
 * values of another app (any app, so a Start menu program can be changed to
 * open with other arguments). Resolves with the page's new list, or null when
 * the person closed the form.
 */
export function openAppForm(start: { edit?: App; copyOf?: App }): Promise<AppsView | null> {
  const dialog = $<HTMLDialogElement>("app-form");
  const from = start.edit ?? start.copyOf;
  return ask<AppsView>(dialog, (finish) => {
    let icon: string | null = isIcon(from?.icon) ? from.icon : null;

    const title = el("h1", "", start.edit ? `Edit ${start.edit.name}` : start.copyOf ? `Custom app from ${start.copyOf.name}` : "Add an app");
    const lead = el(
      "p",
      "muted",
      "Opens a program that is in Windows in its own window. Give its path as Windows sees it, for example C:\\Program Files\\Tool\\tool.exe.",
    );
    const name = textInput(start.copyOf ? `${start.copyOf.name} (custom)` : (from?.name ?? ""), "Name shown in the list");
    const path = textInput(from?.path ?? "", "C:\\Program Files\\…\\program.exe");
    const args = textInput(from?.args ?? "", "Optional");

    // The icon: a preview and what can change it.
    const preview = el("span", "icon-preview");
    const pictureNote = el("span", "hint picture-note");
    const choose = button("Choose a picture…");
    const fromWindows = button("Use the program’s icon");
    const clear = button("Remove picture", "btn quiet");
    const drawIcon = () => {
      preview.replaceChildren(iconFor(name.value || "?", icon));
      clear.hidden = icon === null;
    };
    const running = () => machineState() === "running";
    const updateWindowsButton = () => {
      fromWindows.disabled = !running() || path.value.trim() === "";
      fromWindows.title = running() ? "Read the icon from the program in Windows" : "Windows has to be running to read a program's icon";
    };
    drawIcon();
    updateWindowsButton();
    name.addEventListener("input", drawIcon);
    path.addEventListener("input", updateWindowsButton);

    choose.addEventListener("click", async () => {
      const file = await open({ multiple: false, title: "Choose a picture for the app", filters: [{ name: "Pictures", extensions: PICTURE_TYPES }] });
      if (typeof file !== "string") return;
      try {
        icon = await api.appIconFromFile(file);
        pictureNote.textContent = "";
      } catch (e) {
        pictureNote.textContent = errorText(e);
      }
      drawIcon();
    });
    fromWindows.addEventListener("click", async () => {
      fromWindows.disabled = true;
      try {
        const found = await api.appIconFromWindows(path.value);
        if (found) icon = found;
        pictureNote.textContent = found ? "" : "Windows has no icon for that file. Check the path.";
      } catch (e) {
        pictureNote.textContent = errorText(e);
      }
      drawIcon();
      updateWindowsButton();
    });
    clear.addEventListener("click", () => {
      icon = null;
      pictureNote.textContent = "";
      drawIcon();
    });
    const iconRow = el("div", "field");
    iconRow.append(el("span", "name", "Icon"));
    const iconControls = el("div", "icon-row");
    iconControls.append(preview, choose, fromWindows, clear);
    iconRow.append(iconControls, pictureNote);

    const problem = el("p", "problem");
    problem.hidden = true;
    problem.setAttribute("role", "alert");
    const save = button(start.edit ? "Save" : "Add app", "btn primary");
    const cancel = button("Cancel");
    const nav = el("div", "nav");
    nav.append(save, cancel);

    save.addEventListener("click", async () => {
      save.disabled = true;
      problem.hidden = true;
      try {
        // No picture chosen: take the program's own icon when Windows can give it.
        if (icon === null && running() && path.value.trim() !== "") {
          icon = await api.appIconFromWindows(path.value).catch(() => null);
        }
        finish(await api.customAppSave({ id: start.edit?.id ?? null, name: name.value, path: path.value, args: args.value, icon }));
      } catch (e) {
        problem.textContent = errorText(e);
        problem.hidden = false;
        save.disabled = false;
      }
    });
    cancel.addEventListener("click", () => dialog.close());

    dialog.replaceChildren(title, lead, field("Name", name), field("Program in Windows", path), field("Arguments", args, "Passed to the program when it starts"), iconRow, problem, nav);
    name.focus();
  });
}

/** The question before a custom app is removed. Resolves with the page's new list, or null. */
export function confirmRemove(app: App): Promise<AppsView | null> {
  const dialog = $<HTMLDialogElement>("app-confirm");
  return ask<AppsView>(dialog, (finish) => {
    const title = el("h1", "", `Remove ${app.name}?`);
    const text = el("p", "muted", "It is taken out of your custom apps, and off Favourites. The program in Windows is not touched.");
    const problem = el("p", "problem");
    problem.hidden = true;
    problem.setAttribute("role", "alert");
    const remove = button("Remove", "btn danger");
    const cancel = button("Cancel");
    const nav = el("div", "nav");
    nav.append(remove, cancel);
    remove.addEventListener("click", async () => {
      remove.disabled = true;
      try {
        finish(await api.customAppRemove(app.id));
      } catch (e) {
        problem.textContent = errorText(e);
        problem.hidden = false;
        remove.disabled = false;
      }
    });
    cancel.addEventListener("click", () => dialog.close());
    dialog.replaceChildren(title, text, problem, nav);
    cancel.focus();
  });
}
