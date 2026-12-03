// Small helpers for building the page's rows. Text is always set as text, never
// as HTML, because it can come from files and from Podman's own messages.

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
