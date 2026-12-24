// Asks Harbor what people ask it, at a steady pace, and says how long the answers took. docs/speed.md says how to use it.
//   node load/run.mjs --mix day|opening|first --rate 200 --seconds 60 --link <one time link> [--link <another>]
// Each page asks for everything the web app asks for when that page is opened. A request is measured from the moment
// it was due, so a server that falls behind is not flattered by a program that waits for it.
import { randomInt } from "node:crypto";
import http from "node:http";
import https from "node:https";
import { performance } from "node:perf_hooks";
import { setTimeout as sleep } from "node:timers/promises";
import { parseArgs } from "node:util";

const { values: o } = parseArgs({ options: {
  mix: { type: "string", default: "day" },
  rate: { type: "string", default: "50" },
  seconds: { type: "string", default: "60" },
  most: { type: "string", default: "200" },
  target: { type: "string", default: "300" },
  link: { type: "string", multiple: true, default: [] },
  billing: { type: "boolean", default: false },
  "i-may-load-this-address": { type: "string" },
  json: { type: "boolean", default: false },
} });
const stop = (why) => { console.error(why); process.exit(2); };
// On AWS nobody can print a link. There the cookies of a browser that is signed in do, one line for each person.
const { HARBOR_URL: there, HARBOR_COOKIES: held } = process.env;
if (!o.link.length && !(there && held)) stop("Give at least one --link. `harbor sign-in-link you@example.com` prints one. Or put the address in HARBOR_URL and a cookie in HARBOR_COOKIES.");
const base = new URL(o.link[0] ?? there).origin;
const [rate, seconds, most, target] = [o.rate, o.seconds, o.most, o.target].map(Number);
if (![rate, seconds, most, target].every((n) => n > 0)) stop("--rate, --seconds, --most and --target are numbers above zero.");
// It books classes, checks people in and can start billing, and every request to a server costs its owner money.
if (!["127.0.0.1", "localhost"].includes(new URL(base).hostname) && o["i-may-load-this-address"] !== base)
  stop(`This books classes and changes what is there. For a server that holds nothing real, add --i-may-load-this-address ${base}`);

const web = base.startsWith("https:") ? https : http;
const agent = new web.Agent({ keepAlive: true, maxSockets: most });
let cookies = o.link.length ? [] : held.split("\n").map((c) => c.trim()).filter(Boolean), turn = 0;

/** One request. It never throws: what went wrong is the status 0 with a reason. */
const ask = (method, path, { body, headers = {}, cookie = cookies[turn++ % (cookies.length || 1)] } = {}) => new Promise((done) => {
  const sent = body === undefined ? undefined : JSON.stringify(body);
  const r = web.request(base + path, { method, agent, timeout: 35_000, headers: {
    ...(cookie && { cookie }), ...(method !== "GET" && { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }),
    ...(sent && { "content-type": "application/json", "content-length": Buffer.byteLength(sent) }), ...headers } }, (a) => {
    const parts = [];
    a.on("data", (p) => parts.push(p));
    a.on("error", (e) => done({ status: 0, why: e.code ?? e.message }));
    a.on("end", () => { const text = Buffer.concat(parts).toString(); let json; try { json = JSON.parse(text); } catch { /* not every answer is */ } done({ status: a.statusCode, json, text, headers: a.headers }); });
  });
  r.on("timeout", () => r.destroy(new Error("no answer in 35 seconds")));
  r.on("error", (e) => done({ status: 0, why: e.code ?? e.message }));
  r.end(sent);
});
const need = async (method, path, more) => {
  const a = await ask(method, path, more);
  if (a.status < 200 || a.status > 299) stop(`${method} ${path} was answered ${a.status}: ${a.why ?? a.text}`);
  return a.json ?? a;
};

for (const link of o.link) {
  const a = await need("POST", "/v1/session", { body: { token: new URL(link).hash.slice(1) }, cookie: "" });
  cookies.push(a.headers["set-cookie"].map((c) => c.split(";")[0]).join("; "));
}

const pick = (list) => (list.length ? list[randomInt(list.length)] : undefined);
const day = (n) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const clubs = (await need("GET", "/v1/clubs")).slice(0, 4);
const members = [], names = new Set();
for (const club of clubs) {
  let after = "";
  for (let n = 0; n < 5; n++) {
    const page = await need("GET", `/v1/people?club_id=${club.id}&standing=active&limit=100${after && `&after=${after}`}`);
    for (const p of page.people) { members.push({ id: p.id, club: club.id }); names.add(p.last_name); }
    if (!(after = page.next)) break;
  }
}
const surnames = [...names];
const classes = [];
for (const club of clubs) {
  const { sessions } = await need("GET", `/v1/schedule?club_id=${club.id}&from=${day(0)}&to=${day(6)}`);
  classes.push(...sessions.filter((s) => s.state === "published" && s.kind === "class").map((s) => ({ ...s, club: club.id })));
}
if (!members.length || !classes.length) stop("There are no members or no classes. Make some with `harbor demo --people 100000` and load/seed.sql.");
const next = classes.filter((s) => new Date(s.starts_at) > Date.now() + 3_600_000);
const free = next.filter((s) => s.taken === 0);
// The classes everybody waits for: one at each club, as far ahead as can be booked.
const opening = clubs.map((c) => free.filter((s) => s.club === c.id).at(-1)).filter(Boolean);
const rooms = [];
for (const s of next.filter((x) => x.taken > 0).slice(0, 40)) {
  const { roster } = await need("GET", `/v1/schedule/sessions/${s.id}`);
  rooms.push({ id: s.id, places: roster.filter((p) => p.state === "booked").map((p) => p.id) });
}

