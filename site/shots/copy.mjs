/** One copy of the demo for every picture, so that they show the same people and use up one visit. */
import { existsSync } from "node:fs";
import { DEMO } from "../config.mjs";

const KEPT = process.env.HARBOR_STATE, URL_OF = process.env.HARBOR_DEMO ?? DEMO.url;
const line = (page) => page.getByRole("region", { name: "About this demo" });

/**
 * Gives every page the time of the computer the demo runs on, so that a demo started with another hour is shown at that hour.
 * The time goes on from there.
 */
async function sameTime(browser, url) {
  const asked = Date.now(), ahead = Date.parse((await fetch(url)).headers.get("date") ?? "") - asked;
  if (!(Math.abs(ahead) > 60_000)) return;
  const open = browser.newContext.bind(browser);
  browser.newContext = async (looks) => { const context = await open(looks); await context.clock.install({ time: Date.now() + ahead }); return context; };
}

/**
 * Comes in as the administrator, at the public demo or the one HARBOR_DEMO names. With HARBOR_STATE set to a file,
 * the copy is kept there and used again as long as it lives.
 */
export async function copy(browser, looks) {
  await sameTime(browser, URL_OF);
  const again = Boolean(KEPT && existsSync(KEPT)), context = await browser.newContext({ ...looks, baseURL: URL_OF, storageState: again ? KEPT : undefined }), page = await context.newPage();
  page.setDefaultTimeout(20_000);
  await page.goto("/");
  const door = page.getByRole("list", { name: "Start as" }).getByRole("button", { name: /^Administrator/ }), inside = line(page);
  await door.or(inside).first().waitFor();
  if (await door.isVisible()) {
    if (again) throw new Error(`The copy in ${KEPT} is gone. Remove the file to open another one.`);
    await door.click();
    const no = page.getByText(/Too many copies are open|You have opened/);
    await inside.or(no).first().waitFor({ timeout: 300_000 });
    if (await no.isVisible()) throw new Error(await page.locator("main").innerText());
  }
  let state;
  const keep = async () => { state = await context.storageState(KEPT ? { path: KEPT } : {}); };
  /** Looks at the same copy as somebody with another job. A copy has one session, so the one before ends with it. */
  const as = async (job) => {
    const seen = line(page).getByRole("button", { name: `Viewing as ${job}. Change` });
    if (!(await seen.isVisible())) {
      await line(page).getByRole("button", { name: /^Viewing as/ }).click();
      await page.getByRole("menuitemradio", { name: new RegExp(`^${job}`) }).or(page.getByRole("menuitem", { name: new RegExp(`^${job}`) })).first().click();
      await seen.waitFor({ timeout: 30_000 });
    }
    await keep();
    return state;
  };
  await as("Administrator");
  const get = async (path) => { const a = await context.request.get(URL_OF + path); if (!a.ok()) throw new Error(`${path} answers ${a.status()}`); return a.json(); };
  return { page, get, as, base: URL_OF };
}

/** The line that says it is a demo. Your own Harbor does not have it. */
export const withoutDemoLine = (page) => line(page).evaluate((e) => e.style.setProperty("display", "none"));

/** The place nearest to a height where the screen can end without cutting through a word or a button, or leaving a heading without what it is about. */
export const whole = (p, high) => p.evaluate((high) => {
  const all = [...document.querySelectorAll("main :is(button, a, select, input, h2, h3, h4, legend)")].map((e) => { const r = e.getBoundingClientRect(); return { top: r.top, bottom: r.bottom + (e.matches("h2, h3, h4, legend") ? 48 : 0), width: r.width, height: r.height }; }), words = document.createTreeWalker(document.querySelector("main"), NodeFilter.SHOW_TEXT), range = document.createRange();
  while (words.nextNode()) if (words.currentNode.data.trim()) { range.selectNodeContents(words.currentNode); all.push(...range.getClientRects()); }
  const seen = all.filter((r) => r.width > 2 && r.height > 2);
  // The panel of a row is as high as the window, and its buttons stand below what it says.
  const panel = document.querySelector(".panel"), foot = panel?.querySelector(":scope > footer"), said = panel ? [...panel.querySelectorAll("*")].filter((e) => !e.children.length && !foot?.contains(e)).map((e) => e.getBoundingClientRect().bottom + (foot?.offsetHeight ?? 0)) : [];
  const last = Math.ceil(Math.max(...seen.map((r) => r.top + r.height), ...said) + 20);
  if (last < high) return last;
  const free = (y) => !seen.some((r) => r.top - 3 < y && r.bottom + 6 > y);
  // Two columns beside each other may leave no such place for a while, so it can also lie a little lower.
  for (let y = high; y > high * .7; y--) if (free(y)) return y;
  for (let y = high; y < high * 1.3; y++) if (free(y)) return y;
  return high;
}, high);

/** Writes WebP with Chromium, so nothing has to be installed. */
export async function encoder(browser, quality) {
  const page = await browser.newPage();
  return async (png, scale = 1) => Buffer.from(await page.evaluate(async ([data, scale, quality]) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
    const canvas = Object.assign(document.createElement("canvas"), { width: Math.round(bitmap.width * scale), height: Math.round(bitmap.height * scale) }), to = canvas.getContext("2d");
    to.imageSmoothingQuality = "high";
    to.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    return canvas.toDataURL("image/webp", quality).split(",")[1];
  }, [png.toString("base64"), scale, quality]), "base64");
}
