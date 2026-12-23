/**
 * Takes the pictures of the product on the front page from a copy of the public demo, so everybody in them is invented.
 *
 *   node shots/home.mjs [name ...]
 *
 * Set HARBOR_STATE to a file, and the next time the same copy is used again as long as it lives.
 * Without names it takes them all. Pictures go to photos/app, for a wide screen and for a phone. Each is taken at the width
 * the page shows it at, and twice as fine, so that the words in it are as sharp as the words beside it.
 */
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { DEMO } from "../config.mjs";

const KEPT = process.env.HARBOR_STATE, again = Boolean(KEPT && existsSync(KEPT));
const OUT = join(import.meta.dirname, "../photos/app"), only = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });

const browser = await chromium.launch();
const looks = { baseURL: DEMO.url, deviceScaleFactor: 2, colorScheme: "light", reducedMotion: "reduce", locale: "en-US" };
const first = await browser.newContext({ ...looks, viewport: { width: 1280, height: 1000 }, storageState: again ? KEPT : undefined }), page = await first.newPage();
page.setDefaultTimeout(20_000);
const settled = async (p) => { await p.waitForLoadState("networkidle"); await p.waitForTimeout(500); };
const open = async (p, at) => { await p.goto(at); await settled(p); };
const get = async (path) => { const a = await first.request.get(DEMO.url + path); if (!a.ok()) throw new Error(`${path} answers ${a.status()}`); return a.json(); };

await page.goto("/");
if (!again) await page.getByRole("button", { name: "Start the demo" }).click();
const full = page.getByText("Too many copies are open");
await page.getByRole("button", { name: "Grace Lin" }).first().or(full).waitFor({ timeout: 120_000 });
if (await full.isVisible()) { console.error(await page.locator("main").innerText()); process.exit(1); }
const clubs = await get("/v1/clubs"), clubOf = (name) => clubs.find((c) => c.name === `Tidewater ${name}`).id, harbour = clubOf("Harbour");
const people = async (club) => (await get(`/v1/people?standing=active&club_id=${club}&limit=100`)).people;
const box = (p) => p.locator("dialog[open]").last();

/** A move that has begun, for the picture of its steps. */
if (!again) {
  await open(page, "/move");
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
const storageState = await first.storageState(KEPT ? { path: KEPT } : {});
const moves = await page.goto("/move").then(() => settled(page)).then(() => page.locator('a[href*="/move/club/"]').first().getAttribute("href").catch(() => null));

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

/**
 * The page to open, what to do there, and what to show: the screen from its top to a height, or the part `show` gives.
 * A `phone` is a picture of the same page on a phone, to that height.
 */
const SHOTS = {
  week: { at: "/schedule?view=week", show: (p) => downTo(p.getByRole("row", { name: /^7 AM/ }), 1344, 0), wide: 1344, tall: 1200, phone: 860 },
  member: { at: `/members/${family.id}`, show: (p) => downTo(main(p).getByText("Commitment", { exact: true }).first().locator("xpath=.."), 904, 1), wide: 904, tall: 1200, phone: 700 },
  freeze: { at: `/members/${family.id}`, go: async (p) => { await p.getByRole("button", { name: "Freeze" }).first().click(); await box(p).getByLabel("Reason").fill("Working abroad"); }, show: (p) => between(heading(p, "What changes"), box(p).getByText("Terms", { exact: true }).locator("xpath=.."), 20, 10), wide: 600, tall: 1300, phone: 1300 },
  run: { at: run, show: (p) => downTo(main(p).getByText("This month", { exact: true }).first().locator("xpath=.."), 860), wide: 860, tall: 1400, phone: 700 },
  day: { at: "/schedule", go: (p) => p.getByRole("button", { name: "Slow Yoga", exact: true }).first().click(), wide: 1344, high: 860 },
  "day-list": { at: "/schedule", phone: 700 },
  steps: { at: moves, show: (p) => between(heading(p, "The ten steps"), main(p).getByText("10. Close", { exact: true }).last().locator("xpath=ancestor::*[self::tr or self::li or @role='row'][1]")), wide: 1280, tall: 1400, phone: 610 },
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
for (const [name, { at, go, show, tall, wide, high = tall, phone }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const [cls, width, height] of [...(wide ? [["", wide, high]] : []), ...(phone ? [["-phone", 390, phone]] : [])]) {
  const context = await browser.newContext({ ...looks, storageState, viewport: { width, height: tall ?? height } }), p = await context.newPage();
  await context.addInitScript((id) => localStorage.setItem("harbor-club", id), harbour);
  p.setDefaultTimeout(9000);
  try {
    await open(p, at);
    // The line that says it is a demo. Your own Harbor does not have it.
    await p.getByRole("region", { name: "About this demo" }).evaluate((e) => e.style.setProperty("display", "none"));
    await go?.(p);
    await settled(p);
    await p.evaluate(() => { document.activeElement?.blur?.(); scrollTo(0, 0); });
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
