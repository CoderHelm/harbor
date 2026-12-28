import { expect, type Page, test } from "@playwright/test";
import { seen, type Seen } from "../codes";
import { problems } from "../readable";
import { desk, someone } from "./at-desk";
import { NOW } from "./world";

declare global { interface Window { heard: number[]; sees?: Seen; locks: number } }
const YES = [880, 1318], NO = [233, 233, 233], AGAIN = [150];
const heard = async (page: Page) => { const all = await page.evaluate(() => window.heard); await page.evaluate(() => { window.heard = []; }); return all; };

type Said = { answer: string; words?: string; hold?: number; status?: number; more?: object };
/** Cards by their number. The last digit is whose it is. */
const cards: Record<string, Said> = {
  "10000001": { answer: "yes", words: "One Club" }, "10000002": { answer: "yes", words: "One Club", more: { class: "Strength Hour", class_starts_local: `${NOW}T18:00`, came_in_at: `${NOW}T11:07:00Z` } },
  "10000003": { answer: "no", words: "Overdue: 45.00 USD since 2026-12-01." }, "10000004": { answer: "yes", words: "One Club" }, "10000005": { answer: "ask", words: "Guests check in at the desk." },
  "10000006": { answer: "yes", words: "One Club", hold: 2_200 }, "10000007": { answer: "no", status: 503 }, "10000008": { answer: "no", status: 401 }, "20000001": { answer: "again", words: "This code is old. Ask them to open the app again." },
};
const first = (n: number) => someone(n).name.split(" ")[0]!;

async function open(page: Page, seenBy: "members" | "staff" | undefined, { camera = false, refuses = false } = {}) {
  await page.addInitScript(({ seenBy, camera, refuses }) => {
    window.heard = [];
    window.locks = 0;
    const play = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (at) { window.heard.push(Math.round(this.frequency.value)); play.call(this, at); };
    if (seenBy) localStorage.setItem("harbor-scan-mode", JSON.stringify({ seenBy, camera }));
    Object.defineProperty(navigator, "wakeLock", { configurable: true, value: { request: async () => { if (refuses) throw new DOMException("no", "NotAllowedError"); window.locks++; return { release: async () => { window.locks--; } }; } } });
  }, { seenBy, camera, refuses });
  const asked: { text: string; seen_by: string; again: boolean }[] = [], state = { letIn: false };
  await desk(page, 3);
  await page.route("**/v1/desk/screen?*", (r) => r.fulfill({ json: { card_lengths: [8] } }));
  await page.route("**/v1/desk/screen/entries/*", (r) => r.fulfill({ json: { let_in: state.letIn } }));
  await page.route("**/v1/desk/screen/scan", async (route) => {
    const body = route.request().postDataJSON() as (typeof asked)[number], { answer, words = "", hold = 0, status, more } = cards[body.text]!, n = Number(body.text.slice(-1)), p = someone(n), about = answer !== "again";
    asked.push(body);
    if (hold) await new Promise((done) => setTimeout(done, hold));
    if (status) return route.fulfill({ status, contentType: "application/problem+json", body: JSON.stringify({ type: status === 401 ? "signed_out" : "down", status, detail: "Harbor does not answer." }) });
    return route.fulfill({ json: { answer, entry_id: `entry-${body.text}`, first_name: about ? first(n) : null, staff: body.seen_by === "staff" ? { person_id: about ? p.id : null, name: about ? p.name : null, photo: null, words, class: null, class_starts_local: null, came_in_at: null, ...more } : null } });
  });
  await page.goto("/desk/scan");
  if (seenBy) await expect(word(page)).toHaveText("Scan your card or phone");
  return { asked, state };
}
const scan = async (page: Page, number: string) => { await page.keyboard.type(number); await page.keyboard.press("Enter"); };
const says = (page: Page) => page.locator(".scan-says"), word = (page: Page) => says(page).locator("strong"), root = (page: Page) => page.locator(".scan-mode");
const still = (page: Page) => page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));
const sizes = [[1440, 900], [1920, 1080], [1024, 768], [1180, 820], [820, 1180], [390, 844]] as const;

