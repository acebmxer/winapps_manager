import { beforeEach, describe, expect, it, vi } from "vitest";

// theme.ts reads the page and the desktop's accent when it loads, so each test
// loads a fresh copy with those stood in for.
const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

async function load(dark = false, accent: string | null = null) {
  vi.resetModules();
  invoke.mockReset();
  invoke.mockResolvedValue(accent);
  vi.stubGlobal("matchMedia", () => ({ matches: dark, addEventListener: () => {} }));
  const theme = await import("./theme");
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("system_accent"));
  await Promise.resolve();
  return theme;
}

const root = document.documentElement;

beforeEach(() => {
  localStorage.clear();
  delete root.dataset.theme;
  root.removeAttribute("style");
});

describe("applyTheme", () => {
  it("sets and clears the page's theme and remembers it", async () => {
    const { applyTheme, cachedTheme } = await load();
    applyTheme("dark");
    expect(root.dataset.theme).toBe("dark");
    expect(cachedTheme()).toBe("dark");
    applyTheme("system");
    expect(root.dataset.theme).toBeUndefined();
    expect(cachedTheme()).toBe("system");
  });
});

describe("cachedTheme", () => {
  it("is system when nothing or something unknown was stored", async () => {
    const { cachedTheme } = await load();
    expect(cachedTheme()).toBe("system");
    localStorage.setItem("theme", "purple");
    expect(cachedTheme()).toBe("system");
  });
});

describe("accent", () => {
  it("sets the accent variables from the desktop's colour", async () => {
    const { applyTheme } = await load(false, "#3584e4");
    applyTheme("light");
    expect(root.style.getPropertyValue("--accent")).toBe("#3584e4");
    expect(root.style.getPropertyValue("--accent-soft")).toMatch(/^#[0-9a-f]{6}$/);
    expect(root.style.getPropertyValue("--accent-text")).toMatch(/^#[0-9a-f]{6}$/);
  });

  it("leaves the stylesheet's colours alone without a desktop accent", async () => {
    const { applyTheme } = await load(false, null);
    applyTheme("light");
    expect(root.style.getPropertyValue("--accent")).toBe("");
  });

  it("ignores a colour that is not #rrggbb", async () => {
    const { applyTheme } = await load(false, "red");
    applyTheme("light");
    expect(root.style.getPropertyValue("--accent")).toBe("");
  });

  it("makes the text on the soft accent readable in both themes", async () => {
    const lum = (hex: string) => {
      const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((s) => (s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4));
      return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    };
    for (const t of ["light", "dark"] as const) {
      const { applyTheme } = await load(false, "#f5c211");
      applyTheme(t);
      const a = lum(root.style.getPropertyValue("--accent-soft"));
      const b = lum(root.style.getPropertyValue("--accent-text"));
      expect((Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)).toBeGreaterThanOrEqual(4.5);
    }
  });
});
