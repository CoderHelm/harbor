import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { answer } from "./world";
import { world } from "./open";

// Every payment in one table. The answers are invented.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const row = (page: Page, n: number) => page.locator(`[aria-rowindex="${n + 1}"]`);
const panel = (page: Page) => page.locator("#beside .panel");
const heads = async (page: Page) => (await page.getByRole("columnheader").allTextContents()).map((t) => t.trim());
const shown = (page: Page) => expect(row(page, 1).locator(".lead a")).toBeVisible();

test("payments stand in one line each, the newest first, under the five views", async ({ page }) => {
  await world(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  const asked: URLSearchParams[] = [];
  page.on("request", (r) => { if (r.url().includes("/payments/page")) asked.push(new URL(r.url()).searchParams); });
  await page.goto("/payments");
  await shown(page);
  expect(await heads(page)).toEqual(["Payer", "Club", "Date", "Paid with", "Reference", "Status", "What happened", "Amount"]);
  // Only the day can be sorted by, and it says so.
  await expect(page.getByRole("columnheader").getByRole("button")).toHaveCount(1);
  await expect(page.getByRole("columnheader", { name: "Date" })).toHaveAttribute("aria-sort", "descending");
  expect((await row(page, 1).boundingBox())!.height).toBe(36);
  await expect(page.locator(".row small")).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Views" }).getByRole("link")).toHaveText(["All", "Paid", "Declined", "Without an answer", "To look at"]);
  expect(await problems(page)).toEqual([]);

  for (const [view, status, says] of [["Paid", "paid", /Paid/], ["Declined", "declined", /Declined/], ["Without an answer", "open", /Being charged|On its way|No answer yet/], ["To look at", "look", /Taken back|Card reader lost it|Paid twice/]] as const) {
    await page.getByRole("link", { name: view, exact: true }).click();
    await expect.poll(() => asked.at(-1)!.getAll("where")).toEqual([`status:any:${status}`]);
    for (const n of [1, 5]) await expect(row(page, n)).toContainText(says);
    // Nothing is cut off, and what came back is not called paid.
    if (status === "look") await expect.poll(() => page.locator('.row [data-col="why"] span, .row [data-col="status"] span').evaluateAll((all) => all.filter((e) => e.parentElement!.scrollWidth > e.parentElement!.clientWidth).length)).toBe(0);
    if (status !== "paid") await expect(page.locator(".row").filter({ hasText: /\bPaid\b/ })).toHaveCount(0);
  }
  expect(await problems(page)).toEqual([]);
});

test("payments are filtered by name, without the words of the search", async ({ page }) => {
  await world(page);
  await page.goto("/payments");
  await shown(page);
  await page.getByRole("button", { name: "Filter" }).click();
  await expect(page.locator(".fields button")).toHaveText(["Status", "Club", "Paid with", "Date", "Amount, in USD"]);
  expect(await problems(page)).toEqual([]);
  await page.goto("/payments?own=1&where=how:any:check&where=on:from:2026-12-01&where=on:to:2026-12-10&where=amount:over:10000");
  await shown(page);
  await expect(row(page, 1)).toContainText("Check");
  await expect(row(page, 1)).toContainText(/Dec \d+, 2026/);
  await page.getByRole("searchbox", { name: "Search payments" }).fill("nobody at all");
  await expect(page.getByText("No payments match")).toBeVisible();
  await page.getByRole("button", { name: "Clear search and filters" }).click();
  await shown(page);
});

test("a row opens beside the table, and the arrows walk on", async ({ page }) => {
  await world(page);
  await page.goto("/payments?view=look");
  await shown(page);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toContainText((await row(page, 1).locator(".lead a").textContent())!);
  await expect(panel(page)).toContainText("Came from");
  expect(await problems(page)).toEqual([]);
  await page.locator("[role=grid]").focus();
  for (const n of [2, 3]) {
    await page.keyboard.press("ArrowDown");
    await expect(panel(page)).toContainText((await row(page, n).locator(".lead a").textContent())!);
  }
  await expect(page.locator("[role=grid]")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel(page)).toHaveCount(0);
});

test("money that came twice says so, and is given back or kept as credit", async ({ page }) => {
  await world(page);
  await page.goto("/payments?view=look");
  await shown(page);
  const twice = page.locator(".row").filter({ hasText: "Paid twice" }).first();
  await expect(twice.locator('[data-col="status"]')).toHaveText("Paid");
  await twice.locator(".lead a").click();
  await expect(panel(page).getByRole("button", { name: "Give it back" })).toBeVisible();
  await expect(panel(page).getByRole("button", { name: "Looked at" })).toHaveCount(0);
  await panel(page).getByRole("button", { name: "Keep it as credit" }).click();
  const dialog = page.getByRole("dialog"), keep = dialog.getByRole("button", { name: "Keep as credit" });
  await expect(keep).toBeDisabled();
  const detail = "The card or bank account is being charged for this bill right now, so nothing was changed. Try again in a minute.";
  await page.route("**/v1/payments/*/keep-credit", (route) => route.fulfill({ status: 409, contentType: "application/problem+json", body: JSON.stringify({ type: "being_asked", status: 409, detail }) }));
  await dialog.getByLabel("Reason").fill("They want it for next month");
  await keep.click();
  await expect(dialog.getByText(detail)).toBeVisible();
  await expect(keep).toBeEnabled();
  expect(await problems(page)).toEqual([]);
});

test("a link opens a payment that is not among the first, and a refund is asked for once", async ({ page }) => {
  await world(page);
  let far = 0;
  for (let i = 90_000; !far; i++) {
    const said = answer("GET", `/v1/payments/pay-${i}`, null);
    if (said.status === 200 && (said.body as { state: string; refunded_minor: number }).state === "paid" && !(said.body as { refunded_minor: number }).refunded_minor) far = i;
  }
  await page.goto(`/payments?open=pay-${far}&refund=500`);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: /^Refund / })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(panel(page)).toContainText("Came from");
  await panel(page).getByRole("button", { name: "Close" }).click();
  await expect(panel(page)).toHaveCount(0);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toContainText("Came from");
  await expect(dialog).toHaveCount(0);
});

