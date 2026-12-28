import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";

declare global { interface Window { heard: number[] } }
const its = { machine_id: "m1", name: "Tablet at the entrance", club: "Tidewater Foundry", time_zone: "America/New_York", key: "example-machine-key", card_lengths: [8] };
const cards: Record<string, { answer: string; first_name: string | null }> = { "10000001": { answer: "yes", first_name: "June" }, "10000002": { answer: "no", first_name: "Tom" }, "20000001": { answer: "again", first_name: null } };

/** A browser nobody is signed in with. Every request to Harbor is kept, so that the page is seen to ask for nothing else. */
async function open(page: Page, paired: boolean) {
  await page.addInitScript(({ its, paired }) => {
    window.heard = [];
    const play = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (at) { window.heard.push(Math.round(this.frequency.value)); play.call(this, at); };
    if (paired) localStorage.setItem("harbor-entrance", JSON.stringify({ ...its, camera: false }));
    Object.defineProperty(navigator, "wakeLock", { configurable: true, value: { request: async () => ({ release: async () => undefined }) } });
  }, { its, paired });
  const asked: string[] = [], state = { off: false, crowded: false };
  await page.route("**/v1/**", async (route) => {
    const r = route.request(), path = new URL(r.url()).pathname, problem = (type: string, detail: string) => route.fulfill({ status: 401, contentType: "application/problem+json", body: JSON.stringify({ type, status: 401, detail }) });
    asked.push(`${r.method()} ${path}`);
    if (path === "/v1/machine/screen/pair") return r.headers()["x-harbor-pair"] === "ABCD-EFGH-JKLM" ? route.fulfill({ json: its }) : problem("code_used", "This code has already been used or has expired. Create a new one in Harbor.");
    const known = path === "/v1/machine/screen" || path === "/v1/machine/screen/scan";
    if (!known || state.off || r.headers()["x-harbor-machine"] !== its.key) return problem("switched_off", "Harbor does not know this machine, or it was switched off. Pair it again.");
    if (path === "/v1/machine/screen") return route.fulfill({ json: { card_lengths: [8] } });
    if (state.crowded) return route.fulfill({ status: 429, contentType: "application/problem+json", body: JSON.stringify({ type: "too_many", status: 429, detail: "Too many requests." }) });
    return route.fulfill({ json: cards[(r.postDataJSON() as { text: string }).text] });
  });
  await page.goto("/screen");
  return { asked, state };
}
const scan = async (page: Page, number: string) => { await page.keyboard.type(number); await page.keyboard.press("Enter"); };
const word = (page: Page) => page.locator(".scan-says strong");

