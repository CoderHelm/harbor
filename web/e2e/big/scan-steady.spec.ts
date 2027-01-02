import { expect, type Page, test } from "@playwright/test";
import { desk, someone } from "./at-desk";
import { NOW } from "./world";

/** One frame of the screen: its look, its ground color and where everything stands. */
type Frame = { at: number; look: string; ground: string; boxes: Record<string, string> };
declare global { interface Window { painted: Frame[] } }
const sizes = [[1440, 900], [390, 844], [820, 1180]] as const;
const picture = `<svg xmlns="http://www.w3.org/2000/svg" width="240" height="240"><rect width="240" height="240" fill="#8fa3ad"/></svg>`;
const plain = {
  words: {}, logo: null as string | null, accent: "none", background: "dark", answers: "soft", photo: true, first_name: true, amount: true, no_photo: "ask",
  photo_years_child: 1, photo_years_adult: 5, sounds: { yes: "soft", no: "soft", again: "soft" },
};
type Photo = "at once" | "late" | "broken" | "none";

/** Writes down every frame from now on. */
const record = (page: Page) => page.evaluate(() => {
  window.painted = [];
  const note = (at: number) => {
    const all = document.querySelector(".scan-mode")!, boxes: Record<string, string> = {};
    for (const [name, of] of [["photo", ".scan-photo"], ["name", ".scan-says strong b"], ["word", ".scan-says strong"], ["sign", ".scan-says svg"], ["logo", ".scan-logo"], ["title", ".scan-top h1"]] as const) {
      const r = all.querySelector(of)?.getBoundingClientRect();
      if (r) boxes[name] = [r.left, r.top, r.width, r.height].map(Math.round).join(",");
    }
    window.painted.push({ at, look: ["yes", "counter", "again", "heard", "waiting"].find((l) => all.classList.contains(l))!, ground: getComputedStyle(all).backgroundColor, boxes });
    requestAnimationFrame(note);
  };
  requestAnimationFrame(note);
});

/** The card that ends in 0 is a no. */
const answers = (page: Page, photo: Photo, asks: number, sent: number[] = []) =>
  page.route("**/v1/desk/screen/scan", async (r) => {
    const { text } = r.request().postDataJSON() as { text: string }, n = Number(text.slice(-1));
    await new Promise((done) => setTimeout(done, asks));
    sent.push(Date.now());
    return r.fulfill({ json: { answer: n ? "yes" : "no", entry_id: `entry-${text}`, first_name: n ? someone(n).name.split(" ")[0] : null, photo: n && photo !== "none" ? `entry-${text}` : null, photo_missing: false } });
  });

async function open(page: Page, photo: Photo, { asks = 60, logo = false } = {}) {
  const sent: number[] = [];
  await page.addInitScript(() => {
    localStorage.setItem("harbor-scan-mode", JSON.stringify({ camera: false }));
    Object.defineProperty(navigator, "wakeLock", { configurable: true, value: { request: async () => ({ release: async () => undefined }) } });
  });
  await desk(page, 3);
  await page.route("**/v1/desk/screen/photos/*", async (r) => {
    if (photo === "broken") return r.fulfill({ status: 500, contentType: "application/problem+json", body: "{}" });
    if (photo === "late") await new Promise((done) => setTimeout(done, 600));
    return r.fulfill({ contentType: "image/svg+xml", body: picture });
  });
  await page.route("**/v1/desk/screen/logo?*", async (r) => { await new Promise((done) => setTimeout(done, 500)); return r.fulfill({ contentType: "image/svg+xml", body: picture }); });
  await page.route("**/v1/desk/screen?*", (r) => r.fulfill({ json: { card_lengths: [8], ...(logo && { screens: { ...plain, logo: "mark" } }) } }));
  await answers(page, photo, asks, sent);
  await page.goto("/desk/scan");
  await expect(page.locator(".scan-says strong:visible")).toHaveText("Scan your card or phone");
  await page.evaluate(() => document.fonts.ready);
  return { sent };
}
const scan = async (page: Page, number: string) => { await page.keyboard.type(number); await page.keyboard.press("Enter"); };
/** The same twice in a row is one. */
const turns = (all: string[]) => all.filter((one, n) => one !== all[n - 1]);