const shown = {
  members: [["yes", "10000001", "Come in", YES], ["no", "10000003", "Please see the front desk", NO], ["again", "20000001", "Scan again", AGAIN], ["guest", "10000005", "Please see the front desk", NO], ["none", "10000007", "No answer", NO]],
  staff: [["yes", "10000002", "Let in", YES], ["no", "10000003", "Don’t let in", NO], ["again", "20000001", "Scan again", AGAIN], ["guest", "10000005", "See them at the desk", NO], ["none", "10000007", "No answer", NO]],
} as const;
for (const kind of ["members", "staff"] as const) test(`each answer fills the screen ${kind} look at, on every screen and the same in the dark`, async ({ page }) => {
  test.setTimeout(180_000);
  await open(page, kind);
  await expect(word(page)).toHaveText("Scan your card or phone");
  for (const [width, height] of sizes) { await page.setViewportSize({ width, height }); await page.screenshot({ path: `shots/scan-${kind}-waiting-${width}.png` }); }
  for (const [name, number, text, notes] of shown[kind]) {
    const colours: string[] = [];
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      for (const [width, height] of sizes) {
        await page.setViewportSize({ width, height });
        await heard(page);
        await scan(page, number);
        // The answer of the size before says the same, so this one is known by its sound.
        await expect.poll(() => page.evaluate(() => window.heard), `${name} sounds once`).toEqual(notes);
        await expect(word(page)).toHaveText(text);
        await still(page);
        const fits = await page.evaluate(() => { const box = document.querySelector(".scan-mode")!.getBoundingClientRect(), top = document.querySelector(".scan-top")!.getBoundingClientRect(); return [...document.querySelectorAll(".scan-says :is(strong, b, p, svg, .face)")].map((e) => [e.tagName, e.getBoundingClientRect()] as const).filter(([, r]) => r.left < box.left || r.right > box.right + 1 || r.top < top.bottom - 1 || r.bottom > box.bottom).map(([tag, r]) => `${tag} ${Math.round(r.top)} to ${Math.round(r.bottom)}, ${Math.round(r.left)} to ${Math.round(r.right)}`); });
        await page.screenshot({ path: `shots/scan-${kind}-${name}-${width}-${colorScheme}.png` });
        expect(fits, `${name} at ${width}: everything is on the screen`).toEqual([]);
        const aside = await page.evaluate(() => { const all = [...document.querySelectorAll(".scan-says :is(strong, b, p, svg, .face)")].map((e) => { const words = document.createRange(); words.selectNodeContents(e); const r = (e.matches("svg, .face") ? e : words).getBoundingClientRect(); return [r.left, r.right] as const; }); return (Math.min(...all.map(([l]) => l)) + Math.max(...all.map(([, r]) => r)) - innerWidth) / 2 / innerWidth; });
        expect(Math.abs(aside), `${name} at ${width} stands in the middle`).toBeLessThanOrEqual(0.03);
        // It is read from the other side of a hall.
        expect((await word(page).evaluate((e) => Number.parseFloat(getComputedStyle(e).fontSize))) / width, `${name} at ${width}`).toBeGreaterThanOrEqual(0.08);
      }
      colours.push(await root(page).evaluate((e) => { const s = getComputedStyle(e); return `${s.backgroundColor} ${s.color}`; }));
      expect(await problems(page), `${name}, ${colorScheme}`).toEqual([]);
    }
    if (name === "yes" || name === "no") expect(colours[0]).toBe(colours[1]);
  }
});

test("four people within three seconds each see their own answer, in their order", async ({ page }) => {
  await open(page, "members");
  await expect(word(page)).toBeVisible();
  // Every state the screen went through, with the moment it came.
  await page.evaluate(() => {
    const seen: [number, string, string][] = [];
    Object.assign(window, { seen });
    const note = () => { const all = document.querySelector(".scan-mode")!, now = [all.classList[1]!, all.querySelector(".scan-says b")?.textContent ?? ""] as const, last = seen.at(-1); if (last?.[1] !== now[0] || last[2] !== now[1]) seen.push([performance.now(), ...now]); };
    new MutationObserver(note).observe(document.querySelector(".scan-mode")!, { subtree: true, childList: true, attributes: true });
  });
  // The first answer is held back until the others are there.
  cards["10000001"]!.hold = 900;
  for (const n of [1, 2, 3, 4]) await scan(page, `1000000${n}`);
  await expect(says(page).locator("b")).toHaveText(first(4), { timeout: 8_000 });
  delete cards["10000001"]!.hold;
  const all = (await page.evaluate(() => (window as unknown as { seen: [number, string, string][] }).seen)).filter(([, look], n) => look !== "heard" && (n > 0 || look !== "waiting"));
  expect(all.map(([, look, name]) => [look, name])).toEqual([["yes", first(1)], ["yes", first(2)], ["no", first(3)], ["yes", first(4)]]);
  for (let i = 1; i < all.length; i++) expect(all[i]![0] - all[i - 1]![0]).toBeGreaterThanOrEqual(780);
  expect(await heard(page)).toEqual([...YES, ...YES, ...NO, ...YES]);
});