test("a screen is paired with a code, shows each answer, and leads nowhere else", async ({ page }) => {
  const { asked } = await open(page, false);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Pair this screen");
  for (const [width, height, colorScheme] of [[1440, 900, "light"], [1024, 768, "light"], [390, 844, "light"], [1440, 900, "dark"], [390, 844, "dark"]] as const) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme });
    expect(await problems(page)).toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/entrance-pair-${width}-${colorScheme}.png` });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByLabel("Code").fill("WXYZ-2345-6789");
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Create a new one in Harbor");
  await page.getByLabel("Code").fill("ABCD-EFGH-JKLM");
  await page.getByRole("button", { name: "Pair", exact: true }).click();
  await expect(word(page)).toHaveText("Scan your card or phone");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tidewater Foundry");
  await page.screenshot({ path: "shots/entrance-waiting-1440.png" });

  for (const [number, text, name, notes] of [["10000001", "Come in", "June", [880, 1318]], ["10000002", "Please see the front desk", "Tom", [233, 233, 233]], ["20000001", "Scan again", "", [150]]] as const) {
    await page.evaluate(() => { window.heard = []; });
    await scan(page, number);
    await expect(word(page)).toHaveText(text);
    if (name) await expect(page.locator(".scan-says b")).toHaveText(name);
    expect(await page.evaluate(() => window.heard)).toEqual(notes);
    await page.screenshot({ path: `shots/entrance-${text.split(" ")[0]!.toLowerCase()}-1440.png` });
  }
  // Loaded again it goes on by itself. There is no way to the desk, and nothing else was ever asked.
  await page.reload();
  await expect(word(page)).toHaveText("Scan your card or phone");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/\/screen$/);
  await expect(page.getByRole("link")).toHaveCount(0);
  expect([...new Set(asked)].sort()).toEqual(["GET /v1/machine/screen", "POST /v1/machine/screen/pair", "POST /v1/machine/screen/scan"]);
});

test("a screen that was switched off lets nobody in and asks for a new code", async ({ page }) => {
  const { state } = await open(page, true);
  await scan(page, "10000001");
  await expect(word(page)).toHaveText("Come in");
  state.off = true;
  await scan(page, "10000001");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Pair this screen");
  await expect(page.getByRole("alert")).toHaveText("This screen was switched off in Harbor. It needs a new code.");
  expect(await page.evaluate(() => localStorage.getItem("harbor-entrance"))).toBeNull();
});

test("a screen that was switched off says so within a minute without a scan", async ({ page }) => {
  await page.clock.install();
  const { state } = await open(page, true);
  await expect(word(page)).toHaveText("Scan your card or phone");
  state.off = true;
  await page.clock.runFor(60_000);
  await expect(page.getByRole("alert")).toHaveText("This screen was switched off in Harbor. It needs a new code.");
});

test("a lost connection does not make a screen forget its key, and too many scans are no yes", async ({ page }) => {
  await page.clock.install();
  const { state } = await open(page, true);
  await expect(word(page)).toHaveText("Scan your card or phone");
  state.crowded = true;
  await scan(page, "10000001");
  await expect(word(page)).toHaveText("Scan again");
  await page.route("**/v1/**", (r) => r.abort());
  await page.clock.runFor(120_000);
  await expect(word(page)).toHaveText("Scan your card or phone");
  await scan(page, "10000001");
  await expect(word(page)).toHaveText("No answer");
});

test("a screen is given up only after a second question", async ({ page }) => {
  await open(page, true);
  await page.getByRole("button", { name: "Change" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tablet at the entrance");
  await page.getByRole("button", { name: "Stop using this screen" }).click();
  await expect(page.getByRole("alert")).toContainText("needs a new code");
  await page.screenshot({ path: "shots/entrance-change-1440.png" });
  await page.getByRole("button", { name: "Keep it" }).click();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(word(page)).toHaveText("Scan your card or phone");
  await page.getByRole("button", { name: "Change" }).click();
  await page.getByRole("button", { name: "Stop using this screen" }).click();
  await page.getByRole("button", { name: "Stop using it" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Pair this screen");
});

test("whoever manages the doors gets the address and the code of a new screen", async ({ page }) => {
  await world(page, { role: "administrator", at: "club-0-3" });
  await page.route("**/v1/access/points?*", (r) => r.fulfill({ json: [{ id: "point-1", club_id: "club-0-3", name: "Front desk", kind: "desk", state: "ok", version: 1 }] }));
  const screen = { id: "m1", club_id: "club-0-3", club: "Tidewater Foundry", point_id: "point-1", point: "Front desk", name: "Tablet at the entrance", kind: "screen", kind_name: "Screen at the entrance", program_version: null, platform: null, devices: [], paired_at: "2026-12-01T12:00:00Z", last_seen_at: "2026-12-01T12:00:00Z", state: "quiet", switched_off_at: null, switched_off_why: null, pair_until: null };
  let sent: unknown;
  await page.route("**/v1/access/machines*", (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: [screen] });
    sent = r.request().postDataJSON();
    return r.fulfill({ status: 201, json: { machine_id: "m2", code: "ABCD-EFGH-JKLM", expires_at: "2030-01-01T00:00:00Z" } });
  });
  await page.goto("/access/machines");
  await expect(page.getByText("No connection", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Add a machine" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Side entrance");
  await dialog.getByLabel("Kind").selectOption("Screen at the entrance");
  await dialog.getByRole("button", { name: "Add machine" }).click();
  await expect(dialog.getByRole("heading", { name: "Pair the screen" })).toBeVisible();
  await expect(dialog).toContainText("ABCD-EFGH-JKLM");
  await expect(dialog).toContainText(/\/screen/);
  expect(sent).toEqual({ point_id: "point-1", name: "Side entrance", kind: "screen" });
  await page.screenshot({ path: "shots/entrance-code-1440.png" });
});