const get = (name, path) => ({ name, method: "GET", path });
const standings = ["owes", "no_payment_method", "nobody_covered", "no_guardian", "endless_freeze", "ending_soon"];
const book = (s) => ({ name: "Book a class", method: "POST", path: "/v1/bookings", body: { session_id: s.id, person_id: pick(members.filter((m) => m.club === s.club)).id, or_wait: true }, may: [409, 422] });
const pages = {
  today: () => [get("Today, totals", "/v1/overview"), ...standings.map((s) => get("Today, needs attention", `/v1/people?standing=${s}&limit=1`)), get("Today, latest changes", "/v1/audit-log?limit=5")],
  week: () => [get("Schedule, a week", `/v1/schedule?club_id=${pick(clubs).id}&from=${day(0)}&to=${day(6)}`)],
  coaches: () => [get("Coaches to choose from", "/v1/instructors")],
  day: () => [get("Schedule, a day", `/v1/schedule?club_id=${pick(clubs).id}&from=${day(0)}&to=${day(0)}`)],
  class: () => [get("A class with who is in it", `/v1/schedule/sessions/${pick(next).id}`)],
  search: () => { const s = pick(surnames), m = randomInt(10); return [get("Member search", `/v1/people?search=${encodeURIComponent(m < 3 ? s.slice(0, 3) : s)}${m < 6 ? `&club_id=${pick(clubs).id}` : ""}`)]; },
  members: () => [get("Members, first page", `/v1/people?club_id=${pick(clubs).id}`)],
  member: () => { const p = `/v1/people/${pick(members).id}`; return [get("Member page", p), ...["memberships", "family", "timeline", "bookings"].map((x) => get(`Member page, ${x}`, `${p}/${x}`))]; },
  door: () => { const p = pick(members).id; return [get("At the door, may they come in", `/v1/bookings/check?session_id=${pick(next).id}&person_id=${p}`)]; },
  arrive: () => { const r = pick(rooms), b = r && pick(r.places); return b ? [{ name: "Check somebody in", method: "POST", path: `/v1/schedule/sessions/${r.id}/attendance`, body: { marks: [{ booking_id: b, state: pick(["attended", "booked"]) }] } }] : []; },
  book: () => [book(pick(next))],
  rush: () => [book(pick(opening))],
  signin: () => [get("Sign in page", "/v1/session/options")],
  me: () => [get("Who is signed in", "/v1/session")],
  owed: () => [get("Unpaid bills", "/v1/billing/debts?limit=50")],
  payments: () => [get("Payments", "/v1/payments")],
  invoices: () => [get("Invoices", "/v1/invoices")],
  runs: () => [get("Billing runs", "/v1/billing/runs")],
};
// How often each page is opened, out of a hundred or so. Nobody has measured a real club: these are guesses.
const mixes = {
  day: { coaches: 2, me: 12, today: 6, week: 10, day: 12, class: 10, search: 12, members: 3, member: 10, door: 8, arrive: 8, book: 5, signin: 2, owed: 1, payments: 1, invoices: 1, runs: 1 },
  opening: { me: 10, today: 1, week: 25, day: 10, class: 14, search: 2, member: 2, door: 4, arrive: 4, book: 3, rush: 22, signin: 3 },
  first: { me: 10, today: 8, week: 6, day: 6, class: 5, search: 14, members: 3, member: 16, door: 5, arrive: 5, book: 3, signin: 2, owed: 6, payments: 5, invoices: 4, runs: 4 },
};
const mix = mixes[o.mix] ?? stop(`There is no mix ${o.mix}. Choose ${Object.keys(mixes).join(", ")}.`);
const deck = Object.entries(mix).flatMap(([page, n]) => Array(n).fill(page));

const seen = new Map(), wrong = new Map();
let open = 0, worst = 0;
async function one(r, due) {
  open++; worst = Math.max(worst, open);
  const a = await ask(r.method, r.path, { body: r.body });
  open--;
  const fine = (a.status >= 200 && a.status < 300) || r.may?.includes(a.status);
  if (!seen.has(r.name)) seen.set(r.name, { times: [], failed: 0, refused: 0 });
  const s = seen.get(r.name);
  if (fine) { s.times.push(performance.now() - due); if (a.status >= 300) s.refused++; }
  else { s.failed++; const why = `${r.name}: ${a.status || a.why} ${a.status ? (a.json?.detail ?? a.json?.message ?? "").slice(0, 120) : ""}`; wrong.set(why, (wrong.get(why) ?? 0) + 1); }
}

