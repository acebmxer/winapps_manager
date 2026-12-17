import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Change, WinappsConf } from "./api";

let file: WinappsConf;
const saved: Record<string, string>[] = [];
vi.mock("./api", () => ({
  api: {
    winappsConf: async () => file,
    saveWinappsConf: async (values: Record<string, string>) => {
      saved.push(values);
      file = { ...file, exists: true, values: { ...file.values, ...Object.fromEntries(Object.entries(values).filter(([, v]) => v !== "")) } };
      return file;
    },
    previewWinappsSync: async () => [] as Change[],
  },
  selectedMachine: () => "main",
  errorText: (e: unknown) => String(e),
}));
vi.mock("./machines", () => ({ currentMachine: () => null }));

import { renderWinapps } from "./winapps";

const rows = () => Array.from(document.querySelectorAll<HTMLElement>("#winapps-rows .row"));
const rowOf = (title: string) => rows().find((r) => r.querySelector(".title")?.textContent === title)!;

beforeEach(async () => {
  document.body.innerHTML = '<div id="winapps-rows"></div>';
  saved.length = 0;
  file = { path: "/h/.config/winapps/winapps.conf", exists: true, has_password: true, values: { RDP_USER: "u", BOOT_TIMEOUT: "90", HIDEF: "off" } };
  await renderWinapps();
});

describe("Settings → WinApps", () => {
  it("shows the machine's lines read-only and every other setting of the file to change", () => {
    expect(rowOf("Windows user").querySelector(".value")?.textContent).toBe("u");
    expect(rowOf("Windows user").querySelector("input, select")).toBeNull();
    expect((rowOf("Boot timeout").querySelector("input") as HTMLInputElement).value).toBe("90");
    expect((rowOf("High-definition app windows").querySelector("select") as HTMLSelectElement).value).toBe("off");
    expect((rowOf("Port check timeout").querySelector("input") as HTMLInputElement).placeholder, "WinApps' own value shows when the line is missing").toBe("5");
  });

  it("writes a changed value to the file and shows the file again", async () => {
    const input = rowOf("Boot timeout").querySelector("input") as HTMLInputElement;
    input.value = "200";
    input.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(saved).toEqual([{ BOOT_TIMEOUT: "200" }]));
  });

  it("takes a setting out of the file when it is set to 'Not set'", async () => {
    const select = rowOf("High-definition app windows").querySelector("select") as HTMLSelectElement;
    select.value = "";
    select.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(saved).toEqual([{ HIDEF: "" }]));
  });

  it("says the file will be created when there is none", async () => {
    file = { path: "/h/.config/winapps/winapps.conf", exists: false, has_password: false, values: {} };
    await renderWinapps();
    expect(rowOf("winapps.conf").textContent).toContain("is created when a setting here is changed");
  });
});
