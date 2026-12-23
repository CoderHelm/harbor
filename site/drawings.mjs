/**
 * The drawings of the docs. Each is arranged twice: `wide` for a page and `phone` for a phone.
 * `npm run draw` writes them to docs/images/drawings for GitHub. The site draws them from here.
 */
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { alone, arrow, box, card, HIGH, icon, region, text, wire } from "./lib/draw.mjs";

export const FOLDER = "docs/images/drawings";

const people = { icon: "people", name: "Who asks", says: "Staff, website, partners" };
const edge = { icon: "shield", name: "CloudFront", says: "Cache and firewall" };
const gateway = { icon: "gateway", name: "API Gateway", says: "Hands each request on" };
const api = { icon: "code", name: "API function", says: "Answers the request" };
const worker = { icon: "clock", name: "Worker function", says: "Does the longer work" };
const data = { icon: "data", name: "Database", says: "Aurora PostgreSQL", main: true };

function requestWide() {
  const w = 176, [a, b, c] = [16, 240, 464], top = HIGH / 2, low = 156, mid = low + HIGH / 2;
  return { size: [656, 240], parts: [
    region(0, 112, 656, 128, "Private network with no way out", [16, 138]),
    card(a, 0, w, people), card(b, 0, w, edge), card(c, 0, w, gateway),
    card(a, low, w, worker), card(b, low, w, data), card(c, low, w, api),
    arrow([a + w, top], [b, top]), arrow([b + w, top], [c, top]), arrow([c + w / 2, HIGH], [c + w / 2, low]),
    arrow([c, mid], [b + w, mid]), arrow([a + w, mid], [b, mid]),
  ] };
}
/** On a phone the line runs down under the icons, and what is written stands to the right of it. */
function requestPhone() {
  const x = 14, w = 322, step = HIGH + 28, at = x + 23, low = 3 * step + 24;
  const down = (from, to) => arrow([at, from], [at, to]);
  return { size: [350, low + 2 * step + HIGH + 14], parts: [
    region(0, low - 40, 350, 2 * step + HIGH + 54, "Private network with no way out", [at + 17, low - 14]),
    ...[people, edge, gateway].map((one, n) => card(x, n * step, w, one)), ...[api, data, worker].map((one, n) => card(x, low + n * step, w, one)),
    down(HIGH, step), down(step + HIGH, 2 * step), down(2 * step + HIGH, low), down(low + HIGH, low + step), down(low + 2 * step, low + step + HIGH),
  ] };
}

const lanes = [
  ["jobs/", { icon: "clock", name: "Worker", says: "Does longer work" }, { icon: "data", name: "Database", says: "What the club has" }],
  ["directory/requests/", { icon: "key", name: "Directory", says: "Looks people up" }, { icon: "people", name: "Your directory", says: "Or Cognito" }],
  ["events/", { icon: "send", name: "Relay", says: "Passes events on" }, { icon: "gateway", name: "EventBridge", says: "For your programs" }],
  ["payments/asks/", { icon: "card", name: "Payments", says: "Passes charges on" }, { icon: "bank", name: "Provider", says: "Charges members" }],
];
const bucket = { icon: "files", name: "File bucket", says: "The API and the worker", main: true };

function filesWide() {
  const w = 176, [b, c] = [264, 480], from = 72, step = HIGH + 16, high = from + 3 * step + HIGH, queue = 220;
  return { size: [656, high + 34], parts: [
    box("d-main", 0, 0, w, high), icon("files", 14, 15, 18, true), text("d-name", 40, 29, "File bucket"), text("d-sub", 14, 51, "Small files wait here"),
    text("d-head", queue, 51, "Queue", "middle"), text("d-head", b, 51, "Function"), text("d-head", c, 51, "What it reaches"),
    ...lanes.flatMap(([folder, one, reaches], n) => {
      const y = from + n * step, mid = y + HIGH / 2;
      return [box("d-card", 8, mid - 20, w - 16, 40, 7), text("d-code", 18, mid + 4, folder), wire(w - 8, mid, queue - 15), box("d-dot", queue - 15, mid - 15, 30, 30, 15), icon("queue", queue - 8, mid - 8, 16), arrow([queue + 15, mid], [b, mid]), card(b, y, w, one), arrow([b + w, mid], [c, mid]), card(c, y, w, reaches)];
    }),
    text("d-sub", 0, high + 30, "The API and the worker leave the files. Questions and charges are answered with a file too."),
  ] };
}
function filesPhone() {
  const x = 36, w = 147, from = HIGH + 54, step = HIGH + 58, trunk = 18, high = from + 3 * step + HIGH;
  const bare = ({ name, says }) => ({ name, says });
  return { size: [350, high + 52], parts: [
    card(0, 0, 350, { ...bucket, says: "The API and the worker leave small files here" }),
    ...lanes.flatMap(([folder, one, reaches], n) => {
      const y = from + n * step, mid = y + HIGH / 2;
      return [text("d-code", x, y - 12, folder), arrow([trunk, HIGH], [trunk, mid], [x, mid]), card(x, y, w, bare(one)), arrow([x + w, mid], [350 - w, mid]), card(350 - w, y, w, bare(reaches))];
    }),
    text("d-sub", 0, high + 30, "A queue stands before each function. Questions"), text("d-sub", 0, high + 48, "and charges are answered with a file too."),
  ] };
}

