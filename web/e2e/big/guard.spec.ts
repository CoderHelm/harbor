import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer } from "./world";

const said = "This page could not be shown.", saidOfPart = "This could not be shown.";
const again = (page: Page) => page.getByRole("button", { name: "Load again" });
const menu = (page: Page) => page.getByRole("navigation", { name: "Menu" });
const owing = "/owed?own=1&search=mateo+abara+north+shore";

// An answer that is still on its way when the page closes is no fault of the next test.
test.afterEach(({ page }) => page.unrouteAll({ behavior: "ignoreErrors" }));

/** Answers one address with something no page expects, until it is told to stop. */
async function broken(page: Page, path: string, wrong: (right: never) => unknown) {
  const now = { broken: true };
  await page.route(path, (route) => {
    const right = answer("GET", route.request().url(), null, "administrator").body;
    return route.fulfill({ json: now.broken ? wrong(right as never) : right });
  });
  return now;
}

/** How often the pages were loaded from the server. */
function loads(page: Page) {
  const seen = { n: 0 };
  page.on("request", (r) => { if (r.isNavigationRequest() && r.frame() === page.mainFrame()) seen.n++; });
  return seen;
}

/** Pages of one release, with answers that come from `now.answers`. */
async function releases(page: Page, pages: string) {
  const now = { pages, answers: pages };
  await page.route((url) => !url.pathname.startsWith("/v1/") && !url.pathname.includes("."), async (route) => {
    const got = await route.fetch();
    await route.fulfill({ response: got, body: (await got.text()).replace("<html ", `<html data-version="${now.pages}" `) });
  });
  await page.route((url) => url.pathname.startsWith("/v1/"), async (route) => {
    const r = route.request(), one = answer(r.method(), r.url(), r.postData(), "administrator");
    await route.fulfill({ status: one.status, headers: { "x-harbor-version": now.answers }, json: one.body });
  });
  return now;
}

for (const colorScheme of ["light", "dark"] as const) test(`a page that cannot be drawn leaves the menu, and goes with the next page, ${colorScheme}`, async ({ page }) => {
  await page.emulateMedia({ colorScheme });
  await world(page, { role: "administrator" });
  const data = await broken(page, "**/v1/staff/page?*", (right: object) => ({ ...right, rows: [{ id: "one" }] })), count = loads(page);
  await page.goto("/settings/staff");
  await expect(page.getByRole("heading", { level: 1, name: said })).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/page-broken-${width}-${colorScheme}.png` });
    expect(await problems(page)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  // Loading again does not help here, so the message stays, and nothing goes round and round.
  await again(page).click();
  await expect.poll(() => count.n).toBe(2);
  await expect(page.getByRole("heading", { level: 1, name: said })).toBeVisible();
  await page.waitForTimeout(1000);
  expect(count.n).toBe(2);

  await page.getByRole("button", { name: /Search members and pages/ }).click();
  await expect(page.getByRole("dialog", { name: "Search" })).toBeVisible();
  await page.keyboard.press("Escape");
  await menu(page).getByRole("link", { name: "Clubs" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Clubs" })).toBeVisible();
  await expect(page.getByText(said)).toHaveCount(0);
  data.broken = false;
  await menu(page).getByRole("link", { name: "Staff", exact: true }).click();
  await expect(page.locator(".row .lead a").first()).toBeVisible();
  expect(count.n).toBe(2);
});

test("a panel that cannot be drawn leaves its list", async ({ page }) => {
  await world(page, { role: "administrator" });
  const data = await broken(page, "**/v1/billing/accounts?*", () => [null]);
  await page.goto(owing);
  await page.locator(".row .lead a").first().click();
  const panel = page.locator("aside.panel");
  await expect(panel).toContainText(saidOfPart);
  await expect(page.getByRole("heading", { level: 1, name: "Unpaid" })).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/panel-broken-${width}.png` });
    expect(await problems(page)).toEqual([]);
  }
  data.broken = false;
  await again(page).click();
  await expect(panel).not.toContainText(saidOfPart);
  await expect(panel.getByRole("button", { name: "Take payment" })).toBeVisible();
});

