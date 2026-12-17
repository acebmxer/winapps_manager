// A small line chart drawn as SVG: no library, the colours come from the page's
// own variables so it follows the light and dark theme.

const NS = "http://www.w3.org/2000/svg";
const W = 300;
const H = 72;

function svg<K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string>): SVGElementTagNameMap[K] {
  const node = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
}

/**
 * A chart of `values` (oldest first) from 0 up to `max`, spread over the width
 * for `slots` samples so it fills from the right as data arrives.
 */
export function lineChart(values: number[], max: number, slots: number, label: string): SVGSVGElement {
  const chart = svg("svg", { viewBox: `0 0 ${W} ${H}`, class: "chart", role: "img", "aria-label": label, preserveAspectRatio: "none" });
  for (const y of [0.25, 0.5, 0.75]) chart.append(svg("line", { x1: "0", x2: String(W), y1: String(H * y), y2: String(H * y), class: "grid" }));
  if (values.length === 0 || max <= 0) return chart;
  const step = W / Math.max(1, slots - 1);
  const x0 = W - (values.length - 1) * step;
  const points = values.map((v, i) => `${(x0 + i * step).toFixed(1)},${(H - 2 - (Math.min(Math.max(v, 0), max) / max) * (H - 4)).toFixed(1)}`);
  const last = points[points.length - 1].split(",")[0];
  chart.append(svg("polygon", { points: `${x0.toFixed(1)},${H} ${points.join(" ")} ${last},${H}`, class: "area" }));
  chart.append(svg("polyline", { points: points.join(" "), class: "line" }));
  return chart;
}
