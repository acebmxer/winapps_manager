import { describe, expect, it } from "vitest";
import { iconFor, isIcon } from "./icon";

const PNG = "data:image/png;base64,iVBORw0KGgo=";

describe("isIcon", () => {
  it("accepts base64 pictures the Rust side makes", () => {
    for (const t of ["png", "jpeg", "gif", "webp", "svg+xml"]) expect(isIcon(`data:image/${t};base64,QUJD`)).toBe(true);
  });

  it("refuses anything else", () => {
    expect(isIcon(null)).toBe(false);
    expect(isIcon(undefined)).toBe(false);
    expect(isIcon("")).toBe(false);
    expect(isIcon("https://example.com/a.png")).toBe(false);
    expect(isIcon("data:text/html;base64,QUJD")).toBe(false);
    expect(isIcon("data:image/png;base64,QUJD\"onerror=\"x")).toBe(false);
  });
});

describe("iconFor", () => {
  it("shows the picture when there is one", () => {
    const n = iconFor("Word", PNG) as HTMLImageElement;
    expect(n.tagName).toBe("IMG");
    expect(n.getAttribute("src")).toBe(PNG);
  });

  it("shows two letters otherwise", () => {
    expect(iconFor("microsoft word", null).textContent).toBe("MW");
    expect(iconFor("notepad", null).textContent).toBe("N");
  });

  it("copes with an empty name", () => {
    expect(iconFor("   ", null).textContent).toBe("?");
  });

  it("gives the same name the same colour every time", () => {
    const a = (iconFor("Excel", null) as HTMLElement).style.background;
    const b = (iconFor("Excel", null) as HTMLElement).style.background;
    expect(a).toBe(b);
    expect(a).not.toBe("");
  });
});
