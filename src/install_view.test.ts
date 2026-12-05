import { beforeEach, describe, expect, it, vi } from "vitest";
import type { InstallStatus } from "./api";

const api = vi.hoisted(() => ({
  installStatus: vi.fn(),
  installCancel: vi.fn(async () => {}),
  openBrowserView: vi.fn(async () => {}),
}));

vi.mock("./api", () => ({ api }));

import { renderInstall, showInstall, stopInstallView } from "./install_view";

const status = (machine: string, over: Partial<InstallStatus> = {}): InstallStatus => ({
  machine,
  name: `Windows ${machine}`,
  running: true,
  done: false,
  error: null,
  steps: [{ id: "windows", title: "Install Windows", state: "running", detail: "" }],
  log: [],
  browser_url: "http://127.0.0.1:47401/",
  ...over,
});

const actions = { ready: vi.fn(), retry: vi.fn() };
const buttonNamed = (root: HTMLElement, text: string) => [...root.querySelectorAll("button")].find((b) => b.textContent === text);

describe("one machine's install", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    stopInstallView();
  });

  it("opens the browser view and cancels the machine that is installing, not another one", () => {
    const root = document.createElement("div");
    renderInstall(root, status("second"), actions);
    buttonNamed(root, "Watch Windows in the browser")!.click();
    buttonNamed(root, "Cancel install")!.click();
    expect(api.openBrowserView).toHaveBeenCalledWith("second");
    expect(api.installCancel).toHaveBeenCalledWith("second");
  });

  it("names the machine and offers what fits how the install ended", () => {
    const root = document.createElement("div");
    renderInstall(root, status("a", { running: false, done: true }), actions);
    expect(root.textContent).toContain("Windows is ready: Windows a");
    buttonNamed(root, "Open the machine")!.click();
    expect(actions.ready).toHaveBeenCalledWith("a");

    renderInstall(root, status("b", { running: false, error: "It broke" }), actions);
    expect(root.textContent).toContain("The install stopped: Windows b");
    expect(buttonNamed(root, "Cancel install")).toBeUndefined();
    buttonNamed(root, "Back to the setup")!.click();
    expect(actions.retry).toHaveBeenCalledWith("b");
  });

  it("shows the install of the machine asked for, even while another one installs", async () => {
    api.installStatus.mockImplementation(async (machine: string) => status(machine, { log: [`log of ${machine}`] }));
    const one = document.createElement("div");
    const two = document.createElement("div");
    showInstall(one, "one", actions);
    await vi.waitFor(() => expect(one.textContent).toContain("log of one"));
    // Another machine is picked: the first one's view stops, the second shows its own install.
    showInstall(two, "two", actions);
    await vi.waitFor(() => expect(two.textContent).toContain("log of two"));
    expect(two.textContent).not.toContain("log of one");
    stopInstallView();
  });
});