test("the addresses of before lead to the same views", async ({ page }) => {
  await world(page);
  await page.goto("/payments?state=look");
  await expect(page).toHaveURL(/\/payments\?view=look$/);
  await expect(page.getByRole("link", { name: "To look at", exact: true })).toHaveAttribute("aria-current", "page");
});

test("whoever has one club does not read its name in every row", async ({ page }) => {
  await world(page);
  await page.route("**/v1/clubs", async (r) => { const all = answer("GET", r.request().url(), null).body as unknown[]; await r.fulfill({ json: all.slice(3, 4) }); });
  await page.goto("/payments");
  await shown(page);
  expect(await heads(page)).not.toContain("Club");
});

test("payments fit a phone", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page);
  for (const [at, says] of [["/payments", /Paid/], ["/payments?view=look", /Taken back(Reported as fraud|Account closed)/], ["/payments?view=declined", /Not enough money/]] as const) {
    await page.goto(at);
    await expect(page.locator(".phone-rows .row .below").filter({ hasText: says }).first()).toBeVisible();
    // The day is never cut off.
    expect(await page.locator(".below > span:has(.whole)").evaluateAll((all) => all.filter((e) => e.scrollWidth > e.clientWidth).length)).toBe(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
    expect(await problems(page)).toEqual([]);
  }
});

test("the rows do not wait for the marks", async ({ page }) => {
  await world(page);
  let asked = 0, held = true, answered: () => void = () => undefined;
  const released = new Promise<void>((go) => { answered = () => { held = false; go(); }; });
  await page.route("**/v1/payments/marks?**", async (r) => { asked++; if (held) await released; await r.fallback(); });
  await page.goto("/payments?view=paid");
  await shown(page);
  // Far down only the marks say where a row lies. Until they come, the rows that are there stay.
  await page.getByRole("grid").focus();
  await page.keyboard.press("End");
  await expect.poll(() => asked).toBeGreaterThan(0);
  await page.keyboard.press("Home");
  await shown(page);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toBeVisible();
  expect(held).toBe(true);
  answered();
});
