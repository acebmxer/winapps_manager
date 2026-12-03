// The picture beside an app's name: its icon, or two letters on a colour that is
// the same every time for the same name.
import { el } from "./ui";

/** An icon address the Rust side made (a PNG, JPEG, GIF, WebP or SVG picture as base64). */
export const isIcon = (icon: string | null | undefined): icon is string =>
  typeof icon === "string" && /^data:image\/(png|jpeg|gif|webp|svg\+xml);base64,[A-Za-z0-9+/=]+$/.test(icon);

/** A colour for an app without an icon, the same one every time. */
function colourFor(name: string): string {
  let h = 0;
  for (const c of name) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return `hsl(${h % 360} 45% 38%)`;
}

function letters(name: string): string {
  const words = name.trim().split(/\s+/);
  const first = Array.from(words[0] ?? "?")[0] ?? "?";
  const second = words.length > 1 ? (Array.from(words[1])[0] ?? "") : "";
  return (first + second).toUpperCase();
}

export function iconFor(name: string, icon: string | null | undefined): HTMLElement {
  if (isIcon(icon)) {
    const img = el("img", "ic");
    img.src = icon;
    img.alt = "";
    img.draggable = false;
    return img;
  }
  const tile = el("div", "ic letters", letters(name));
  tile.style.background = colourFor(name);
  tile.setAttribute("aria-hidden", "true");
  return tile;
}
