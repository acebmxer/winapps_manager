import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Live, MachineInfo, MachineState } from "./api";

const machineLive = vi.fn<() => Promise<Live>>();
const machineInfo = vi.fn<() => Promise<MachineInfo>>();
const syncClockApi = vi.fn<() => Promise<boolean>>();
/** The machine the pages work with. */
let picked = "main";
vi.mock("./api", () => ({
  api: { machineLive: () => machineLive(), machineInfo: () => machineInfo(), syncClock: () => syncClockApi() },
  selectedMachine: () => picked,
  errorText: (e: unknown) => String(e),
}));

const metrics = { cpu_percent: 50, cpu_mhz: 3000, ram_used_mb: 1024, ram_total_mb: 4096, disk_used_gb: 10, disk_total_gb: 100 };
const liveOk = (over: Partial<Live> = {}): Live => ({ guest_online: true, metrics, rdp_connected: false, ...over });
const info = (over: Partial<MachineInfo> = {}): MachineInfo => ({ runtime: "podman", guest_version: "1", guest_current: true, windows: null, ...over });

// live.ts keeps its state in the module, so every test loads a fresh copy.
async function load() {
  vi.resetModules();
  return import("./live");
}

/** Runs one poll (the 5 second timer) and the work it starts. */
async function tick() {
  await vi.advanceTimersByTimeAsync(5000);
}

beforeEach(() => {
  picked = "main";
  vi.useFakeTimers();
  machineLive.mockReset();
  machineInfo.mockReset().mockResolvedValue(info());
  syncClockApi.mockReset().mockResolvedValue(true);
});
afterEach(() => vi.useRealTimers());

describe("noteState", () => {
  it("records changes of state, newest first", async () => {
    const l = await load();
    l.noteState("stopped");
    l.noteState("running");
    l.noteState("paused");
    expect(l.getEvents().map((e) => e.text)).toEqual(["Windows was paused", "Windows is running"]);
  });

  it("does not record the first state seen or a repeat", async () => {
    const l = await load();
    l.noteState("running");
    l.noteState("running");
    expect(l.getEvents()).toHaveLength(0);
  });

  it("forgets the live numbers when the machine is not running", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk());
    let state: MachineState = "running";
    l.startLive(() => state, () => {});
    await tick();
    expect(l.getLive()).not.toBeNull();
    state = "stopped";
    l.noteState("stopped");
    expect(l.getLive()).toBeNull();
    expect(l.getInfo()).toBeNull();
  });
});

describe("note", () => {
  it("keeps only the newest 60 events", async () => {
    const l = await load();
    for (let i = 0; i < 75; i++) l.note(`event ${i}`);
    expect(l.getEvents()).toHaveLength(60);
    expect(l.getEvents()[0].text).toBe("event 74");
  });
});

describe("polling", () => {
  it("adds a history sample as percentages", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    expect(l.getHistory()).toEqual([{ cpu: 50, ram: 25, disk: 10 }]);
  });

  it("does not divide by a total of zero", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk({ metrics: { ...metrics, ram_total_mb: 0, disk_total_gb: 0 } }));
    l.startLive(() => "running", () => {});
    await tick();
    expect(l.getHistory()[0]).toEqual({ cpu: 50, ram: 0, disk: 0 });
  });

  it("keeps ten minutes of history", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await vi.advanceTimersByTimeAsync(5000 * (l.HISTORY_SLOTS + 10));
    expect(l.getHistory()).toHaveLength(l.HISTORY_SLOTS);
  });

  it("asks nothing while the machine is not running", async () => {
    const l = await load();
    l.startLive(() => "stopped", () => {});
    await tick();
    expect(machineLive).not.toHaveBeenCalled();
  });

  it("carries on after a failed poll", async () => {
    const l = await load();
    machineLive.mockRejectedValueOnce(new Error("no")).mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    expect(l.getLive()).toBeNull();
    await tick();
    expect(l.getLive()).not.toBeNull();
  });

  it("says when the WinApps service answers or stops answering", async () => {
    const l = await load();
    machineLive.mockResolvedValueOnce(liveOk()).mockResolvedValueOnce(liveOk({ guest_online: false, metrics: null }));
    l.startLive(() => "running", () => {});
    await tick();
    await tick();
    expect(l.getEvents().map((e) => e.text)).toEqual(["The WinApps service stopped answering", "The WinApps service answered"]);
  });

  it("offers the guest update once per start of the machine", async () => {
    const l = await load();
    const offer = vi.fn();
    l.onGuestOutdated(offer);
    machineInfo.mockResolvedValue(info({ guest_current: false }));
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    l.reloadInfo();
    await tick();
    expect(offer).toHaveBeenCalledTimes(1);
  });

  it("notes when the machine's details cannot be read", async () => {
    const l = await load();
    machineInfo.mockRejectedValue("boom");
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    expect(l.getEvents().some((e) => e.text.startsWith("Could not read the machine's details"))).toBe(true);
  });

  it("sets the Windows clock after the computer slept", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    vi.setSystemTime(Date.now() + 60_000);
    await tick();
    expect(syncClockApi).toHaveBeenCalled();
    expect(l.getEvents()[0].text).toBe("The Windows clock was set (the computer woke up)");
  });
});

describe("picking another machine", () => {
  it("forgets what was read about the machine that was shown", async () => {
    const l = await load();
    machineLive.mockResolvedValue(liveOk());
    l.startLive(() => "running", () => {});
    await tick();
    l.note("something happened");
    expect(l.getLive()).not.toBeNull();
    expect(l.getHistory()).toHaveLength(1);
    l.resetLive();
    expect(l.getLive()).toBeNull();
    expect(l.getInfo()).toBeNull();
    expect(l.getHistory()).toEqual([]);
    expect(l.getEvents()).toEqual([]);
  });

  it("does not take in the numbers of a machine that stopped being the picked one while they were asked for", async () => {
    const l = await load();
    machineLive.mockImplementation(async () => {
      picked = "other";
      return liveOk();
    });
    l.startLive(() => "running", () => {});
    await tick();
    expect(l.getLive()).toBeNull();
    expect(l.getHistory()).toEqual([]);
    expect(machineInfo).not.toHaveBeenCalled();
  });

  it("does not note a clock that was set on a machine that is no longer shown", async () => {
    const l = await load();
    syncClockApi.mockImplementation(async () => {
      picked = "other";
      return true;
    });
    await l.syncClock("test");
    expect(l.getEvents()).toEqual([]);
  });
});

describe("syncClock", () => {
  it("says so when it fails", async () => {
    const l = await load();
    syncClockApi.mockRejectedValue("denied");
    await l.syncClock("test");
    expect(l.getEvents()[0].text).toBe("The Windows clock could not be set: denied");
  });
});
