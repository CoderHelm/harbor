/**
 * Takes the pictures of the product on the front page from a copy of the public demo, so everybody in them is invented.
 *
 *   node shots/home.mjs [name ...]
 *
 * Set HARBOR_STATE to a file, and the next time the same copy is used again as long as it lives.
 * Without names it takes them all. Pictures go to photos/app, for a wide screen and for a phone. Each is taken at the width
 * the page shows it at, and twice as fine, so that the words in it are as sharp as the words beside it.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { copy, withoutDemoLine } from "./copy.mjs";

const OUT = join(import.meta.dirname, "../photos/app"), only = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });

const browser = await chromium.launch();
const looks = { deviceScaleFactor: 2, colorScheme: "light", reducedMotion: "reduce", locale: "en-US" };
const { page, get, keep, base } = await copy(browser, { ...looks, viewport: { width: 1280, height: 1000 } });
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
const moves = await begun().getAttribute("href"), storageState = await keep();

const active = await people(harbour), run = (await (async () => { await page.evaluate((id) => localStorage.setItem("harbor-club", id), harbour); await open(page, "/billing"); return page.getByRole("link", { name: "Open it" }).getAttribute("href"); })());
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
/** The last place above a height where the screen can end without cutting through a word or a button. */
const whole = (p, high) => p.evaluate((high) => {
  const all = [...document.querySelectorAll("main button, main a, main select")].map((e) => e.getBoundingClientRect()), words = document.createTreeWalker(document.querySelector("main"), NodeFilter.SHOW_TEXT), range = document.createRange();
  while (words.nextNode()) if (words.currentNode.data.trim()) { range.selectNodeContents(words.currentNode); all.push(...range.getClientRects()); }
  const seen = all.filter((r) => r.width > 2 && r.height > 2);
  let y = high;
  for (let hit; (hit = seen.find((r) => r.top - 3 < y && r.bottom + 6 > y));) y = Math.floor(hit.top - 3);
  return y;
}, high);
const main = (p) => p.locator("main");
/** The Monday ahead, so that no class in the pictures is over. */
const monday = (() => { const d = new Date(); d.setUTCDate(d.getUTCDate() + ((8 - d.getUTCDay()) % 7 || 7)); return d.toISOString().slice(0, 10); })();

/** Opens the class with the fewest people, from four up, so that all of them fit beside the day. */
const smallest = async (p) => {
  const rows = main(p).getByRole("row"), booked = (await rows.allInnerTexts()).map((words, n) => [Number(/(\d+) of \d+/.exec(words)?.[1] ?? 0), n]).filter(([people]) => people >= 4);
  await rows.nth(booked.toSorted(([a], [b]) => a - b)[0][1]).getByRole("button").first().click();
};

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

/**
 * The page to open, what to do there, and what to show: the screen from its top to a height, or the part `show` gives.
 * `every` shows all clubs and not one. A `phone` is a picture of the same page on a phone, to that height.
 */
const SHOTS = {
  week: { at: `/schedule?view=week&day=${monday}`, show: (p) => downTo(p.getByRole("row", { name: /^9 AM/ }), 1344, 0), wide: 1344, tall: 1200, phone: 860 },
  members: { at: "/members", every: true, go: fitting, wide: 1344, high: 800, phone: 700 },
  member: { at: `/members/${family.id}`, show: (p) => downTo(main(p).getByText("Commitment", { exact: true }).first().locator("xpath=.."), 904, 1), wide: 904, tall: 1200, phone: 700 },
  freeze: { at: `/members/${family.id}`, go: async (p) => { await p.getByRole("button", { name: "Freeze" }).first().click(); await box(p).getByLabel("Reason").fill("Working abroad"); }, show: (p) => between(heading(p, "What changes"), box(p).getByText("Terms", { exact: true }).locator("xpath=.."), 20, 10), wide: 600, tall: 1300, phone: 1300 },
  run: { at: run, show: (p) => downTo(main(p).getByText("This month", { exact: true }).first().locator("xpath=.."), 860), wide: 860, tall: 1400, phone: 700 },
  day: { at: `/schedule?day=${monday}`, go: smallest, wide: 1344, high: 860 },
  "day-list": { at: `/schedule?day=${monday}`, phone: 700 },
  steps: { at: moves, show: (p) => between(heading(p, "The ten steps"), main(p).getByText("10. Close", { exact: true }).last().locator("xpath=ancestor::*[self::tr or self::li or @role='row'][1]"), 18), wide: 1490, tall: 1400, phone: 610 },
};

const encoder = await browser.newPage();
/** Chromium writes WebP itself, so nothing has to be installed. */
const webp = async (png, scale = 1) => Buffer.from(await encoder.evaluate(async ([data, scale]) => {
  const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
  const canvas = Object.assign(document.createElement("canvas"), { width: Math.round(bitmap.width * scale), height: Math.round(bitmap.height * scale) }), to = canvas.getContext("2d");
  to.imageSmoothingQuality = "high";
  to.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL("image/webp", 0.86).split(",")[1];
}, [png.toString("base64"), scale]), "base64");

let failed = 0;
for (const [name, { at, go, show, tall, wide, high = tall, phone, every }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const [cls, width, height] of [...(wide ? [["", wide, high]] : []), ...(phone ? [["-phone", 390, phone]] : [])]) {
  const context = await browser.newContext({ ...looks, baseURL: base, storageState, viewport: { width, height: tall ?? height } }), p = await context.newPage();
  await context.addInitScript((id) => localStorage.setItem("harbor-club", id), every ? "" : harbour);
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
