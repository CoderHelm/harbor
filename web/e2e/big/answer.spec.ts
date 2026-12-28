import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { desk, someone } from "./at-desk";
import { NOW } from "./world";

declare global { interface Window { heard: number[] } }
/** What the page gave to the loudspeaker: how high each note is. */
const heard = async (page: Page) => { const all = await page.evaluate(() => window.heard); await page.evaluate(() => { window.heard = []; }); return all; };
const YES = [880, 1318], NO = [233, 233, 233], AGAIN = [150];

const klass = { session_id: "s1", booking_id: "b1", name: "Strength Hour", space: "Studio 2", starts_local: `${NOW}T18:00`, state: "booked" };
type Said = { reason?: string; words?: string; card?: object; entry?: object | null; kind?: string; again?: boolean; hold?: number; status?: number };
/** Cards by their number, and what Harbor says to each. */
const cards: Record<string, Said> = {
  "10000001": {}, "10000002": {}, "10000003": { reason: "owes", words: "Overdue: 45.00 USD since 2026-12-01.", card: { classes: [klass], payers: [{ person_id: someone(3).id, name: someone(3).name, owes_minor: 4500, overdue_minor: 4500, overdue_since: "2026-12-01", credit_minor: 0 }] } },
  "10000004": {}, "10000005": { reason: "ended", words: "One Club ended on 2026-12-14." }, "10000006": { reason: "blocked", words: "Blocked from coming in. Unpaid damage.", card: { classes: [klass] } },
  "10000007": { again: true }, "10000008": { hold: 1_500 }, "10000009": { status: 503 },
  "10000010": { reason: "booked", words: "Booked for Strength Hour at 18:00.", card: { classes: [klass] } },
  "20000001": { kind: "unknown", reason: "code_old", words: "This code is old. Ask them to open the app again." }, "20000002": { kind: "unknown", reason: "unknown", words: "Nothing matches that code." },
};
async function open(page: Page, role: Parameters<typeof desk>[4] = "front-desk") {
  await page.addInitScript(() => {
    window.heard = [];
    const play = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (at) { window.heard.push(Math.round(this.frequency.value)); play.call(this, at); };
  });
  await desk(page, 3, ["ended"], 0, role);
  await page.route("**/v1/desk/scan", async (route) => {
    const { text } = route.request().postDataJSON() as { text: string }, { reason = "ok", words = "One Club", card, kind = "person", again = false, hold = 0, status } = cards[text]!, n = Number(text.slice(-1)), p = someone(n || 10), [first, ...last] = p.name.split(" ");
    if (hold) await new Promise((done) => setTimeout(done, hold));
    if (status) return route.fulfill({ status, contentType: "application/problem+json", body: JSON.stringify({ type: "down", title: "Down", status, detail: "Harbor does not answer. Try again." }) });
    const decision = { allowed: ["ok", "booked"].includes(reason), reason, words, plan: ["ended", "booked"].includes(reason) ? null : "One Club", until: null };
    const entry = { id: `scan-${text}`, happened_at: `${NOW}T22:${again ? "49" : "52"}:00Z`, person_id: kind === "person" ? p.id : null, name: p.name, photo: null, point: "Front desk", let_in: decision.allowed, how: "card", reason, words, overruled: false, note: null, offline: false, undone: false, time_zone: "America/New_York" };
    const whole = { person_id: p.id, first_name: first, last_name: last.join(" "), goes_by: null, age: 34, photo: null, home_club: null, joined_on: "2024-03-02", phone: null, decision, classes: [], household: [], loans: [], payers: [], member_of: [], todos: [], guests_left: 2, visits_this_month: 9, last_in: null, ...card };
    return route.fulfill({ json: { kind, again, words, card: kind === "person" ? whole : null, guest: null, item: null, entry } });
  });
  await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
}
const scan = async (page: Page, number: string) => { await page.keyboard.type(number); await page.keyboard.press("Enter"); };
const band = (page: Page) => page.locator(".answer"), said = (page: Page) => page.locator(".answer-said > strong");
const search = (page: Page) => page.getByRole("combobox", { name: "Scan a card or type a name" });
const still = (page: Page) => page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));

const shown = [
  ["yes", "10000001", "Let in", YES], ["booked", "10000010", "Let in", YES], ["yet", "10000003", "Don’t let in yet", NO], ["no", "10000005", "Don’t let in", NO], ["again", "20000001", "Scan again", AGAIN], ["nobody", "20000002", "Don’t let in yet", NO],
] as const;

