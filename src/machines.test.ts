import { describe, expect, it, vi } from "vitest";
import type { MachineConfig } from "./api";

// The pieces of machines.ts that need no window.
vi.mock("./api", () => ({ api: {}, selectedMachine: () => "", setSelectedMachine: () => {} }));
vi.mock("./prefs", () => ({ saveSettings: async () => null, settings: { machine: "" }, settingsLoaded: Promise.resolve() }));

import { chooseMachine, installLabel, pickerLabel, suggestName } from "./machines";

const machine = (id: string, name: string) => ({ id, name }) as MachineConfig;

describe("chooseMachine", () => {
  it("keeps the first wanted machine that exists", () => {
    expect(chooseMachine(["a", "b", "c"], "b", "c")).toBe("b");
    expect(chooseMachine(["a", "b", "c"], "gone", "c")).toBe("c");
  });

  it("falls back to the first machine, and to none", () => {
    expect(chooseMachine(["a", "b"], "gone", "")).toBe("a");
    expect(chooseMachine(["a", "b"])).toBe("a");
    expect(chooseMachine([], "a")).toBe("");
  });
});

describe("suggestName", () => {
  it("is the wanted name while no machine has it", () => {
    expect(suggestName("Windows 11 Pro", [])).toBe("Windows 11 Pro");
    expect(suggestName("Windows 11 Pro", ["Windows 10 Pro"])).toBe("Windows 11 Pro");
  });

  it("adds the first number that is free, ignoring capitals and spaces around", () => {
    expect(suggestName("Windows 11 Pro", ["windows 11 pro "])).toBe("Windows 11 Pro 2");
    expect(suggestName("Windows 11 Pro", ["Windows 11 Pro", "Windows 11 Pro 2"])).toBe("Windows 11 Pro 3");
  });
});

describe("pickerLabel", () => {
  it("is the name, with the id added only for machines that share one", () => {
    const all = [machine("main", "Work"), machine("m1", "Play"), machine("m2", "Play")];
    expect(pickerLabel(all[0], all)).toBe("Work");
    expect(pickerLabel(all[1], all)).toBe("Play (m1)");
    expect(pickerLabel(all[2], all)).toBe("Play (m2)");
  });
});

describe("machines that are installing", () => {
  it("are told apart in the picker", () => {
    const base = { machine: "b", name: "Windows 11 LTSC", running: true, done: false, error: null, steps: [], log: [], browser_url: null };
    expect(installLabel(base)).toBe("Windows 11 LTSC (installing)");
    expect(installLabel({ ...base, running: false, error: "x" })).toBe("Windows 11 LTSC (install stopped)");
  });

  it("can be the picked machine, which is not one of the saved ones", () => {
    expect(chooseMachine(["a", "b"], "b", "a")).toBe("b");
  });
});
