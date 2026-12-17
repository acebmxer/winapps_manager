import { describe, expect, it } from "vitest";
import { lineChart } from "./chart";

const points = (c: SVGSVGElement, cls: string) => c.querySelector(`.${cls}`)?.getAttribute("points") ?? "";

describe("lineChart", () => {
  it("draws only the grid when there is no data", () => {
    const c = lineChart([], 100, 120, "CPU");
    expect(c.querySelectorAll("line.grid")).toHaveLength(3);
    expect(c.querySelector(".line")).toBeNull();
  });

  it("draws no line when the maximum is not above zero", () => {
    expect(lineChart([1, 2], 0, 120, "CPU").querySelector(".line")).toBeNull();
  });

  it("is labelled for screen readers", () => {
    const c = lineChart([], 100, 120, "CPU use");
    expect(c.getAttribute("role")).toBe("img");
    expect(c.getAttribute("aria-label")).toBe("CPU use");
  });

  it("puts the newest sample at the right edge and 100% at the top", () => {
    const c = lineChart([0, 100], 100, 120, "CPU");
    const pts = points(c, "line").split(" ");
    expect(pts).toHaveLength(2);
    expect(pts[1].startsWith("300.0,")).toBe(true);
    expect(pts[1].endsWith(",2.0")).toBe(true);
    expect(pts[0].endsWith(",70.0")).toBe(true);
  });

  it("keeps values below zero and above the maximum inside the chart", () => {
    const pts = points(lineChart([-50, 500], 100, 2, "x"), "line").split(" ");
    expect(pts[0].endsWith(",70.0")).toBe(true);
    expect(pts[1].endsWith(",2.0")).toBe(true);
  });

  it("closes the filled area down to the bottom edge", () => {
    expect(points(lineChart([10, 20], 100, 120, "x"), "area")).toMatch(/^[\d.]+,72 .* [\d.]+,72$/);
  });
});