test("four cards without a pause are four scans, however slow the computer or the scanner is", async ({ page }) => {
  const { asked } = await open(page, "members"), four = ["10000001", "10000002", "10000003", "10000004"], cpu = await page.context().newCDPSession(page);
  await expect(word(page)).toBeVisible();
  for (const [rate, delay] of [[1, 0], [4, 0], [12, 0], [1, 120]] as const) {
    asked.length = 0;
    await cpu.send("Emulation.setCPUThrottlingRate", { rate });
    for (const n of four) { await page.keyboard.type(n, { delay }); await page.keyboard.press("Enter"); }
    await expect.poll(() => asked.map((a) => a.text), { message: `${rate} times slower, ${delay} ms between two letters`, timeout: 30_000 }).toEqual(four);
  }
});

test("the screen hears a scan at once, says when it is still asking, and is never green without an answer", async ({ page }) => {
  await open(page, "members");
  await scan(page, "10000001");
  await expect(root(page)).toHaveClass(/ yes /);
  await heard(page);
  // The answer of the one before leaves with the next scan.
  await page.waitForTimeout(850);
  await scan(page, "10000006");
  await expect(root(page)).toHaveClass(/ heard /, { timeout: 150 });
  await expect(word(page)).toHaveText("Checking");
  await expect(word(page)).toHaveText("Come in");
  // Nobody answers. The line is cut. Both say so, with the sound of a no.
  await page.waitForTimeout(850);
  await scan(page, "10000007");
  await expect(word(page)).toHaveText("No answer");
  await expect(root(page)).toHaveClass(/ none /);
  await page.waitForTimeout(850);
  await page.route("**/v1/desk/screen/scan", (r) => r.abort());
  await scan(page, "10000001");
  await expect(root(page)).toHaveClass(/ none /);
  expect(await heard(page)).toEqual([...YES, ...NO, ...NO]);
});

test("an ended session is no yes", async ({ page }) => {
  await open(page, "members");
  await scan(page, "10000001");
  await expect(root(page)).toHaveClass(/ yes /);
  await page.route("**/v1/session", (r) => r.fulfill({ status: 401, contentType: "application/problem+json", json: { type: "signed_out", status: 401, detail: "Sign in to continue." } }));
  await page.waitForTimeout(850);
  await scan(page, "10000008");
  await expect(page.locator(".scan-mode.yes")).toHaveCount(0);
});

test("what members see holds no reason and no last name, neither on the page nor in the answer", async ({ page }) => {
  const { asked } = await open(page, "members"), answers: string[] = [];
  page.on("response", async (r) => { if (/\/v1\/(desk|people)/.test(r.url())) answers.push(await r.text().catch(() => "")); });
  await scan(page, "10000003");
  await expect(word(page)).toHaveText("Please see the front desk");
  await expect(says(page)).toHaveText(`Please see the front desk${first(3)}`);
  expect(asked.at(-1)!.seen_by).toBe("members");
  const last = someone(3).name.split(" ").at(-1)!;
  for (const text of [...answers, await root(page).innerText()]) { expect(text).not.toContain(last); expect(text).not.toContain("Overdue"); }
  await expect(says(page).locator(".face")).toHaveCount(0);
});

test("whoever is let in at the desk meanwhile is told so where they stand", async ({ page }) => {
  const { state } = await open(page, "staff");
  await scan(page, "10000003");
  await expect(word(page)).toHaveText("Don’t let in");
  await expect(says(page)).toContainText("Overdue: $45.00 since Dec 1, 2026");
  state.letIn = true;
  await expect(word(page)).toHaveText("Let in");
  await expect(says(page).locator("b")).toHaveText(someone(3).name);
  expect(await heard(page)).toEqual([...NO, ...YES]);
  // After four seconds the screen waits for the next one.
  await expect(word(page)).toHaveText("Scan your card or phone", { timeout: 6_000 });
});