/** Bills a club while the others work, as on the first of the month. */
const billing = { started: 0, state: "", took: 0 };
async function bill() {
  // A run needs somebody who signed in a moment ago, which a link just did.
  const cookie = cookies[0], began = performance.now();
  const run = await need("POST", "/v1/billing/runs", { cookie, body: { club_id: clubs[0].id, month: day(31) } });
  const wait = async (until) => { for (;;) { const r = await ask("GET", `/v1/billing/runs/${run.id}`, { cookie }); if (r.json && until(r.json.state)) return r.json; await sleep(1000); } };
  const ready = await wait((s) => s !== "previewing");
  billing.payers = ready.payers; billing.previewed = Math.round((performance.now() - began) / 1000);
  for (const action of ["approve", "start"]) {
    const now = await need("GET", `/v1/billing/runs/${run.id}`, { cookie });
    if (now.state === "ready") { const a = await ask("POST", `/v1/billing/runs/${run.id}`, { cookie, body: { action }, headers: { "if-match": `"${now.version}"` } }); if (a.status > 299) billing.said = `${action}: ${a.status} ${a.json?.detail}`; }
  }
  const end = await wait((s) => s !== "running");
  billing.state = end.state; billing.took = Math.round((performance.now() - began) / 1000);
}
if (o.billing) bill().catch((e) => { billing.state = e.message; });

const began = performance.now(), end = began + seconds * 1000, running = [];
let due = began, asked = 0;
while (due < end) {
  const wait = due - performance.now();
  if (wait > 0) await sleep(wait);
  const page = pages[pick(deck)]();
  for (const r of page) running.push(one(r, due));
  asked += page.length;
  due += (page.length / rate) * 1000;
}
await Promise.all(running);
const took = (performance.now() - began) / 1000;

const at = (times, p) => times[Math.min(times.length - 1, Math.ceil(times.length * p) - 1)] ?? NaN;
const row = (name, s) => { const t = s.times.sort((a, b) => a - b); return { name, asked: t.length + s.failed, p50: at(t, 0.5), p95: at(t, 0.95), p99: at(t, 0.99), slowest: t.at(-1) ?? NaN, failed: s.failed, refused: s.refused }; };
const every = { times: [...seen.values()].flatMap((s) => s.times), failed: 0, refused: 0 };
for (const s of seen.values()) { every.failed += s.failed; every.refused += s.refused; }
const rows = [...[...seen].map(([n, s]) => row(n, s)).sort((a, b) => b.p95 - a.p95), row("All", every)];
const sold = [];
if (mix.rush) for (const s of opening) { const now = await need("GET", `/v1/schedule/sessions/${s.id}`); sold.push({ places: now.capacity, taken: now.roster.length, waiting: now.waitlist.length }); }
if (o.json) console.log(JSON.stringify({ mix: o.mix, rate, seconds, answered: asked / took, worst, rows, wrong: [...wrong], sold, billing }));
else {
  const ms = (n) => (Number.isFinite(n) ? n.toFixed(0) : "none").padStart(8);
  console.log(`\nMix ${o.mix}, ${rate} requests a second asked for, ${(asked / took).toFixed(0)} a second answered, for ${took.toFixed(0)} seconds. At most ${worst} open at once.\n`);
  console.log(`${"Milliseconds".padEnd(34)}${["asked", "p50", "p95", "p99", "slowest", "failed", "refused"].map((h) => h.padStart(8)).join("")}`);
  for (const r of rows) console.log(`${r.name.padEnd(34)}${String(r.asked).padStart(8)}${[r.p50, r.p95, r.p99, r.slowest].map(ms).join("")}${String(r.failed).padStart(8)}${String(r.refused).padStart(8)}`);
  const slow = rows.filter((r) => r.name !== "All" && r.p95 > target).map((r) => `${r.name} (${r.p95.toFixed(0)})`);
  console.log(`\nSlower than ${target} milliseconds for more than 5 in 100: ${slow.join(", ") || "nothing"}.`);
  if (wrong.size) { console.log("\nWhat failed"); for (const [why, n] of [...wrong].sort((a, b) => b[1] - a[1]).slice(0, 12)) console.log(`${String(n).padStart(8)}  ${why}`); }
  for (const s of sold) console.log(`\nA class that opened: ${s.places} places, ${s.taken} taken, ${s.waiting} waiting.`);
  if (o.billing) console.log(`\nBilling beside it: ${billing.payers ?? 0} payers, computed after ${billing.previewed ?? "?"} seconds, ${billing.state || "not finished"} after ${billing.took || "?"} seconds. ${billing.said ?? ""}`);
}
if (sold.some((s) => s.taken > s.places)) stop("A class was sold more often than it has places.");
process.exit(0);