test("each answer has its word, its colour and its sound, on every screen", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  for (const [name, number, text, notes] of shown) {
    await scan(page, number);
    await expect(said(page)).toHaveText(text);
    expect(await heard(page), `${name} sounds once`).toEqual(notes);
    await still(page);
    const colours: string[] = [];
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      for (const [width, height] of [[1440, 900], [1260, 800], [1024, 768], [1920, 1080], [2560, 1300], [820, 1180], [390, 844]] as const) {
        await page.setViewportSize({ width, height });
        await still(page);
        // Taken in one look, since the page still moves a little after the window has changed.
        const [box, middle, letters, shape] = await page.evaluate(() => [".answer", ".desk-now", ".answer-said", ".answer > svg"].map((x) => document.querySelector(x)!.getBoundingClientRect().toJSON() as DOMRect)) as [DOMRect, DOMRect, DOMRect, DOMRect];
        const word = (await said(page).boundingBox())!;
        expect([Math.round(box.x), Math.round(box.width)], `${name} fills its column at ${width}`).toEqual([Math.round(middle.x), Math.round(middle.width)]);
        expect(box.y - middle.y, `${name} is the first thing at ${width}`).toBeLessThanOrEqual(1);
        expect(letters.x - shape.right, `${name}: the word stands beside its shape at ${width}`).toBeLessThanOrEqual(30);
        expect(word.height, `${name} is one line at ${width}`).toBeLessThanOrEqual(64);
        expect((await page.getByRole("combobox").first().boundingBox())!.width, `a name fits the search at ${width}`).toBeGreaterThanOrEqual(200);
        expect(await said(page).evaluate((e) => Number.parseFloat(getComputedStyle(e).fontSize)), `${name} at ${width}`).toBeGreaterThanOrEqual(40);
        expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
        await page.screenshot({ path: `shots/answer-${name}-${width}-${colorScheme}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      colours.push(await band(page).evaluate((e) => { const s = getComputedStyle(e); return `${s.backgroundColor} ${getComputedStyle(e.querySelector("strong")!).color}`; }));
      // The word itself is asked, since letters can have a colour of their own.
      const letters = await said(page).evaluate((e) => getComputedStyle(e).color);
      if (name === "again") expect(letters).toBe(await band(page).evaluate((e) => getComputedStyle(e).color)); else expect(letters, `${name}, ${colorScheme}: white on its colour`).toBe("rgb(255, 255, 255)");
      expect(await problems(page), `${name}, ${colorScheme}`).toEqual([]);
    }
    if (name !== "again") expect(colours[0], `${name} is the same in the dark`).toBe(colours[1]);
    await page.emulateMedia({ colorScheme: "light" });
  }
});

/** What somebody sees who does not tell red from green, and what is left in grey. */
const eyes = {
  colour: [1, 0, 0, 0, 1, 0, 0, 0, 1], grey: [0.213, 0.715, 0.072, 0.213, 0.715, 0.072, 0.213, 0.715, 0.072],
  "no red": [0.152, 1.053, -0.205, 0.115, 0.786, 0.099, -0.004, -0.048, 1.052], "no green": [0.367, 0.861, -0.228, 0.28, 0.673, 0.047, -0.012, 0.043, 0.969],
};
test("the answers are told apart 160 pixels wide, in grey and without red or green", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const pictures: string[] = [];
  for (const number of ["10000001", "10000005", "20000001"]) {
    await scan(page, number);
    await expect(band(page)).toBeVisible();
    await still(page);
    pictures.push((await band(page).screenshot()).toString("base64"));
    await page.keyboard.press("Escape");
  }
  for (const [how, m] of Object.entries(eyes)) {
    const apart = await page.evaluate(async ([pictures, m]) => {
      const small = await Promise.all(pictures.map(async (p) => {
        const image = await createImageBitmap(new Blob([Uint8Array.from(atob(p), (c) => c.charCodeAt(0))])), pen = new OffscreenCanvas(160, 36).getContext("2d")!;
        pen.drawImage(image, 0, 0, 160, 36);
        const { data } = pen.getImageData(0, 0, 160, 36), light: number[] = [];
        for (let i = 0; i < data.length; i += 4) { const [r, g, b] = [data[i]!, data[i + 1]!, data[i + 2]!]; light.push(0.213 * (m[0]! * r + m[1]! * g + m[2]! * b) + 0.715 * (m[3]! * r + m[4]! * g + m[5]! * b) + 0.072 * (m[6]! * r + m[7]! * g + m[8]! * b)); }
        return light;
      }));
      // How many of the points are clearly lighter in one than in the other.
      const share = (a: number[], b: number[]) => a.filter((v, i) => Math.abs(v - b[i]!) > 40).length / a.length;
      return [share(small[0]!, small[1]!), share(small[0]!, small[2]!), share(small[1]!, small[2]!)];
    }, [pictures, m] as const);
    test.info().annotations.push({ type: how, description: apart.map((x) => x.toFixed(2)).join(" ") });
    expect(Math.min(...apart), `${how}: ${apart}`).toBeGreaterThan(0.15);
  }
});

test("what speaks for somebody stands with the reason, and the button that puts it right comes first", async ({ page }) => {
  await open(page);
  await scan(page, "10000003");
  await expect(band(page).getByRole("status")).toContainText("Overdue: $45.00 since Dec 1, 2026. Booked for Strength Hour at 6:00 PM.");
  await expect(band(page).getByRole("button").first()).toHaveText(/^Take \$45\.00/);
  // A block is a block, whatever is booked.
  await scan(page, "10000006");
  await expect(said(page)).toHaveText("Don’t let in");
  await expect(band(page)).not.toContainText("Booked for");
  await expect(band(page).getByRole("button")).toHaveCount(0);
  // Their plan does not open the club now, and the class does.
  await scan(page, "10000010");
  await expect(said(page)).toHaveText("Let in");
  await expect(band(page).getByRole("status")).toContainText("Checked in at 5:52 PM. Booked for Strength Hour at 6:00 PM.");
  await expect(page.getByText("Member since March 2024", { exact: true })).toBeVisible();
  // The second scan of one visit is a yes with the time of the first.
  await scan(page, "10000007");
  await expect(said(page)).toHaveText("Let in");
  await expect(band(page).getByRole("status")).toContainText("Came in at");
  // An old code is nobody's card, so it is not offered to the next person.
  await scan(page, "20000001");
  await expect(said(page)).toHaveText("Scan again");
  await scan(page, "10000001");
  await expect(page.getByText("is nobody's yet")).toHaveCount(0);
});

test("a yes belongs to the last scan only, also when its answer is slow or never comes", async ({ page }) => {
  await open(page);
  const names: (string | null)[] = [];
  for (const n of [1, 2, 3, 4]) await scan(page, `1000000${n}`);
  await expect(page.getByRole("article", { name: someone(4).name })).toBeVisible();
  expect(await heard(page)).toEqual([...YES, ...YES, ...NO, ...YES]);
  // The next one is asked about. Whoever was let in before does not stand there meanwhile.
  await scan(page, "10000008");
  await expect(said(page)).toHaveText("Checking");
  await expect(page.locator(".answer.yes")).toHaveCount(0);
  await expect(page.getByRole("article")).toHaveCount(0);
  names.push(await page.getByRole("article", { name: someone(8).name }).getAttribute("aria-label"));
  expect(names).toEqual([someone(8).name]);
  await expect(said(page)).toHaveText("Let in");
  await heard(page);
  await scan(page, "10000009");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator(".answer.yes")).toHaveCount(0);
  await expect(page.getByRole("article")).toHaveCount(0);
  expect(await heard(page)).toEqual(NO);
});

test("four cards without a pause are four scans, however slow the computer is", async ({ page }) => {
  const sent: string[] = [], four = ["10000001", "10000002", "10000003", "10000004"];
  page.on("request", (r) => { if (r.url().endsWith("/v1/desk/scan")) sent.push((r.postDataJSON() as { text: string }).text); });
  const cpu = await page.context().newCDPSession(page);
  for (const rate of [1, 4, 12]) {
    sent.length = 0;
    await open(page);
    await cpu.send("Emulation.setCPUThrottlingRate", { rate });
    for (const n of four) await scan(page, n);
    await expect(page.getByRole("article", { name: someone(4).name })).toBeVisible({ timeout: 30_000 });
    expect(sent, `${rate} times slower`).toEqual(four);
    await expect(search(page)).toHaveValue("");
    await cpu.send("Emulation.setCPUThrottlingRate", { rate: 1 });
  }
});

test("the card of the one before opens in the middle of a slow scan, and takes nothing of it", async ({ page }) => {
  const sent: string[] = [];
  let answer = () => {};
  page.on("request", (r) => { if (r.url().endsWith("/v1/desk/scan")) sent.push((r.postDataJSON() as { text: string }).text); });
  await open(page);
  // Cut after each letter, once with the rest at the speed of a scanner and once with a rest between every two letters.
  for (const delay of [0, 120]) for (const cut of [1, 5, 7, 8]) {
    sent.length = 0;
    const held = new Promise<void>((go) => { answer = go; });
    await page.route("**/v1/desk/scan", async (route) => { await held; await route.fallback(); }, { times: 1 });
    await scan(page, "10000001");
    await page.keyboard.type("10000002".slice(0, cut), { delay: 60 });
    answer();
    // The answer is there once it is heard. The card may have taken the focus by itself.
    await expect.poll(() => page.evaluate(() => window.heard), `cut after ${cut}`).toEqual(YES);
    await page.evaluate(() => { (document.activeElement as HTMLElement).blur(); window.heard = []; });
    await page.keyboard.type("10000002".slice(cut), { delay });
    await page.keyboard.press("Enter");
    await scan(page, "10000004");
    await expect(page.getByRole("article", { name: someone(4).name })).toBeVisible();
    expect(sent, `cut after ${cut}, ${delay} ms between the rest`).toEqual(["10000001", "10000002", "10000004"]);
    await expect(search(page)).toHaveValue("");
    await page.keyboard.press("Escape");
    await expect.poll(() => heard(page)).toEqual([]);
  }
  // The number of a card that is nobody's stands in the search. The next card does not go on behind it.
  sent.length = 0;
  await scan(page, "20000002");
  await expect(search(page)).toHaveValue("20000002");
  await search(page).focus();
  await page.keyboard.type("10000004", { delay: 60 });
  await page.keyboard.press("Enter");
  await expect.poll(() => sent).toEqual(["20000002", "10000004"]);
});

test("the sound is switched off on this computer, and stays off", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const sound = page.getByRole("button", { name: "Sound", exact: true });
  await expect(sound).toHaveAttribute("aria-pressed", "true");
  await sound.click();
  await scan(page, "10000001");
  await expect(said(page)).toHaveText("Let in");
  expect(await heard(page)).toEqual([]);
  await page.reload();
  await expect(sound).toHaveAttribute("aria-pressed", "false");
  await sound.click();
  await expect.poll(() => heard(page)).toEqual(YES);
  // A phone has no room for it in the bar.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(sound).toHaveCount(0);
  await page.getByRole("button", { name: "More" }).first().click();
  await page.getByRole("menuitem", { name: "Sound off" }).click();
  await scan(page, "10000001");
  await expect(said(page)).toHaveText("Let in");
  expect(await heard(page)).toEqual([]);
});

test("the way out of the desk is the first thing in its bar, with somebody there and on a phone", async ({ page }) => {
  for (const [role, place, path] of [["administrator", "Overview", "/"], ["regional-manager", "Overview", "/"], ["front-desk", "Members", "/members"]] as const) {
    for (const [width, height] of [[1440, 900], [390, 844]] as const) {
      await page.setViewportSize({ width, height });
      await open(page, role);
      const out = page.locator(".desk-bar").getByRole("link", { name: place, exact: true });
      await scan(page, "10000001");
      await expect(page.getByRole("article", { name: someone(1).name })).toBeVisible();
      expect((await out.boundingBox())!.x, `${role} at ${width}`).toBeLessThanOrEqual(20);
      if (width === 390) await page.locator(".desk-now").evaluate((e) => e.scrollIntoView({ block: "end" }));
      await expect(out).toBeInViewport();
      await out.click();
      await expect(page).toHaveURL(new RegExp(`${path === "/" ? "\\d/" : path}(\\?.*)?$`));
    }
  }
  // Something is in the basket. It is asked about, here and at each other way to another page.
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "administrator");
  await page.getByRole("complementary", { name: "Sell" }).getByRole("button", { name: /^Water/ }).click();
  const ask = page.getByRole("dialog", { name: "Leave this sale?" });
  await page.getByRole("button", { name: "More" }).first().click();
  await page.getByRole("menuitem", { name: "Sales" }).click();
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "Keep selling" }).click();
  await expect(page).toHaveURL(/\/desk$/);
  await page.locator(".desk-out").click();
  await ask.getByRole("button", { name: "Leave the sale" }).click();
  await expect(page).toHaveURL(/\d\/$/);
});