test("scan mode is chosen once on a computer, and one press leads back to the desk", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, undefined);
  await page.goto("/desk");
  await page.getByRole("button", { name: "Scan mode" }).click();
  await expect(page.getByRole("radio", { name: /^Members/ })).toBeChecked();
  for (const colorScheme of ["light", "dark"] as const) for (const [width, height] of sizes) {
    await page.emulateMedia({ colorScheme });
    await page.setViewportSize({ width, height });
    await page.screenshot({ path: `shots/scan-start-${width}-${colorScheme}.png` });
  }
  expect(await problems(page)).toEqual([]);
  await page.getByRole("group", { name: "Try the sounds" }).getByRole("button", { name: "Not yet" }).click();
  await expect.poll(() => heard(page)).toEqual(NO);
  await page.getByRole("radio", { name: /^Staff/ }).check();
  await page.getByRole("button", { name: "Start" }).click();
  await scan(page, "10000002");
  await expect(says(page)).toContainText("Strength Hour at 6:00 PM");
  await expect(says(page)).toContainText("Came in at");
  expect(await page.evaluate(() => window.locks)).toBe(1);
  // Loaded again it goes on as it was.
  await page.reload();
  await expect(word(page)).toHaveText("Scan your card or phone");
  await expect(page.getByRole("button", { name: "Sound", exact: true })).toHaveAttribute("aria-pressed", "false");
  await scan(page, "10000001");
  await expect(says(page).locator("b")).toHaveText(someone(1).name);
  await expect(page.getByRole("button", { name: "Sound", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/\/desk$/);
  expect(await page.evaluate(() => window.locks)).toBe(0);
  // A small screen has it under More.
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Scan mode" }).click();
  await page.getByRole("link", { name: "Back to the desk" }).click();
  await expect(page).toHaveURL(/\/desk$/);
});

test("a browser that lets the screen go dark is said once", async ({ page }) => {
  await open(page, "members", { refuses: true });
  await expect(page.getByText("This browser lets the screen go dark.")).toHaveCount(1);
});

test("the camera stays on, and a code that is held there counts once", async ({ page }) => {
  await page.addInitScript(() => {
    navigator.mediaDevices.enumerateDevices = async () => [];
    navigator.mediaDevices.getUserMedia = async () => {
      const paper = Object.assign(document.createElement("canvas"), { width: 1280, height: 720 }), pen = paper.getContext("2d")!;
      const draw = () => { pen.fillStyle = "#f4f3f0"; pen.fillRect(0, 0, 1280, 720); const s = window.sees; if (s) { const p = pen.createImageData(s.width, s.height); s.light.forEach((l, i) => p.data.set([l, l, l, 255], i * 4)); pen.putImageData(p, 0, 0); } };
      draw();
      setInterval(draw, 100);
      return paper.captureStream(10);
    };
  });
  await page.setViewportSize({ width: 1180, height: 820 });
  const { asked } = await open(page, "members", { camera: true });
  await expect(page.getByRole("complementary", { name: "Camera" })).toBeVisible();
  await expect(page.getByText("Starting the camera")).toHaveCount(0);
  await page.screenshot({ path: "shots/scan-camera-1180.png" });
  await page.evaluate((s) => { window.sees = s; }, seen("qr", "10000001", false));
  await expect(word(page)).toHaveText("Come in");
  await page.waitForTimeout(3_000);
  expect(asked.map((a) => a.text)).toEqual(["10000001"]);
  await page.evaluate((s) => { window.sees = s; }, seen("qr", "10000003", false));
  await expect(word(page)).toHaveText("Please see the front desk");
  // The same person holds it there anew.
  await page.evaluate(() => { window.sees = undefined; });
  await page.waitForTimeout(2_500);
  await page.evaluate((s) => { window.sees = s; }, seen("qr", "10000003", false));
  await expect.poll(() => asked.map((a) => a.text)).toEqual(["10000001", "10000003", "10000003"]);
});

test("the desk hears somebody who was refused elsewhere, once, and not one that another desk has", async ({ page }) => {
  await open(page, "members");
  await page.goto("/desk");
  await page.keyboard.press("Shift");
  await expect(page.getByRole("region", { name: "At the desk" }).getByRole("button")).toHaveCount(3);
  expect(await heard(page)).toEqual([]);
  const wait = (n: number, more = {}) => ({ person_id: someone(20 + n).id, name: someone(20 + n).name, photo: null, reason: "ended", words: "", since: `${NOW}T22:50:00Z`, taken_by: null, mine: false, born_in: null, ...more });
  let waiting = [0, 1, 2, 3].map((n) => wait(n));
  await page.route("**/v1/desk/floor?*", (r) => r.fulfill({ json: { waiting, came_in: [], in_today: 0, card_lengths: [], machines: 0, not_working: [] } }));
  await expect.poll(() => page.evaluate(() => window.heard), { timeout: 12_000 }).toEqual(NO);
  waiting = [...waiting, wait(4, { taken_by: "Jo Ek" })];
  await expect(page.getByRole("region", { name: "At the desk" }).getByRole("button")).toHaveCount(5, { timeout: 12_000 });
  expect(await heard(page)).toEqual(NO);
});
