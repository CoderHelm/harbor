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

const clubs = await get("/v1/clubs"), clubOf = (name) => clubs.find((c) => c.name === `Tidewater ${name}`).id, harbour = clubOf("Harbour"), foundry = clubOf("Foundry");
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

/** Somebody who owes money and is not let in for it stands at the desk, in the club that asks about it from the first day. Nobody who was there earlier that day, since they stand in the list as checked in. Whoever has a photo is taken first, then whoever has the least to say, so that all of it fits. */
const turnedAway = async (p) => {
  const owe = (await get(`/v1/people?standing=owes&club_id=${foundry}&limit=100`)).people;
  const day = (at) => p.evaluate((at) => new Date(at ?? Date.now()).toLocaleDateString("en-CA", { timeZone: "America/Denver" }), at), today = await day();
  const all = (await Promise.all(owe.map((x) => get(`/v1/desk/people/${x.id}?club_id=${foundry}`)))).filter((c) => !c.decision.allowed && c.decision.reason === "owes"), cards = [];
  for (const c of all) if (!c.last_in || (await day(c.last_in)) !== today) cards.push(c);
  if (!cards.length) throw new Error("Everybody who owes money was there today.");
  const who = cards.find((c) => c.photo) ?? cards.toSorted((a, b) => a.household.length + a.classes.length - b.household.length - b.classes.length)[0];
  await p.getByRole("combobox").first().fill(`${who.first_name} ${who.last_name}`);
  await p.locator(".desk [role=option]").first().waitFor();
  await p.keyboard.press("Enter");
  await p.locator(".desk-person").waitFor();
};

/**
 * The page to open, what to do there, and what to show: the screen from its top to a height, or the part `show` gives.
 * It shows one club, `club` when it is another one. `every` shows all clubs, and `folded` folds the menu. A `phone` is a picture of the same page on a phone, to that height.
 */
const SHOTS = {
  desk: { at: "/desk", club: foundry, go: turnedAway, wide: 1344, high: 860, phone: 860 },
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
for (const [name, { at, go, show, tall, wide, high = tall, phone, every, club = harbour, folded }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const [cls, width, height] of [...(wide ? [["", wide, high]] : []), ...(phone ? [["-phone", 390, phone]] : [])]) {
  const context = await browser.newContext({ ...looks, baseURL: base, storageState, viewport: { width, height: tall ?? height } }), p = await context.newPage();
  await context.addInitScript(([id, fold]) => { localStorage.setItem("harbor-club", id); localStorage.setItem("harbor-menu-folded", fold); }, [every ? "" : club, folded ? "yes" : "no"]);
  p.setDefaultTimeout(9000);
  try {
    await open(p, at);
    await withoutDemoLine(p);
    await go?.(p);
    await settled(p);
    await p.evaluate(() => { document.activeElement?.blur?.(); scrollTo(0, 0); });
    await p.mouse.move(0, 0);
    await p.waitForTimeout(200);
    const part = cls ? (name === "freeze" ? show : null) : show, end = part ? 0 : await whole(p, height);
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
