/**
 * The parts of a drawing: cards, regions, lines and bars, placed by hand on one grid.
 * The site draws them in its pages with classes. A file for GitHub stands by itself, with the same looks written into it.
 */
import { esc } from "./html.mjs";

const FONT = "Figtree, -apple-system, 'Segoe UI', Helvetica, Arial, sans-serif";
const COLORS = {
  light: { plate: "#f4f4f5", card: "#fff", edge: "#d4d4d8", region: "#e6e6ea", ink: "#0a0a0a", quiet: "#5a5a63", line: "#71717a", blue: "#0058d6", tint: "#ebf2fd", before: "#d4d4d9", on: "#fff" },
  dark: { plate: "#1b1b1d", card: "#0f0f10", edge: "#3f3f45", region: "#29292c", ink: "#fafafa", quiet: "#a7a7b1", line: "#8e8e98", blue: "#6ea8ff", tint: "#131c2b", before: "#47474e", on: "#0a0a0a" },
};
const line = (color, width = 1.5) => (c) => `fill="none" stroke="${c[color]}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"`;
const words = (color, size, weight) => (c) => `fill="${c[color]}" font-size="${size}" font-weight="${weight}"`;
/** What each part looks like, for the files and for the site's style sheet. */
const PARTS = {
  "d-card": (c) => `fill="${c.card}" stroke="${c.edge}"`, "d-main": (c) => `fill="${c.tint}" stroke="${c.blue}" stroke-width="1.5"`,
  "d-region": (c) => `fill="${c.region}"`, "d-dot": (c) => `fill="${c.card}" stroke="${c.edge}"`, "d-rule": line("edge", 1),
  "d-icon": line("quiet"), "d-icon-main": line("blue"), "d-line": line("line"), "d-tip": (c) => `fill="${c.line}"`,
  "d-name": words("ink", 14, 600), "d-sub": words("quiet", 13, 400), "d-head": words("quiet", 13, 500), "d-code": (c) => `fill="${c.ink}" font-size="12" font-weight="400" font-family="ui-monospace, 'SF Mono', Menlo, Consolas, monospace"`,
  "d-before": (c) => `fill="${c.before}"`, "d-now": (c) => `fill="${c.blue}"`, "d-on": words("on", 13, 600), "d-bar": words("ink", 13, 600), "d-pause": (c) => `fill="${c.card}" stroke="${c.line}" stroke-width="1.5"`,
};

/** Line icons on a field of 20. */
const ICONS = {
  people: "M7.5 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM2 17v-1a4 4 0 0 1 4-4h3a4 4 0 0 1 4 4v1M13 3.3a3 3 0 0 1 0 5.4M15 12.3a4 4 0 0 1 3 3.7v1",
  shield: "M10 2.5 16.5 5v4.5c0 4-2.7 6.7-6.5 8-3.8-1.3-6.5-4-6.5-8V5L10 2.5ZM7.3 10l2 2 3.5-3.8",
  gateway: "M3 6h10M10 3l3 3-3 3M17 14H7M10 11l-3 3 3 3",
  code: "M7 5.5 2.5 10 7 14.5M13 5.5l4.5 4.5L13 14.5",
  clock: "M10 17.5a7.5 7.5 0 1 0 0-15 7.5 7.5 0 0 0 0 15ZM10 6v4l2.7 1.7",
  data: "M3.5 5c0-1.4 2.9-2.5 6.5-2.5s6.5 1.1 6.5 2.5-2.9 2.5-6.5 2.5S3.5 6.4 3.5 5ZM3.5 5v10c0 1.4 2.9 2.5 6.5 2.5s6.5-1.1 6.5-2.5V5M3.5 10c0 1.4 2.9 2.5 6.5 2.5s6.5-1.1 6.5-2.5",
  files: "M2.5 5.5a1.5 1.5 0 0 1 1.5-1.5h3.5l2 2.5H16a1.5 1.5 0 0 1 1.5 1.5v6.5a1.5 1.5 0 0 1-1.5 1.5H4a1.5 1.5 0 0 1-1.5-1.5v-9Z",
  key: "M6.5 13.5a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM10.5 9.5h7V13M14.5 9.5v2.5",
  send: "M17.5 2.5 9 11M17.5 2.5 12 17.5 9 11 2.5 8l15-5.5Z",
  card: "M3.5 4h13a1.5 1.5 0 0 1 1.5 1.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 2 14.5v-9A1.5 1.5 0 0 1 3.5 4ZM2 8.5h16M5.5 12.5h3",
  bank: "M3 8l7-4.5L17 8H3ZM5.5 8v6M10 8v6M14.5 8v6M3 16.5h14",
  queue: "M4 5.5h12M4 10h12M4 14.5h7",
};

