/**
 * Takes the pictures of the product on the front page from a copy of the public demo, so everybody in them is invented.
 *
 *   node shots/home.mjs [name ...]
 *
 * Set HARBOR_DEMO to the address of a demo of your own to take them there, which shows what is not on the public one yet.
 * Set HARBOR_STATE to a file, and the next time the same copy is used again as long as it lives.
 * Without names it takes them all. Pictures go to photos/app, for a wide screen and for a phone. Each is taken at the width
 * the page shows it at, and twice as fine, so that the words in it are as sharp as the words beside it.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { copy, encoder, whole, withoutDemoLine } from "./copy.mjs";

const OUT = join(import.meta.dirname, "../photos/app"), only = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });

const browser = await chromium.launch();
const looks = { deviceScaleFactor: 2, colorScheme: "light", reducedMotion: "reduce", locale: "en-US" };
const { page, get, as, base } = await copy(browser, { ...looks, viewport: { width: 1280, height: 1000 } });
const settled = async (p) => { await p.waitForLoadState("networkidle"); await p.waitForTimeout(500); };
const open = async (p, at) => { await p.goto(at); await settled(p); };

const clubs = await get("/v1/clubs"), clubOf = (name) => clubs.find((c) => c.name === `Tidewater ${name}`).id, harbour = clubOf("Harbour");
const people = async (club) => (await get(`/v1/people?standing=active&club_id=${club}&limit=100`)).people;
const box = (p) => p.locator("dialog[open]").last();

/** A move that has begun, for the picture of its steps. */
const begun = () => page.locator('a[href*="/move/club/"]').first();
await open(page, "/move");
if (!(await begun().count())) {
  await page.getByText("Start a move").click();
  await box(page).getByLabel("Club").fill("Tidewater Lakeside");
  await page.keyboard.press("Tab");
  await box(page).getByLabel(/^Short name/).fill("tidewater-old");
  await box(page).getByLabel(/^Who runs/).fill("Petra Holm");
  await box(page).getByRole("button", { name: "Start" }).click();
  await page.waitForURL(/\/move\/club\//);
  // The one thing still missing comes in, so the first four steps are done and the fifth is next.
  await open(page, `${new URL(page.url()).pathname}/ask`);
  await page.getByRole("row", { name: /^What was billed/ }).getByRole("button", { name: /^Change/ }).click();
  await page.getByText("It is here", { exact: true }).click();
  await settled(page);
}
await open(page, "/move");
const moves = await begun().getAttribute("href"), storageState = await as("Administrator");

const active = await people(harbour);
let family;
for (const p of active.filter((x) => x.plan === "Family")) if (!family) { const f = await get(`/v1/people/${p.id}/family`); if (f.homes[0]?.primary_person_id === p.id && !p.owes_minor) family = p; }

const heading = (p, name) => p.getByRole("heading", { name, exact: true }).last();
/** From the top of one thing to the bottom of another, with some room around them. */
const between = async (from, to, room = 24, above = room) => {
  const a = await from.boundingBox(), b = await to.boundingBox(), x = Math.min(a.x, b.x) - room, y = a.y - above;
  return { x, y, width: Math.max(a.x + a.width, b.x + b.width) + room - x, height: b.y + b.height + room - y };
};
/** The screen from its top to the end of one thing. */
const downTo = async (last, width, room = 28) => { const b = await last.boundingBox(); return { x: 0, y: 0, width, height: Math.round(b.y + b.height + room) }; };
const main = (p) => p.locator("main");
/** The Monday ahead, so that no class in the pictures is over. */
const monday = (() => { const d = new Date(); d.setUTCDate(d.getUTCDate() + ((8 - d.getUTCDay()) % 7 || 7)); return d.toISOString().slice(0, 10); })();

/** The class with the fewest people, from four up, so that all of them fit beside the day. */
const smallest = (await get(`/v1/schedule?club_id=${harbour}&from=${monday}&to=${monday}`)).sessions.filter((s) => s.state === "published" && s.taken >= 4).toSorted((a, b) => a.taken - b.taken)[0];

/** Shows when people joined in place of their email, so that the last column is not cut. A phone has no columns. */
const fitting = async (p) => {
  const columns = p.getByRole("button", { name: "Columns", exact: true });
  if (!(await columns.isVisible())) return;
  await columns.click();
  await p.getByRole("checkbox", { name: "Email", exact: true }).setChecked(false);
  await p.getByRole("checkbox", { name: "Owes", exact: true }).setChecked(false);
  await p.getByRole("checkbox", { name: "Joined", exact: true }).setChecked(true);
  await p.keyboard.press("Escape");
};

/** A parent who can come in stands at the desk with the children, each of them ticked and with a photo. Nobody of the family was there earlier that day. Two children are best, so that all of it fits. */
const together = async (p) => {
  const timeZone = clubs.find((c) => c.id === harbour).time_zone, day = (at) => new Date(at).toLocaleDateString("en-CA", { timeZone }), today = day(await p.evaluate(() => Date.now()));
  const cards = [], all = active.filter((x) => x.plan === "Family");
  for (const c of await Promise.all(all.map((x) => get(`/v1/desk/people/${x.id}?club_id=${harbour}`)))) {
    const kids = c.household.filter((k) => k.child);
    if (c.child || !c.decision.allowed || !c.photo || (c.last_in && day(c.last_in) === today)) continue;
    if (kids.length >= 2 && kids.length <= 4 && c.household.every((k) => k.allowed && k.photo && !k.inside)) cards.push({ c, kids });
  }
  if (!cards.length) throw new Error(`None of ${all.length} families can come in together.`);
  const { c, kids } = cards.toSorted((a, b) => a.kids.length - b.kids.length || a.c.household.length - b.c.household.length || a.c.classes.length - b.c.classes.length)[0];
  await p.getByRole("combobox").first().fill(`${c.first_name} ${c.last_name}`);
  await p.locator(".desk [role=option]").first().waitFor();
  await p.keyboard.press("Enter");
  await p.locator(".desk-person").waitFor();
  for (const k of kids) await p.getByRole("checkbox", { name: `${k.name.split(" ")[0]} is here` }).check();
  await p.getByRole("button", { name: `Check in ${kids.length + 1}`, exact: true }).waitFor();
};

/** What is cut at the end of the screen or by buttons that stay in their place while the rest moves under them. A heading needs what it is about below it. */
const cuts = (p) => p.evaluate(() => {
  const shows = (e, y) => { const r = e.getBoundingClientRect(), at = document.elementFromPoint(r.left + r.width / 2, y); return Boolean(at && (e.contains(at) || at.contains(e))); };
  const more = (r) => { const at = document.elementFromPoint(r.left + 4, r.bottom + 40); return Boolean(at && !at.closest("footer")); };
  return [...document.querySelectorAll("main :is(button, label, h2, h3, li, p, dl > div)")].filter((e) => {
    const r = e.getBoundingClientRect();
    return r.width > 2 && r.height > 2 && r.bottom > 0 && shows(e, r.top + 2) && !(shows(e, r.bottom - 2) && (!e.matches("h2, h3") || more(r)));
  }).map((e) => e.textContent.trim().slice(0, 40));
});
/** The height nearest to the one that is wanted at which nothing is cut. */
const uncut = async (p, width, high) => {
  for (let off = 0; off <= 80; off += 2) for (const height of off ? [high + off, high - off] : [high]) {
    await p.setViewportSize({ width, height });
    if (!(await cuts(p)).length) return height;
  }
  await p.setViewportSize({ width, height: high });
  throw new Error(`Something is cut at every height: ${(await cuts(p)).join(", ")}`);
};

/**
 * The page to open, what to do there, and what to show: the screen from its top to a height, or the part `show` gives.
 * It shows one club. `every` shows all clubs, and `folded` folds the menu. `fixed` is for a page as high as the screen, with buttons that stay at its end. A `phone` is a picture of the same page on a phone, to that height.
 */
const SHOTS = {
  desk: { at: "/desk", go: together, fixed: true, wide: 1344, high: 860, phone: 860 },
  week: { at: `/schedule?view=week&day=${monday}`, wide: 1344, high: 860, phone: 860 },
  members: { at: "/members", every: true, go: fitting, wide: 1344, high: 800, phone: 700 },
  member: { at: `/members/${family.id}`, show: (p) => downTo(main(p).getByText("Commitment", { exact: true }).first().locator("xpath=.."), 904, 1), wide: 904, tall: 1200, phone: 700 },
  freeze: { at: `/members/${family.id}`, go: async (p) => { await p.getByRole("button", { name: "Freeze" }).first().click(); await box(p).getByLabel("Reason").selectOption("Not using it"); }, show: (p) => between(heading(p, "What changes"), box(p).getByText("Terms", { exact: true }).locator("xpath=.."), 20, 10), wide: 600, tall: 1300, phone: 1300 },
  run: { at: "/billing", show: (p) => downTo(main(p).getByRole("table", { name: "Needs attention" }).or(main(p).getByRole("list", { name: "Needs attention" })).first(), 860), wide: 860, tall: 1400, phone: 700 },
  day: { at: `/schedule?view=day&day=${monday}&class=${smallest.id}`, folded: true, wide: 1344, high: 860 },
  "day-list": { at: `/schedule?view=day&day=${monday}`, phone: 700 },
  steps: { at: moves, show: (p) => between(heading(p, "The steps"), main(p).getByText(/^\d+\. Close$/).last().locator("xpath=ancestor::*[self::tr or self::li or @role='row'][1]"), 18), wide: 1490, tall: 1700, phone: 610 },
};

const webp = await encoder(browser, 0.86);

let failed = 0;
for (const [name, { at, go, show, tall, wide, high = tall, phone, every, folded, fixed }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const [cls, width, height] of [...(wide ? [["", wide, high]] : []), ...(phone ? [["-phone", 390, phone]] : [])]) {
  const context = await browser.newContext({ ...looks, baseURL: base, storageState, viewport: { width, height: tall ?? height } }), p = await context.newPage();
  await context.addInitScript(([id, fold]) => { localStorage.setItem("harbor-club", id); localStorage.setItem("harbor-menu-folded", fold); }, [every ? "" : harbour, folded ? "yes" : "no"]);
  p.setDefaultTimeout(9000);
  try {
    await open(p, at);
    await withoutDemoLine(p);
    await go?.(p);
    await settled(p);
    await p.evaluate(() => { document.activeElement?.blur?.(); scrollTo(0, 0); });
    await p.mouse.move(0, 0);
    await p.waitForTimeout(200);
    const part = cls ? (name === "freeze" ? show : null) : show, end = part ? 0 : fixed ? await uncut(p, width, height) : await whole(p, height);
    if (end) { await p.setViewportSize({ width, height: end }); await settled(p); }
    const clip = part ? await part(p) : { x: 0, y: 0, width, height: end }, png = await p.screenshot({ clip });
    writeFileSync(join(OUT, `${name}${cls}-2x.webp`), await webp(png));
    if (!cls) writeFileSync(join(OUT, `${name}-1x.webp`), await webp(png, .5));
    console.log(`${name}${cls}`, Math.round(clip.width), Math.round(clip.height));
  } catch (e) { failed++; console.error(`${name}${cls}: ${e.message.split("\n")[0]}`); }
  await context.close();
}
await browser.close();
if (failed) process.exitCode = 1;
