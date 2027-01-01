import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { desk, someone } from "./at-desk";
import { world } from "./open";
import { clubs } from "./world";

const plain = {
  words: {} as Record<string, string | null>, logo: null, accent: "none", background: "dark", answers: "soft", photo: true, first_name: true, amount: true, no_photo: "ask",
  photo_years_child: 1, photo_years_adult: 5, sounds: { yes: "soft", no: "soft", again: "soft" },
};
type Settings = Omit<typeof plain, "logo"> & { logo: string | null };
const club = clubs[1]!;

async function settings(page: Page, role: "administrator" | "regional-manager" = "administrator", at = `?club=${club.id}`) {
  const sent: { club_id: string | null; settings: Settings; version: number }[] = [], state = { own: false, settings: plain as Settings, refuses: false };
  await world(page, { role });
  await page.route(/\/v1\/access\/screens(\?.*)?$/, (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: { own: state.own, settings: state.settings, version: 1 } });
    const body = r.request().postDataJSON() as (typeof sent)[number];
    sent.push(body);
    if (state.refuses) return r.fulfill({ status: 422, contentType: "application/problem+json", body: JSON.stringify({ type: "invalid", status: 422, title: "Invalid", detail: "Only the welcome can hold the first name.", field: "words.see_desk" }) });
    [state.own, state.settings] = [true, body.settings];
    return r.fulfill({ json: { own: true, settings: body.settings, version: 2 } });
  });
  await page.route("**/v1/access/screens/follow", (r) => { [state.own, state.settings] = [false, plain]; return r.fulfill({ json: { own: false, settings: plain, version: 3 } }); });
  await page.goto(`/settings/check-in-screens${at}`);
  await expect(page.getByLabel("Waiting").first()).toBeVisible();
  return { sent, state };
}
const look = (page: Page) => page.getByRole("region", { name: "Preview" });

test("what a club writes is seen at once, and saved for that club only", async ({ page }) => {
  const { sent } = await settings(page), shown = look(page).locator(".scan-says");
  await page.getByLabel("Waiting").first().fill("Hold your <b>card</b> here");
  await expect(shown).toHaveText("Hold your <b>card</b> here");
  await page.getByLabel("Checked in").first().fill("Good to see you, {first name}");
  await look(page).getByRole("button", { name: "Checked in" }).click();
  await expect(shown).toHaveText("Good to see you, June");
  await expect(shown.locator(".scan-photo")).toBeVisible();
  // Between two pixels a browser cuts the edge of a disc flat.
  expect(await shown.locator("svg").evaluate((e) => getComputedStyle(e).overflow)).toBe("visible");
  await page.getByRole("checkbox", { name: "Photo, for adults" }).uncheck();
  await expect(shown.locator(".scan-photo")).toHaveCount(0);
  await page.getByRole("checkbox", { name: "Photo, for adults" }).check();
  await page.getByRole("checkbox", { name: "First name" }).uncheck();
  await expect(shown).toHaveText("Good to see you");
  await look(page).getByRole("button", { name: "Front desk", exact: true }).click();
  await look(page).getByRole("button", { name: "Not checked in yet" }).click();
  await expect(look(page)).toContainText("Payment overdue, $129.00.");
  await page.getByRole("checkbox", { name: "Amount overdue" }).uncheck();
  await expect(look(page)).not.toContainText("$129.00");
  expect(await problems(page)).toEqual([]);
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("This club has its own settings.")).toBeVisible();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ club_id: club.id, version: 1, settings: { words: { waiting: "Hold your <b>card</b> here" }, first_name: false, amount: false, photo: true } });
});

test("a manager sets the screens of their own clubs, and not those of all", async ({ page }) => {
  const { sent } = await settings(page, "regional-manager", ""), whose = page.getByLabel("Settings for");
  const theirs = (await whose.locator("option").allTextContents()).length;
  expect(theirs).toBeGreaterThan(1);
  expect(theirs).toBeLessThan(clubs.length);
  await expect(whose.getByRole("option", { name: "All clubs" })).toHaveCount(0);
  await page.getByLabel("Waiting").first().fill("Hold your card here");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("This club has its own settings.")).toBeVisible();
  expect(sent[0]!.club_id).toBe(await whose.inputValue());
});