for (const photo of ["at once", "late", "broken", "none"] as const) {
  test(`nothing moves and no color comes between when the photo is ${photo}`, async ({ page }) => {
    await open(page, photo);
    for (const [width, height] of sizes) {
      await page.setViewportSize({ width, height });
      await expect(page.locator(".scan-mode.waiting")).toBeVisible({ timeout: 8_000 });
      await page.waitForTimeout(200);
      await record(page);
      await scan(page, "10000001");
      await expect(page.locator(".scan-mode.yes")).toBeVisible();
      await page.waitForTimeout(1_200);
      const frames = await page.evaluate(() => window.painted), told = `${photo} at ${width}`;
      await page.screenshot({ path: `shots/steady-${photo.replace(" ", "-")}-${width}.png` });
      test.info().annotations.push({ type: told, description: turns(frames.map((f) => `${f.look} ${f.ground} ${JSON.stringify(f.boxes)}`)).join("\n") });
      const answer = frames.filter((f) => f.look === "yes");
      expect.soft(turns(answer.map((f) => JSON.stringify(f.boxes))), `${told}: everything stays where it first stood`).toHaveLength(1);
      expect.soft(turns(frames.map((f) => `${f.look} ${f.ground}`)), `${told}: from waiting straight to the answer`).toEqual([`waiting ${frames[0]!.ground}`, `yes ${answer.at(-1)!.ground}`]);
      expect.soft(turns(frames.filter((f) => f.look === "waiting").map((f) => JSON.stringify(f.boxes))), `${told}: the waiting screen stays as it is`).toHaveLength(1);
      expect.soft("photo" in answer.at(-1)!.boxes, told).toBe(photo !== "none");
    }
  });
}

test("an answer waits for its photo four tenths of a second and no longer", async ({ page }) => {
  await page.addInitScript(() => { const play = OscillatorNode.prototype.start; OscillatorNode.prototype.start = function (at) { (window as unknown as { sounds: number[] }).sounds = [...((window as unknown as { sounds?: number[] }).sounds ?? []), Date.now()]; play.call(this, at); }; });
  const { sent } = await open(page, "late");
  await scan(page, "10000001");
  await expect(page.locator(".scan-mode.yes")).toBeVisible();
  const sounds = await page.evaluate(() => (window as unknown as { sounds: number[] }).sounds);
  expect(sounds[0]! - sent[0]!).toBeLessThan(560);
  await expect(page.locator(".scan-photo img")).toBeVisible();
});

test("the next answer follows the one before, and a slow one is asked for on the waiting screen", async ({ page }) => {
  await open(page, "none");
  await scan(page, "10000001");
  await expect(page.locator(".scan-says b")).toHaveText(someone(1).name.split(" ")[0]!);
  await page.waitForTimeout(900);
  await record(page);
  await scan(page, "10000000");
  await expect(page.locator(".scan-mode.counter")).toBeVisible();
  await page.waitForTimeout(100);
  expect(turns((await page.evaluate(() => window.painted)).map((f) => f.look))).toEqual(["yes", "counter"]);
  // Green never stands for somebody who is still asked about.
  await page.unroute("**/v1/desk/screen/scan");
  await page.route("**/v1/desk/screen/scan", async (r) => { await new Promise((done) => setTimeout(done, 2_200)); return r.fulfill({ json: { answer: "yes", entry_id: "e", first_name: "Mila", photo: null, photo_missing: false } }); });
  await page.waitForTimeout(900);
  await record(page);
  await scan(page, "10000002");
  await expect(page.locator(".scan-says strong:visible")).toHaveText("Checking", { timeout: 2_000 });
  await expect(page.locator(".scan-says strong:visible")).toHaveText("Welcome, Mila");
  await page.waitForTimeout(100);
  const frames = await page.evaluate(() => window.painted), looks = turns(frames.map((f) => `${f.look} ${f.ground}`)), waiting = frames.find((f) => f.look === "waiting")!;
  expect(looks).toEqual([`counter ${frames[0]!.ground}`, `waiting ${waiting.ground}`, `heard ${waiting.ground}`, `yes ${frames.at(-1)!.ground}`]);
  expect(waiting.at - frames[0]!.at).toBeLessThan(700);
});