test("the sign in page is never left empty", async ({ page }) => {
  await page.route("**/v1/**", (route) => route.fulfill({ status: 401, json: {} }));
  await page.route("**/v1/session/options", (route) => route.fulfill({ json: { links: false, ways: [null] } }));
  await page.goto("/sign-in");
  await expect(page.getByRole("heading", { level: 1, name: said })).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/sign-in-broken-${width}.png` });
    expect(await problems(page)).toEqual([]);
  }
});

test("after an update the pages are loaded anew with the next page, once", async ({ page }) => {
  await world(page, { role: "administrator" });
  const now = await releases(page, "v1"), count = loads(page);
  await page.goto("/settings/clubs");
  await expect(page.getByRole("heading", { level: 1, name: "Clubs" })).toBeVisible();
  await menu(page).getByRole("link", { name: "Staff", exact: true }).click();
  await expect(page.locator(".row .lead a").first()).toBeVisible();
  expect(count.n).toBe(1);

  now.answers = "v2";
  // A view is not another page.
  await page.getByRole("link", { name: "No role yet" }).click();
  await expect(page.locator('[aria-rowindex="2"]')).toContainText("No role yet");
  await page.waitForTimeout(500);
  expect(count.n).toBe(1);
  await menu(page).getByRole("link", { name: "Clubs" }).click();
  await expect.poll(() => count.n).toBe(2);
  await expect(page.getByRole("heading", { level: 1, name: "Clubs" })).toBeVisible();
  // The pages are still the old ones here, as when two releases answer side by side.
  for (const name of ["Staff", "Clubs"]) await menu(page).getByRole("link", { name, exact: true }).click();
  await page.waitForTimeout(700);
  expect(count.n).toBe(2);
});

test("an update waits for what is not saved", async ({ page }) => {
  await world(page, { role: "administrator" });
  const now = await releases(page, "v1"), count = loads(page);
  await page.goto("/settings/staff");
  await expect(page.locator(".row .lead a").first()).toBeVisible();
  // It stays on the page while other pages are opened, like every field in the frame.
  const field = page.getByRole("searchbox", { name: "Find a setting" });
  await field.pressSequentially("clu");
  now.answers = "v2";
  await menu(page).getByRole("link", { name: "Clubs" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Clubs" })).toBeVisible();
  await page.waitForTimeout(700);
  expect(count.n).toBe(1);
  await expect(field).toHaveValue("clu");
});

test("an update never takes what is typed in a form", async ({ page }) => {
  await world(page, { role: "administrator" });
  const now = await releases(page, "v1"), count = loads(page);
  now.answers = "v2";
  await page.goto(owing);
  await page.locator(".row .lead a").first().click();
  await page.locator("aside.panel").getByRole("button", { name: "Take payment" }).click();
  const amount = page.getByLabel("Amount");
  await amount.fill("12.00");
  await page.waitForTimeout(700);
  // Another view of the same page, as the back button opens one.
  await page.evaluate(() => { history.pushState({}, "", `${location.pathname}${location.search}&at=1`); window.dispatchEvent(new PopStateEvent("popstate")); });
  await page.waitForTimeout(700);
  expect(count.n).toBe(1);
  await expect(amount).toHaveValue("12.00");
});

test("an update waits for a charge that is on its way", async ({ page }) => {
  await world(page, { role: "administrator" });
  const now = await releases(page, "v1"), count = loads(page);
  let sent = 0, answered = () => {};
  const held = new Promise<void>((done) => { answered = done; });
  await page.route("**/v1/payments", async (route) => {
    sent++;
    await held;
    await route.fulfill({ status: 422, headers: { "x-harbor-version": "v2" }, json: { type: "invalid", detail: "The bank said no." } }).catch(() => {});
  });
  await page.goto(owing);
  await page.locator(".row .lead a").first().click();
  await page.locator("aside.panel").getByRole("button", { name: "Take payment" }).click();
  await page.getByRole("dialog").getByRole("button", { name: /^(Charge|Record) / }).click();
  await expect.poll(() => sent).toBe(1);
  now.answers = "v2";
  await page.keyboard.press("Escape");
  await page.evaluate(() => { history.pushState({}, "", "/members"); window.dispatchEvent(new PopStateEvent("popstate")); });
  await expect(page.getByRole("heading", { level: 1, name: "Members" })).toBeVisible();
  await expect(page.locator(".row .lead a").first()).toBeVisible();
  await page.waitForTimeout(700);
  expect(count.n).toBe(1);
  answered();
  await page.waitForTimeout(300);
  await menu(page).getByRole("link", { name: "Settings" }).click();
  await expect.poll(() => count.n).toBe(2);
  expect(sent).toBe(1);
});