const text = (cls, x, y, says, end = "") => `<text class="${cls}" x="${x}" y="${y}"${end ? ` text-anchor="${end}"` : ""}>${esc(says)}</text>`;
const box = (cls, x, y, w, h, r = 10) => `<rect class="${cls}" x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}"/>`;
const icon = (name, x, y, size = 18, main = false) => `<path class="${main ? "d-icon-main" : "d-icon"}" transform="translate(${x} ${y}) scale(${size / 20})" d="${ICONS[name]}"/>`;

/** Every card is this high, so that rows and lines meet. */
export const HIGH = 68;
/** A thing: its icon and name, and one quiet line that says what it does. */
export const card = (x, y, w, { icon: sign, name, says, main = false }) =>
  box(main ? "d-main" : "d-card", x, y, w, HIGH) + (sign ? icon(sign, x + 14, y + 15, 18, main) : "") + text("d-name", x + (sign ? 40 : 14), y + 29, name) + text("d-sub", x + 14, y + 51, says);
/** What belongs together. Its name stands where no line runs. */
export const region = (x, y, w, h, name, at) => box("d-region", x, y, w, h, 14) + text("d-head", ...at, name);
/** A line along the grid with round corners. The last point is where its head touches. */
export function arrow(...points) {
  const [[ax, ay], [bx, by]] = points.slice(-2), dx = Math.sign(bx - ax), dy = Math.sign(by - ay), end = [bx - dx * 5, by - dy * 5];
  const all = [...points.slice(0, -1), end];
  let d = `M${all[0]}`;
  for (let n = 1; n < all.length - 1; n++) {
    const [p, q, r] = [all[n - 1], all[n], all[n + 1]], toward = (o) => [q[0] + Math.sign(o[0] - q[0]) * 8, q[1] + Math.sign(o[1] - q[1]) * 8];
    d += `L${toward(p)}Q${q} ${toward(r)}`;
  }
  const side = ([x, y], n) => [x - dx * 7 + dy * n, y - dy * 7 + dx * n];
  return `<path class="d-line" d="${d}L${end}"/><path class="d-tip" d="M${side([bx, by], 4)}L${[bx, by]}L${side([bx, by], -4)}Z"/>`;
}
export const wire = (x, y, to) => `<path class="d-line" d="M${x},${y}H${to}"/>`;
export { box, icon, text };

/** The looks as rules for the site, by day and by night. */
export function rules() {
  const c = Object.fromEntries(Object.keys(COLORS.light).map((k) => [k, `light-dark(${COLORS.light[k]}, ${COLORS.dark[k]})`]));
  return Object.entries(PARTS).map(([cls, look]) => `.${cls} { ${[...look(c).matchAll(/([\w-]+)="([^"]+)"/g)].map(([, k, v]) => `${k}: ${v}${k === "font-size" ? "px" : ""}`).join("; ")}; }`).join("\n");
}

/** For the site: both arrangements in the page, and the style sheet shows the one that fits. */
export const inline = ({ wide, phone }, says) => `<figure class="drawing">${[["wide", wide], ["phone", phone]].map(([cls, one]) => `<svg class="${cls}" viewBox="0 0 ${one.size.join(" ")}" width="${one.size[0]}" height="${one.size[1]}" role="img" aria-label="${esc(says)}">${one.parts.join("")}</svg>`).join("")}</figure>`;

/** For GitHub: a file that stands by itself, on a plate of its own. */
export function alone({ size: [w, h], parts: all }, theme) {
  const c = COLORS[theme], pad = 24;
  const drawn = all.join("").replace(/class="([\w-]+)"/g, (_, cls) => { if (!PARTS[cls]) throw new Error(`No drawing has a part called ${cls}`); return PARTS[cls](c); });
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${-pad} ${-pad} ${w + 2 * pad} ${h + 2 * pad}" width="${w + 2 * pad}" height="${h + 2 * pad}" font-family="${FONT}"><rect x="${-pad}" y="${-pad}" width="${w + 2 * pad}" height="${h + 2 * pad}" rx="16" fill="${c.plate}"/>${drawn}</svg>\n`;
}
