/**
 * Takes the pictures of the docs from a Harbor with Tidewater in it, in light and dark: a copy of the public demo, or your own.
 *
 *   node shots/docs.mjs [name ...]
 *
 * HARBOR_STATE keeps the copy of the demo in a file, as in home.mjs. For your own, start `./dev` in the root of the repository
 * and set HARBOR_LINK to the sign in link it prints.
 * Without names it takes them all. Pictures go to docs/images. A page shows them at the size they have in the product,
 * so a whole page is taken narrow, without the bars, and only as far down as the words beside it speak about.
 * Everything a picture shows is opened and never saved, so that they can be taken again.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { ADDRESS } from "../../infra/lib/releases.mjs";
import { copy, withoutDemoLine } from "./copy.mjs";

const OUT = join(import.meta.dirname, "../../docs/images"), link = process.env.HARBOR_LINK, only = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });

const browser = await chromium.launch();
/** Signs in to your own Harbor with a link. */
const own = async () => {
  const context = await browser.newContext(), door = await context.newPage(), base = new URL(link).origin;
  await door.goto(link);
  await door.waitForURL((u) => u.pathname !== "/sign-in");
  return { base, keep: () => context.storageState(), get: async (path) => { const a = await context.request.get(base + path); if (!a.ok()) throw new Error(`${path} answers ${a.status()}`); return a.json(); } };
};
const { base, get, keep } = link ? await own() : await copy(browser, { locale: "en-US" }), storageState = await keep();

const club = (await get("/v1/clubs")).find((c) => c.name === "Tidewater Harbour").id;
/** So many days after the Monday ahead. */
const day = (n) => { const d = new Date(); d.setUTCDate(d.getUTCDate() + ((8 - d.getUTCDay()) % 7 || 7) + n); return d.toISOString().slice(0, 10); };
const people = async (standing) => (await get(`/v1/people?standing=${standing}&club_id=${club}&limit=100`)).people;
const active = await people("active"), held = async (p) => (await get(`/v1/people/${p.id}/memberships`)).length;
let family;
for (const p of active.filter((x) => x.plan === "Family")) if (!family && (await held(p)) === 1 && (await get(`/v1/people/${p.id}/family`)).homes[0]?.primary_person_id === p.id) family = p;
family ??= active.find((p) => p.plan === "Family");
const single = active.find((p) => p.plan === "One Club");
/** Somebody who has left and is on nobody else's membership either. */
const gone = await (async () => { for (const p of await people("ended")) if (!(await get(`/v1/people/${p.id}/memberships`)).some((m) => ["active", "frozen", "pending"].includes(m.state ?? m.standing))) return p; })();
if (!gone) throw new Error("everybody in the demo data is covered by a membership");
/** A public class in the days ahead with people in it and places left. */
const open = (await get(`/v1/schedule?club_id=${club}&from=${day(0)}&to=${day(4)}`)).sessions.find((s) => s.state === "published" && s.taken > 3 && s.taken < s.capacity - 2 && s.staff.every((x) => !x.cover_id));

const opened = `/schedule?day=${open.starts_local.slice(0, 10)}&class=${open.id}`;
let free;
for (const p of active.filter((x) => x.plan === "One Club")) {
  if (free) break;
  const c = await get(`/v1/bookings/check?session_id=${open.id}&person_id=${p.id}`);
  if (!c.refusals.length && !c.already) free = { name: `${p.first_name} ${p.last_name}` };
}

const button = (p, name, n = 0) => p.getByRole("button", { name }).nth(n);
const more = async (p, name, which = 0) => { await button(p, /^More/, which).click(); await p.getByRole("menuitem", { name }).or(p.getByRole("button", { name })).first().click(); };
const box = (p) => p.locator("dialog[open]").last();
const pick = async (p, label, text) => { const f = box(p).getByLabel(label); await f.fill(text); await p.locator(".people-found [role=option]").first().click(); };
/** Everything is loaded, and what a change does is worked out. */
const settled = async (p) => { await p.waitForTimeout(150); await p.waitForLoadState("networkidle"); await p.getByText(/^Working it out/).first().waitFor({ state: "hidden" }); await p.waitForTimeout(350); };

/** What an invented club's own system might export. */
const EXPORT = `Member No,Surname,First Name,DOB,E-mail,Mobile,Status,Winter Locker
1001,Harrow,June,12/04/1991,june.harrow@example.com,212 555 0134,Active,Yes
1002,Winslow,Tom,30/09/1984,tom.winslow@example.com,212 555 0177,Active,No
1003,Castellan,Mira,17/02/2001,mira.castellan@example.com,212 555 0119,Left,No
`;
const loaded = async () => { const all = await get("/v1/imports"); return (Array.isArray(all) ? all : all.imports).find((i) => i.state === "done" || i.state === "loaded" || i.finished_at); };

/** What a change does is asked for a moment after the last word is typed. */
const worked = (p) => box(p).getByText("What changes", { exact: true }).waitFor();

