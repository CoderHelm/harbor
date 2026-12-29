import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";

// What is planned for memberships, and new prices for everyone on a plan. The answers are invented.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const row = (page: Page, n: number) => page.locator(`[aria-rowindex="${n + 1}"]`);
const panel = (page: Page) => page.locator("#beside .panel");
const heads = (page: Page) => page.getByRole("columnheader").allTextContents();

test("scheduled changes stand in one line each, are filtered, and one is undone from its menu or its panel", async ({ page }) => {
  await world(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  const undone: string[] = [], asked: string[] = [];
  page.on("request", (r) => { if (r.url().includes("/membership-changes/page")) asked.push(decodeURIComponent(r.url())); });
  await page.route("**/v1/membership-changes/*/undo", (r) => { if (r.request().method() === "GET") return r.fallback(); undone.push(`${r.request().url().split("/").at(-2)} ${r.request().headers()["if-match"]}`); return r.fulfill({ json: {} }); });
  await page.goto("/coming");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  expect(await heads(page)).toEqual(expect.arrayContaining(["Member", "Club", "Change", "Details", "On", "By", "Reason"]));
  expect((await row(page, 1).boundingBox())!.height).toBe(36);
  await expect(page.locator(".row small")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Undo this change" })).toHaveCount(0);

  await expect(page.getByRole("navigation", { name: "Views" }).getByRole("link")).toHaveText(["All", "Leaving", "Freezes", "Plan changes"]);
  await page.getByRole("link", { name: "Leaving" }).click();
  await expect(row(page, 1)).toContainText(/Leaving( early)?/);
  const one = page.locator(".row").first(), id = (await one.getAttribute("data-row"))!, before = asked.length;
  await one.getByRole("button", { name: /^More for / }).click();
  await expect(page.getByRole("menuitem", { name: "Open the member" })).toBeFocused();
  expect(await problems(page)).toEqual([]);
  await page.getByRole("menuitem", { name: "Undo this change" }).click();
  // Somebody who was leaving stays and pays, so that is said first.
  const sure = page.getByRole("dialog");
  await expect(sure).toContainText("They stay, and the next bill comes on Jan 1, 2027: $129.00.");
  expect(await problems(page)).toEqual([]);
  expect(undone).toEqual([]);
  await sure.getByRole("button", { name: "Undo this change" }).click();
  await expect(page.getByText(/^Leaving.* will not happen\./)).toBeVisible();
  // The list is read again.
  await expect.poll(() => asked.length).toBeGreaterThan(before);

  await one.locator(".lead a").click();
  await expect(panel(page)).toContainText("Reason");
  expect(await problems(page)).toEqual([]);
  await panel(page).getByRole("button", { name: "Undo this change" }).click();
  await sure.getByRole("button", { name: "Undo this change" }).click();
  await expect(panel(page)).toHaveCount(0);
  expect(undone).toEqual([`${id} "4"`, `${id} "4"`]);

  // The club a member leaves has a column of its own, and the panel says it whole.
  await page.goto("/coming?own=1&where=kind:any:transfer_club");
  await expect(row(page, 1).locator('[data-col="text"]')).toHaveText(/^To .+ at \$109\.00$/);
  await expect(row(page, 1).locator('[data-col="kind"]')).toHaveText("Club move");
  expect(await page.locator('.row [data-col="text"]').evaluateAll((all) => all.filter((e) => e.scrollWidth > e.clientWidth).length)).toBe(0);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toContainText(/From .+ to .+ at \$109\.00/);

  await page.goto("/coming?own=1&where=on:from:2027-01-10&where=on:to:2027-01-10&where=kind:any:freeze");
  await expect(row(page, 1)).toContainText("Freeze");
  await expect(row(page, 1)).toContainText("Jan 10, 2027");
  await page.goto("/coming?own=1&where=state:any:passed_over");
  await expect(row(page, 1)).toContainText("Will not happen");
  await page.goto("/coming?own=1&where=person_id:any:nobody");
  await expect(page.getByText("No changes match")).toBeVisible();

  // A freeze is undone at once.
  await page.goto("/coming?view=freezes");
  await row(page, 1).getByRole("button", { name: /^More for / }).click();
  await page.getByRole("menuitem", { name: "Undo this change" }).click();
  await expect(page.getByText(/ will not happen\./)).toBeVisible();
  expect(undone).toHaveLength(3);
});

test("whoever may not undo a change is not offered it", async ({ page }) => {
  await world(page);
  await page.route("**/v1/session", async (r) => r.fulfill({ json: { id: "s", kind: "staff", name: "Ola Fenn", email: "ola@example.com", permissions: { "billing.read": null, "memberships.read": null, "people.read": null }, coach: false, emergency: false, waiting_roles: [], notices: [] } }));
  await page.goto("/coming");
  await row(page, 1).getByRole("button", { name: /^More for / }).click();
  await expect(page.getByRole("menuitem")).toHaveText(["Open the member"]);
});

test("price changes stand in the same table, and one opens its page", async ({ page }) => {
  await world(page);
  await page.goto("/price-increases");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  expect(await heads(page)).toEqual(expect.arrayContaining(["Product", "Club", "Increase", "From", "Status", "Members"]));
  expect((await row(page, 1).boundingBox())!.height).toBe(36);
  await expect(row(page, 1)).toContainText("Not decided");
  expect(await problems(page)).toEqual([]);
  await page.getByRole("link", { name: "In effect" }).click();
  await expect(row(page, 1)).toContainText("In effect");
  await expect(page.getByRole("button", { name: "New price increase" })).toBeVisible();
  await row(page, 1).locator(".lead a").click();
  await expect(page).toHaveURL(/\/price-increases\/rise-\d+$/);
});

for (const at of ["/coming", "/price-increases"]) test(`${at} fits a phone`, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page);
  await page.goto(at);
  await expect(page.locator(".phone-rows .row .lead a").first()).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  expect(await problems(page)).toEqual([]);
});
