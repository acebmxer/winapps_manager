// Small helpers for building the page's rows. Text is always set as text, never
// as HTML, because it can come from files and from the container program's own messages.

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, className?: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

/** A settings-style row: a name with a short description on the left, a value on the right. */
export function row(title: string, description?: string, value?: string): HTMLDivElement {
  const r = el("div", "row");
  const label = el("div", "label");
  label.append(el("span", "title", title));
  if (description) label.append(el("span", "", description));
  r.append(label);
  if (value !== undefined) r.append(el("span", "value", value));
  return r;
}

/** A button that does not submit a form. */
export function button(label: string, className = "btn"): HTMLButtonElement {
  const b = el("button", className, label);
  b.type = "button";
  return b;
}

/** A labelled form field: the name above the input, an optional hint below. */
export function field(label: string, input: HTMLElement, hint?: string): HTMLElement {
  const box = el("label", "field");
  box.append(el("span", "name", label), input);
  if (hint) box.append(el("span", "hint", hint));
  return box;
}

export function textInput(value: string, placeholder = ""): HTMLInputElement {
  const input = el("input");
  input.type = "text";
  input.value = value;
  input.placeholder = placeholder;
  input.autocomplete = "off";
  input.spellcheck = false;
  return input;
}

/** Shows `dialog` and resolves with what `finish` was given (null when it was closed with Escape). */
export function ask<T>(dialog: HTMLDialogElement, fill: (finish: (result: T | null) => void) => void): Promise<T | null> {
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
