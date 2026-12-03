import { describe, expect, it } from "vitest";
import { ask, button, el, field, row, textInput } from "./ui";

describe("el", () => {
  it("sets the text as text, never as HTML", () => {
    const n = el("div", "x", "<b>hi</b>");
    expect(n.textContent).toBe("<b>hi</b>");
    expect(n.querySelector("b")).toBeNull();
    expect(n.className).toBe("x");
  });
});

describe("row", () => {
  it("shows the title, the description and the value", () => {
    const r = row("CPU", "cores", "4");
    expect(r.querySelector(".title")?.textContent).toBe("CPU");
    expect(r.textContent).toContain("cores");
    expect(r.querySelector(".value")?.textContent).toBe("4");
  });

  it("leaves out the value when none is given", () => {
    expect(row("CPU").querySelector(".value")).toBeNull();
  });
});

describe("button", () => {
  it("does not submit a form", () => {
    expect(button("Go").type).toBe("button");
  });
});

describe("field", () => {
  it("puts the name, the input and the hint in one label", () => {
    const input = textInput("a", "b");
    const f = field("Name", input, "a hint");
    expect(f.tagName).toBe("LABEL");
    expect(f.contains(input)).toBe(true);
    expect(f.querySelector(".hint")?.textContent).toBe("a hint");
  });
});

describe("textInput", () => {
  it("starts with the value and placeholder and turns off autocomplete", () => {
    const i = textInput("v", "p");
    expect(i.value).toBe("v");
    expect(i.placeholder).toBe("p");
    expect(i.autocomplete).toBe("off");
  });
});

// jsdom has no modal dialogs, so these two methods are stood in for.
function dialog(): HTMLDialogElement {
  const d = document.createElement("dialog");
  d.showModal = () => {};
  d.close = () => d.dispatchEvent(new Event("close"));
  return d;
}

describe("ask", () => {
  it("resolves with what finish was given", async () => {
    const d = dialog();
    // finish is called later, as a button click would (ui.ts adds its listener after fill returns).
    const result = ask<string>(d, (finish) => void setTimeout(() => finish("yes")));
    await expect(result).resolves.toBe("yes");
  });

  it("resolves with null when the dialog is closed without an answer", async () => {
    const d = dialog();
    const result = ask<string>(d, () => {});
    d.close();
    await expect(result).resolves.toBeNull();
  });
});