test("a word that does not do is said at its field, and a club can follow the others again", async ({ page }) => {
  const { state } = await settings(page), field = page.getByLabel("See the front desk").first();
  state.refuses = true;
  await field.fill("Sorry, {first name}");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Only the welcome can hold the first name.").first()).toBeVisible();
  await expect(field).toHaveAttribute("aria-invalid", "true");
  state.refuses = false;
  await field.fill("Please come to the desk");
  await page.getByRole("button", { name: "Save" }).click();
  await page.getByRole("button", { name: "Use the settings for all clubs" }).click();
  expect(await problems(page)).toEqual([]);
  await page.getByRole("dialog").getByRole("button", { name: "Use them" }).click();
  await expect(page.getByText("This club has its own settings.")).toHaveCount(0);
  await expect(field).toHaveValue("");
});

/** A scan screen of a club with these settings. The card that ends in 1 is a yes, 2 a no and 3 can't be read. */
async function screen(page: Page, first: Partial<Settings>, name: string | null = someone(1).name.split(" ")[0]!, /** Until then the letters of the page do not come. */ letters?: Promise<void>) {
  const state = { settings: { ...plain, ...first } as Settings };
  await page.addInitScript(() => {
    localStorage.setItem("harbor-scan-mode", JSON.stringify({ camera: false }));
    Object.defineProperty(navigator, "wakeLock", { configurable: true, value: { request: async () => ({ release: async () => undefined }) } });
  });
  await desk(page, 3);
  await page.route("**/v1/desk/screen?*", (r) => r.fulfill({ json: { card_lengths: [8], screens: state.settings } }));
  await page.route("**/v1/desk/screen/scan", (r) => {
    const { text } = r.request().postDataJSON() as { text: string }, answer = text.endsWith("1") ? "yes" : text.endsWith("2") ? "no" : "again";
    return r.fulfill({ json: { answer, entry_id: `entry-${text}`, first_name: answer === "yes" && state.settings.first_name ? name : null, photo: null, photo_missing: false } });
  });
  await page.route("**/v1/desk/screen/entries/*", (r) => r.fulfill({ json: { let_in: false, first_name: null } }));
  if (letters) await page.route(/\.woff2/, async (route) => { await letters; await route.continue(); });
  await page.goto("/desk/scan", { waitUntil: letters ? "commit" : "load" });
  await expect(page.locator(".scan-mode.waiting")).toBeVisible();
  return state;
}
const scan = async (page: Page, number: string) => { await page.keyboard.type(number); await page.keyboard.press("Enter"); };
const word = (page: Page) => page.locator(".scan-says strong");
const still = (page: Page) => page.waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"));

test("the longest words stay on the screen, on a phone and a tablet", async ({ page }) => {
  test.setTimeout(90_000);
  for (const [i, forty] of ["W".repeat(40), "Willkommen zurück im Schwimmbad am Hafen"].entries()) {
    await screen(page, { words: { waiting: forty, welcome: `${forty.slice(0, 26)}, {first name}`, see_desk: forty, see_desk_more: "It is on the left, behind the glass doors, and somebody is there until late today", scan_again: forty } });
    for (const [width, height] of [[390, 844], [820, 1180], [1180, 820]] as const) {
      await page.setViewportSize({ width, height });
      for (const [name, card] of [["waiting"], ["yes", "10000001"], ["counter", "10000002"], ["again", "20000003"]] as const) {
        if (card) { await page.waitForTimeout(900); await scan(page, card); }
        await expect(page.locator(`.scan-mode.${name}`)).toBeVisible({ timeout: 8_000 });
        await still(page);
        const out = await page.evaluate(() => {
          const top = document.querySelector(".scan-top")!.getBoundingClientRect().bottom;
          return [...document.querySelectorAll(".scan-says :is(strong, p, svg)")].map((e) => { const words = document.createRange(); words.selectNodeContents(e); return [e.tagName, (e.matches("svg") ? e : words).getBoundingClientRect()] as const; })
            .filter(([, r]) => r.left < 0 || r.right > innerWidth + 1 || r.top < top - 1 || r.bottom > innerHeight).map(([tag, r]) => `${tag} ${Math.round(r.left)} to ${Math.round(r.right)}, ${Math.round(r.top)} to ${Math.round(r.bottom)}`);
        });
        await page.screenshot({ path: `shots/longest-${i}-${name}-${width}.png` });
        expect(out, `${name} at ${width}`).toEqual([]);
      }
      await expect(page.locator(".scan-mode.waiting")).toBeVisible({ timeout: 8_000 });
    }
  }
});

