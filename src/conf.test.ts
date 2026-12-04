import { describe, expect, it } from "vitest";
import { flagsToLines, linesToFlags } from "./conf";

describe("FreeRDP arguments in winapps.conf", () => {
  it("are one per line in the text box and separated by spaces in the file", () => {
    expect(flagsToLines("/cert:tofu  /sound +span /monitors:1,0")).toBe("/cert:tofu\n/sound\n+span\n/monitors:1,0");
    expect(flagsToLines("")).toBe("");
    expect(linesToFlags("/cert:tofu\n\n  /sound  \n+span\n")).toBe("/cert:tofu /sound +span");
    expect(linesToFlags("")).toBe("");
    expect(linesToFlags(flagsToLines("/a /b:1,2"))).toBe("/a /b:1,2");
  });

  it("cannot hold an argument with a space, which the file would split in two", () => {
    expect(() => linesToFlags("/sound\n/title:My Windows")).toThrow(/"\/title:My Windows" has a space/);
  });
});