/** The page to open, what to do there, and what to show: a part, or the page to a height. */
const SHOTS = {
  today: { at: "/", high: 380 },
  "set-up": { at: "/set-up", high: 900 },
  /** This one is a page of the website, from `npm run dev` beside it. */
  "install-page": { at: `${process.env.HARBOR_SITE ?? "http://127.0.0.1:4720"}/install/`, high: 980, wide: 1100 },
  search: { at: "/", go: async (p) => { await p.keyboard.press("ControlOrMeta+k"); await box(p).getByRole("combobox").or(box(p).getByRole("searchbox")).first().fill(family.last_name); }, show: box },
  members: { at: "/members", high: 620 },
  member: { at: `/members/${family.id}`, high: 640 },
  household: { at: `/members/${family.id}/household`, high: 540 },
  edit: { at: `/members/${single.id}`, go: (p) => button(p, "Edit details").click(), show: box },
  sell: { at: `/members/join?person=${gone.id}`, go: async (p) => { await p.getByRole("radio", { name: /^One Club/ }).check(); await p.getByLabel(/^Why they join/).fill("Came for a visit"); }, high: 770 },
  freeze: { at: `/members/${single.id}`, go: async (p) => { await button(p, "Freeze").click(); await box(p).getByLabel("Reason").fill("Away for work"); await worked(p); }, show: box, tall: 1300, high: 1240 },
  "change-plan": { at: `/members/${single.id}`, go: async (p) => { await button(p, "Change plan").click(); await box(p).getByRole("combobox").first().selectOption({ index: 2 }); await box(p).getByLabel("Reason").fill("Wants to swim at the Lakeside club"); await worked(p); }, show: box },
  end: { at: `/members/${single.id}`, go: async (p) => { await button(p, /^End$/).click(); await box(p).getByLabel("Reason").fill("Moves to another town"); await worked(p); }, show: box },
  block: { at: `/members/${single.id}`, go: async (p) => { await more(p, "Block"); await box(p).getByLabel("Reason").fill("Used another member's card"); }, show: box },
  coming: { at: "/coming", high: 560 },
  increase: { at: "/price-increases", go: async (p) => { await button(p, "New price increase").click(); await box(p).getByLabel("Plan").selectOption({ index: 1 }); await box(p).getByLabel("New price").fill("139"); await box(p).getByRole("button", { name: /^Feb|^Mar/ }).first().click(); await box(p).getByLabel("Reason").fill("Yearly change"); }, show: box },
  schedule: { at: `/schedule?day=${day(0)}`, high: 740 },
  class: { at: opened, show: (p) => p.locator(".drawer"), high: 720 },
  book: { at: opened, go: async (p) => { await button(p, "Book someone").click(); await pick(p, "Person", free.name); }, show: box },
  cover: { at: "/coaches/cover", high: 520 },
  publish: { at: `/schedule?day=${day(0)}`, go: (p) => button(p, "Publish").click(), show: box },
  weekly: { at: "/weekly", high: 600 },
  closures: { at: "/closures", high: 520 },
  programs: { at: "/programs", high: 520 },
  key: { at: "/settings/keys/new", high: 560 },
  activity: { at: "/activity", high: 520 },
  match: { at: "/move", go: async (p) => { await p.locator("input[type=file]").first().setInputFiles({ name: "members.csv", mimeType: "text/csv", buffer: Buffer.from(EXPORT) }); await p.getByRole("button", { name: "Check every row" }).waitFor({ timeout: 30_000 }); }, high: 900 },
  proof: { at: `/move/${(await loaded()).id}`, high: 760 },
};

/** Where the page itself begins, under the bars that every page has. */
const below = (p) => p.evaluate(() => Math.round(document.querySelector("main").getBoundingClientRect().top + scrollY));

/** A picture ends under a whole row, never through one. */
const whole = (p, from, high) => p.evaluate(([from, high]) => Math.max(...[...document.querySelectorAll("main :is(tr, li, dl > div, fieldset, .code)")].map((e) => Math.ceil(e.getBoundingClientRect().bottom + scrollY - from)).filter((y) => y > high / 2 && y <= high)) + 16, [from, high]);

const encoder = await browser.newPage();
/** Chromium writes WebP itself, so nothing has to be installed. */
const webp = async (png) => Buffer.from(await encoder.evaluate(async (data) => {
  const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
  const canvas = Object.assign(document.createElement("canvas"), { width: bitmap.width, height: bitmap.height });
  canvas.getContext("2d").drawImage(bitmap, 0, 0);
  return canvas.toDataURL("image/webp", 0.9).split(",")[1];
}, png.toString("base64")), "base64");

let failed = 0;
for (const [name, { at, go, show, high = 900, wide = 640, tall = 780 }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const colorScheme of ["light", "dark"]) {
  const context = await browser.newContext({ storageState, baseURL: base, viewport: { width: show ? 860 : wide, height: show ? tall : Math.max(1000, high + 100) }, deviceScaleFactor: 2, colorScheme, reducedMotion: "reduce", locale: "en-US" });
  await context.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  try {
    // The website shows its button once it knows the newest release.
    await page.route(`${ADDRESS}/latest.json`, (route) => route.fulfill({ json: { version: "v1.2.3" }, headers: { "access-control-allow-origin": "*" } }));
    await page.goto(at);
    await settled(page);
    if (!link && at.startsWith("/")) await withoutDemoLine(page);
    await go?.(page);
    await settled(page);
    await page.evaluate(() => { document.activeElement?.blur?.(); scrollTo(0, 0); });
    const part = show && (await show(page).boundingBox());
    const clip = part ? { x: part.x + 1.5, y: part.y + 1.5, width: part.width - 3, height: Math.min(part.height, high) - 3 } : await below(page).then(async (y) => ({ x: 0, y, width: wide, height: Number.isFinite(await whole(page, y, high)) ? await whole(page, y, high) : high }));
    writeFileSync(join(OUT, `${name}-${colorScheme}.webp`), await webp(await page.screenshot({ clip })));
    console.log(`${name}-${colorScheme}`);
  } catch (e) { failed++; console.error(`${name}-${colorScheme}: ${e.message.split("\n")[0]}`); }
  await context.close();
}
await browser.close();
if (failed) process.exitCode = 1;