test("letters that come late still leave every word on the screen", async ({ page }) => {
  let come = () => {};
  const held = new Promise<void>((done) => { come = done; });
  await page.setViewportSize({ width: 390, height: 844 });
  await screen(page, { words: { waiting: "W".repeat(40) } }, null, held);
  const says = word(page), size = () => says.evaluate((e) => (e as HTMLElement).style.getPropertyValue("--step") + (e as HTMLElement).style.width);
  await still(page);
  const before = await size();
  come();
  await expect.poll(size).not.toBe(before);
  const right = await says.evaluate((e) => { const words = document.createRange(); words.selectNodeContents(e); return words.getBoundingClientRect().right; });
  expect(right).toBeLessThanOrEqual(391);
});

test("the name stands in the sentence in one size and is never cut in two", async ({ page }) => {
  test.setTimeout(60_000);
  for (const name of ["June", "Maximiliana-Alexandrina"]) for (const welcome of [null, "Good to see you, {first name}", "Good to see you again today, {first name}"]) {
    await screen(page, { words: { welcome } }, name);
    for (const [width, height] of [[390, 844], [820, 1180], [1180, 820], [1920, 1080]] as const) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(900);
      await scan(page, "10000001");
      await expect(word(page)).toHaveText((welcome ?? "Welcome, {first name}").replace("{first name}", name));
      await still(page);
      await page.screenshot({ path: `shots/welcome-${name.length}-${welcome?.length ?? 0}-${width}.png` });
      const [lines, pieces, same, inside] = await word(page).evaluate((e) => {
        const b = e.querySelector("b")!, s = getComputedStyle(e);
        return [Math.round(e.getBoundingClientRect().height / Number.parseFloat(s.lineHeight)), b.getClientRects().length, s.fontSize === getComputedStyle(b).fontSize, b.getBoundingClientRect().left >= 0 && b.getBoundingClientRect().right <= innerWidth] as const;
      });
      expect([lines <= 2, pieces, same, inside], `${name}, ${welcome}, at ${width}`).toEqual([true, 1, true, true]);
    }
  }
});

test("someone without a first name on file is welcomed without a comma", async ({ page }) => {
  await screen(page, {}, null);
  await scan(page, "10000001");
  await expect(word(page)).toHaveText("Welcome");
});

test("every choice of colors can be read, and a yes never looks like a no", async ({ page }) => {
  test.setTimeout(90_000);
  for (const answers of ["soft", "strong"]) for (const background of ["light", "dark"]) {
    await screen(page, { answers, background, accent: "green" });
    const grounds: string[] = [];
    for (const [name, card] of [["yes", "10000001"], ["counter", "10000002"], ["again", "20000003"]] as const) {
      await page.waitForTimeout(900);
      await scan(page, card);
      await expect(page.locator(`.scan-mode.${name}`)).toBeVisible();
      await still(page);
      const [ground, contrast] = await page.locator(".scan-mode").evaluate((e) => {
        const s = getComputedStyle(e), light = (c: string) => { const [r, g, b] = c.match(/[\d.]+/g)!.map(Number).map((v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!; };
        const [a, b] = [light(s.backgroundColor), light(getComputedStyle(e.querySelector(".scan-says strong")!).color)];
        return [s.backgroundColor, (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)] as const;
      });
      expect(contrast, `${name}, ${answers}, ${background}`).toBeGreaterThanOrEqual(7);
      grounds.push(ground);
    }
    expect(new Set(grounds).size, `${answers}, ${background}`).toBe(3);
  }
});

test("a change reaches an open screen by itself, and never in the middle of an answer", async ({ page }) => {
  await page.clock.install();
  const state = await screen(page, { words: { waiting: "Scan here" } });
  await expect(word(page)).toHaveText("Scan here");
  state.settings = { ...state.settings, words: { waiting: "<i>Hold</i> your card here", welcome: "Hello {first name}" } };
  await page.clock.runFor(5 * 60_000 - 1_500);
  await expect(word(page)).toHaveText("<i>Hold</i> your card here");
  await expect(word(page).locator("i")).toHaveCount(0);
  await scan(page, "10000001");
  await expect(word(page)).toHaveText(/^Hello/);
  const shown = await word(page).innerHTML();
  state.settings = { ...state.settings, answers: "strong", words: { welcome: "Good evening, {first name}" } };
  await page.clock.runFor(1_000);
  expect(await word(page).innerHTML()).toBe(shown);
});