test("a slow answer moves nothing, and without one they are sent to the front desk", async ({ page }) => {
  test.setTimeout(90_000);
  await open(page, "at once", { asks: 2_900, logo: true });
  const word = page.locator(".scan-says strong:visible"), ends = [["10000001", "Welcome, ", "yes"], ["10000002", "Please see the front desk", "counter"]] as const;
  for (const [width, height] of sizes) for (const [card, says, look] of ends) {
    await page.setViewportSize({ width, height });
    await expect(page.locator(".scan-mode.waiting .scan-logo img")).toBeVisible({ timeout: 15_000 });
    await expect(word).toHaveText("Scan your card or phone");
    if (look === "counter") await page.route("**/v1/desk/screen/scan", () => undefined);
    await page.waitForTimeout(200);
    await record(page);
    await scan(page, card);
    await expect(word).toHaveText("Checking", { timeout: 2_500 });
    await page.screenshot({ path: `shots/steady-checking-${width}.png` });
    await expect(word).toContainText(says, { timeout: 12_000 });
    await page.waitForTimeout(300);
    const frames = await page.evaluate(() => window.painted), before = frames.filter((f) => f.look !== look), told = `${look} at ${width}`;
    expect.soft(turns(before.map((f) => `${f.ground} ${JSON.stringify(f.boxes)}`)), `${told}: nothing moves while it is asked`).toHaveLength(1);
    expect.soft(turns(frames.map((f) => f.look)), told).toEqual(["waiting", "heard", look]);
    expect.soft(turns(frames.filter((f) => f.look === look).map((f) => `${f.ground} ${JSON.stringify(f.boxes)}`)), `${told}: one answer`).toHaveLength(1);
    await page.unroute("**/v1/desk/screen/scan");
    await answers(page, "at once", 2_900);
  }
});

test("the logo has its place before it is there, and after each answer", async ({ page }) => {
  await open(page, "none", { logo: true });
  await record(page);
  await expect(page.locator(".scan-logo img")).toBeVisible();
  await page.screenshot({ path: "shots/steady-logo-1440.png" });
  await scan(page, "10000001");
  await expect(page.locator(".scan-mode.yes")).toBeVisible();
  await expect(page.locator(".scan-mode.waiting")).toBeVisible({ timeout: 8_000 });
  await page.waitForTimeout(700);
  const waiting = (await page.evaluate(() => window.painted)).filter((f) => f.look === "waiting");
  expect(turns(waiting.map((f) => JSON.stringify(f.boxes)))).toHaveLength(1);
  expect(waiting[0]!.boxes).toHaveProperty("logo");
});

test("the answer at the front desk keeps its places when the photo is late or broken", async ({ page }) => {
  let broken = false;
  await desk(page, 3);
  await page.route("**/v1/people/*/photo?*", async (r) => {
    await new Promise((done) => setTimeout(done, 600));
    return broken ? r.fulfill({ status: 500, contentType: "application/problem+json", body: "{}" }) : r.fulfill({ contentType: "image/svg+xml", body: picture });
  });
  let photo = 0;
  await page.route("**/v1/desk/scan", (r) => {
    const p = someone(51), [first, ...last] = p.name.split(" "), decision = { allowed: true, reason: "ok", words: "One Club", plan: "One Club", until: null };
    const card = { person_id: p.id, first_name: first, last_name: last.join(" "), goes_by: null, age: 34, child: false, born: null, photo: ++photo, photo_from: null, photo_declined: false, home_club: null, joined_on: "2024-03-02", phone: null, decision, classes: [], household: [], loans: [], payers: [], member_of: [], restricted: [], todos: [], guests_left: 2, visits_this_month: 9, last_in: null };
    const entry = { id: `scan-${photo}`, happened_at: `${NOW}T22:52:00Z`, person_id: p.id, name: p.name, photo: null, point: "Front desk", let_in: true, how: "card", reason: "ok", words: "One Club", overruled: false, note: null, offline: false, undone: false, time_zone: "America/New_York" };
    return r.fulfill({ json: { kind: "person", again: false, words: "One Club", card, guest: null, item: null, entry } });
  });
  for (broken of [false, true]) for (const [width, height] of [[1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto("/desk");
    await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
    await page.evaluate(() => {
      const seen: string[] = [];
      Object.assign(window, { seen });
      const note = () => {
        const all = document.querySelector(".answer.yes");
        if (all) seen.push([".face.large", ".answer-top svg", ".answer-said", "h2"].map((of) => { const r = all.querySelector(of)!.getBoundingClientRect(); return [r.left, r.top, r.width, r.height].map(Math.round).join(","); }).join(" "));
        requestAnimationFrame(note);
      };
      requestAnimationFrame(note);
    });
    await scan(page, "10000001");
    await expect(page.locator(".answer.yes")).toBeVisible();
    await page.waitForTimeout(1_000);
    await page.screenshot({ path: `shots/steady-desk-${broken ? "broken" : "late"}-${width}.png` });
    await expect(page.locator(".answer .face.large")).toHaveText(broken ? /^[A-Z]{2}$/ : "");
    expect.soft(turns(await page.evaluate(() => (window as unknown as { seen: string[] }).seen)), `${broken ? "broken" : "late"} at ${width}`).toHaveLength(1);
  }
});