/** Who runs what: each row is one kind of data over seven weeks. The switch is at the end of the fourth. */
const WEEKS = 7, SWITCH = 4;
const rows = [
  { name: "Members and desk", until: SWITCH }, { name: "Charging", until: SWITCH, pause: true },
  { name: "Classes", more: "if taken over first", until: 2 }, { name: "Class pages", more: "and photographs", until: 0 },
];
function switchWide() {
  const left = 156, week = (656 - left) / WEEKS, high = 36, step = 60, top = 52, at = (n) => left + n * week;
  return { size: [656, top + 3 * step + high], parts: [
    ...Array.from({ length: WEEKS }, (_, n) => text("d-head", at(n) + week / 2, 38, n ? String(n + 1) : "Week 1", "middle")),
    text("d-name", at(SWITCH), 12, "The switch", "middle"), `<path class="d-line" d="M${at(SWITCH)},20V${top + 3 * step}"/>`,
    ...rows.flatMap(({ name, more, until, pause }, n) => {
      const y = top + n * step, on = at(until) + (until ? 2 : 0) + (pause ? 14 : 0);
      return [
        text("d-name", 0, y + (more ? 16 : 23), name), more ? text("d-sub", 0, y + 33, more) : "",
        until ? box("d-before", left, y, at(until) - 2 - left, high, 8) + text("d-bar", left + 12, y + 23, "Current system") : "",
        pause ? box("d-pause", at(until) + 3, y + 1, 9, high - 2, 4) + text("d-sub", at(until) + 8, y + high + 17, "Nobody, until you confirm") : "",
        box("d-now", on, y, 656 - on, high, 8) + text("d-on", on + 12, y + 23, "Harbor"),
      ];
    }),
  ] };
}
function switchPhone() {
  const week = 350 / WEEKS, high = 28, step = 70, top = 118, at = (n) => n * week, end = top + 3 * step + high;
  return { size: [350, end], parts: [
    box("d-before", 0, 0, 14, 14, 4), text("d-sub", 22, 12, "Your current system"), box("d-now", 170, 0, 14, 14, 4), text("d-sub", 192, 12, "Harbor"),
    text("d-name", at(SWITCH), 46, "The switch", "middle"), `<path class="d-line" d="M${at(SWITCH)},54V${top + 3 * step}"/>`,
    ...Array.from({ length: WEEKS }, (_, n) => text("d-head", at(n) + week / 2, 72, n ? String(n + 1) : "Week 1", "middle")),
    ...rows.flatMap(({ name, more, until, pause }, n) => {
      const y = top + n * step, on = at(until) + (until ? 2 : 0) + (pause ? 12 : 0);
      return [
        text("d-name", 0, y - 10, more && !until ? `${name}, photos` : name), more && until ? text("d-sub", 68, y - 10, more) : "",
        pause ? text("d-sub", at(until) + 8, y - 10, "Not until confirmed") : "",
        until ? box("d-before", 0, y, at(until) - 2, high, 6) : "", pause ? box("d-pause", at(until) + 3, y + 1, 7, high - 2, 3.5) : "", box("d-now", on, y, 350 - on, high, 6),
      ];
    }),
  ] };
}

/** Where a member signs in, and who holds what afterwards. */
const browser = { icon: "people", name: "Browser", says: "Holds no tokens" };
const server = { icon: "code", name: "Your server", says: "Holds the tokens", main: true };
const harbor = { icon: "shield", name: "Harbor", says: "Signs members in" };
function signInWide() {
  const w = 156, gap = 94, [a, b, c] = [0, w + gap, 2 * (w + gap)], mid = HIGH / 2, low = HIGH + 36;
  return { size: [656, low + 26], parts: [
    card(a, 0, w, browser), card(b, 0, w, server), card(c, 0, w, harbor),
    arrow([a + w, mid], [b, mid]), text("d-sub", a + w + gap / 2, mid - 10, "Your cookie", "middle"),
    arrow([b + w, mid], [c, mid]), text("d-sub", b + w + gap / 2, mid - 10, "Code, secret", "middle"),
    arrow([a + w / 2, HIGH], [a + w / 2, low], [c + w / 2, low], [c + w / 2, HIGH]), text("d-sub", 328, low + 22, "The member signs in on Harbor's own page", "middle"),
  ] };
}
function signInPhone() {
  const w = 306, step = HIGH + 44, at = 23, side = 336;
  return { size: [350, 2 * step + HIGH], parts: [
    ...[browser, server, harbor].map((one, n) => card(0, n * step, w, one)),
    arrow([at, HIGH], [at, step]), text("d-sub", at + 14, HIGH + 27, "Your cookie"), arrow([at, step + HIGH], [at, 2 * step]), text("d-sub", at + 14, step + HIGH + 27, "Code and secret"),
    arrow([w, HIGH / 2], [side, HIGH / 2], [side, 2 * step + HIGH / 2], [w, 2 * step + HIGH / 2]), text("d-sub", side - 12, HIGH + 27, "Signs in on Harbor's page", "end"),
  ] };
}

export const DRAWINGS = {
  request: { wide: requestWide(), phone: requestPhone() },
  files: { wide: filesWide(), phone: filesPhone() },
  switch: { wide: switchWide(), phone: switchPhone() },
  "sign-in": { wide: signInWide(), phone: signInPhone() },
};

/** What the folder holds: a file for each arrangement and theme, named the way pictures are. */
export const filesFor = () => Object.entries(DRAWINGS).flatMap(([name, both]) => Object.entries(both).flatMap(([fits, one]) => ["light", "dark"].map((theme) => [`${name}-${fits}-${theme}.svg`, alone(one, theme)])));

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const to = join(dirname(fileURLToPath(import.meta.url)), "..", FOLDER), all = filesFor();
  mkdirSync(to, { recursive: true });
  for (const old of readdirSync(to)) if (!all.some(([name]) => name === old)) rmSync(join(to, old));
  for (const [name, svg] of all) writeFileSync(join(to, name), svg);
  console.log(`${all.length} files in ${FOLDER}`);
}
