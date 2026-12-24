import AxeBuilder from "@axe-core/playwright";
import { expect as soon, type Page, test } from "@playwright/test";
import { world } from "./open";

// The app with an organization of 250 clubs and a million members. The answers are invented, so only the pages are tried here.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const grid = (page: Page) => page.getByRole("grid");
const row = (page: Page, n: number) => page.locator(`[aria-rowindex="${n + 1}"]`);
const panel = (page: Page) => page.locator("#beside .panel");

test("the keys walk through the list and the panel follows", async ({ page }) => {
  await world(page);
  await page.goto("/members");
  const names = page.locator(".row .lead a");
  await expect(names.first()).toBeVisible();
  await page.keyboard.press("/");
  await expect(page.getByRole("searchbox", { name: "Search people" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(grid(page)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Space");
  await expect(panel(page).getByRole("heading").first()).toHaveText((await names.nth(0).textContent())!);
  await page.keyboard.press("ArrowDown");
  await expect(panel(page).getByRole("heading").first()).toHaveText((await names.nth(1).textContent())!);
  await expect(grid(page)).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel(page)).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/members\/p\d+$/);
});

test("rows are chosen one by one, by a range and all that match", async ({ page }) => {
  await world(page);
  await page.goto("/owed?view=late");
  await expect(row(page, 1).locator("input")).toBeVisible();
  await row(page, 1).locator(".pick").click();
  await row(page, 5).locator(".pick").click({ modifiers: ["Shift"] });
  await expect(page.getByText("5 chosen")).toBeVisible();
  await page.getByRole("button", { name: /^Choose all/ }).click();
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Send a reminder" });
  await expect(dialog.getByText("Reminded in the last 3 days")).toBeVisible();
  await expect(dialog.getByRole("button", { name: /^Send to [\d,]+$/ })).toBeEnabled();
});

test("a million rows scroll to the last, and a letter is found", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/members");
  await expect(page.getByText("About 1,000,000 people")).toBeVisible();
  await grid(page).focus();
  await page.keyboard.press("End");
  await expect(row(page, 1_000_000).locator(".lead a")).toContainText("Ziegler");
  await page.getByRole("button", { name: "Go to" }).click();
  await page.getByRole("button", { name: "M", exact: true }).click();
  await expect(page.locator(".row.hand .lead a")).toContainText(/ M\w+/);
  expect(await page.locator(".row").count()).toBeLessThan(120);
});

test("a coach is found by typing, and one who is not qualified needs a reason", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.goto("/schedule");
  await page.getByRole("button", { name: "Add a class" }).first().click();
  const form = page.locator("dialog"), found = page.locator(".finder [role=option]");
  await form.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("ride 45");
  await expect(found).toHaveCount(1);
  await page.keyboard.press("Enter");
  await form.getByLabel("Coach", { exact: true }).click();
  await page.keyboard.type("maya lund");
  await expect(found).toHaveCount(2);
  await page.keyboard.press("Enter");
  await expect(form.getByLabel("Coach", { exact: true })).toContainText("Maya Lund");
  await expect(form.getByLabel("Reason")).toHaveCount(0);
  await form.getByLabel("Coach", { exact: true }).click();
  await page.keyboard.type("barros");
  await found.filter({ hasText: "No cycling certificate" }).first().click();
  await expect(form.getByLabel("Reason")).toBeVisible();
});

test("a signature rule is saved by hand and then published", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/signature-rules/rule-0");
  const after = page.getByLabel("Expires after");
  await expect(after).toHaveValue("12");
  await expect(page.getByRole("button", { name: "Publish" })).toHaveCount(0);
  await after.fill("24");
  await expect(page.getByText("Unsaved changes")).toBeVisible();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Unsaved changes")).toHaveCount(0);
  await page.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByRole("dialog").getByText("312 have not")).toBeVisible();
});

test("a server that cannot do things to many shows no button for it", async ({ page }) => {
  await world(page);
  await page.route("**/v1/bulk", (r) => r.fulfill({ status: 404, contentType: "application/json", body: "{}" }));
  await page.goto("/owed");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.locator(".pick")).toHaveCount(0);
});

const seen: [string, string, ((page: Page) => Promise<unknown>)?][] = [
  ["members", "/members"], ["members with a panel", "/members?own=1&search=mateo+abara+north+shore", (p) => p.locator(".row .lead a").first().click()], ["unpaid", "/owed"],
  ["products", "/plans"], ["signature rules", "/signature-rules"], ["one signature rule", "/signature-rules/rule-0"],
  ["the coach picker", "/schedule", async (p) => { await p.getByRole("button", { name: "Add a class" }).first().click(); await p.locator("dialog").getByLabel("Coach", { exact: true }).click(); await p.locator(".finder [role=option]").first().waitFor(); }],
];
for (const [name, path, go] of seen) for (const colorScheme of ["light", "dark"] as const) test(`${name} can be read by everybody, ${colorScheme}`, async ({ page }) => {
  await page.emulateMedia({ colorScheme });
  await world(page, { at: name === "the coach picker" ? "club-0-3" : undefined });
  await page.goto(path);
  await expect(page.locator(".wait, .shape")).toHaveCount(0);
  await go?.(page);
  await page.waitForTimeout(300);
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(", ")}`)).toEqual([]);
});

for (const path of ["/members", "/owed", "/plans", "/signature-rules", "/signature-rules/rule-0"]) test(`nothing moves while ${path} is on its way`, async ({ page }) => {
  await page.addInitScript(() => { const w = window as unknown as { moved: number }; w.moved = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) w.moved += (e as unknown as { value: number }).value; }).observe({ type: "layout-shift", buffered: true }); });
  await world(page, { hold: 1500 });
  await page.goto(path);
  await expect(page.locator(path.endsWith("0") ? ".picker" : ".row:not(.wait)").first()).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(1800);
  expect(await page.evaluate(() => (window as unknown as { moved: number }).moved)).toBeLessThan(0.02);
});

test("a page that was seen comes back at once", async ({ page }) => {
  await world(page, { hold: 1500 });
  await page.goto("/members");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible({ timeout: 20_000 });
  await page.locator(".side").getByRole("button", { name: "Billing" }).click();
  await page.locator(".side").getByRole("link", { name: "Unpaid" }).click();
  await expect(page.getByRole("heading", { name: "Unpaid" })).toBeVisible();
  const took = await page.evaluate(() => new Promise<number>((done) => {
    const from = performance.now(), look = () => (document.querySelector('[role="grid"][aria-label="Members"] .row:not(.wait)') ? done(performance.now() - from) : requestAnimationFrame(look));
    history.back();
    look();
  }));
  expect(took).toBeLessThan(100);
});

test("the search of the top bar has a name on a phone too", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page);
  await page.goto("/members");
  await expect(page.getByRole("button", { name: "Search members, invoices, products" })).toBeVisible();
  await expect(grid(page)).toBeVisible();
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(", ")}`)).toEqual([]);
});
