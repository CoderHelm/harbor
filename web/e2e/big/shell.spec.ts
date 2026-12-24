import AxeBuilder from "@axe-core/playwright";
import { expect as soon, type Page, test } from "@playwright/test";
import { world } from "./open";

// The frame and the class form with an organization of 250 clubs. The answers are invented, so only the pages are tried here.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const heading = (page: Page) => page.getByRole("heading", { level: 1 });

async function chooseCoach(page: Page) {
  await page.getByRole("button", { name: "Add a class" }).first().click();
  const form = page.locator("dialog");
  await form.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("ride 45");
  await expect(page.locator(".finder [role=option]")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await form.getByLabel("Coach", { exact: true }).click();
  return form;
}

test("a coach is found by typing, and one who is not qualified needs a reason", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.goto("/schedule");
  const form = await chooseCoach(page), found = page.locator(".finder [role=option]");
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

test("the menu and the page are there before the server says who this is", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.goto("/schedule");
  await expect(heading(page)).toBeVisible();
  await page.route("**/v1/session", () => undefined);
  await page.reload();
  await expect(heading(page)).toBeVisible();
  await page.unroute("**/v1/session");
  await page.route("**/v1/session", (r) => r.fulfill({ status: 401, contentType: "application/json", body: JSON.stringify({ error: { code: "signed_out", message: "Sign in again." } }) }));
  await page.reload();
  await expect(page).toHaveURL(/sign-in/);
  expect(await page.evaluate(() => localStorage.getItem("harbor-session"))).toBeNull();
});

test("the menu starts folded on a tablet, and stays as somebody leaves it", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("/schedule");
  await page.getByRole("button", { name: "Unfold the menu" }).click();
  await page.reload();
  await expect(page.getByRole("button", { name: "Fold the menu" })).toBeVisible();
  await page.getByRole("button", { name: "Fold the menu" }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.reload();
  await expect(page.getByRole("button", { name: "Unfold the menu" })).toBeVisible();
  // On a phone the menu is behind a button, and never folded.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Menu", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Room bookings" })).toBeVisible();
});

test("signing out leaves nothing about the person behind", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.goto("/schedule");
  await expect(heading(page)).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem("harbor-session"))).toContain('"email":""');
  await page.getByRole("button", { name: /^Account of/ }).click();
  await page.route("**/v1/session", (r) => { const out = r.request().method() === "DELETE"; return r.fulfill({ status: out ? 200 : 401, contentType: "application/json", body: JSON.stringify(out ? {} : { error: { code: "signed_out", message: "Sign in again." } }) }); });
  await page.getByText("Sign out", { exact: true }).click();
  await expect(page).toHaveURL(/sign-in/);
  expect(await page.evaluate(() => localStorage.getItem("harbor-session"))).toBeNull();
});

for (const look of ["light", "dark"] as const) for (const width of [390, 1440]) test(`the coach picker can be read by everybody, ${look}, ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await page.emulateMedia({ colorScheme: look });
  await world(page, { at: "club-0-3" });
  await page.goto("/schedule");
  await expect(page.getByRole("button", { name: "Search members, invoices, products" })).toBeVisible();
  await chooseCoach(page);
  await expect(page.locator(".finder [role=option]").first()).toBeVisible();
  await page.waitForTimeout(300);
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(", ")}`)).toEqual([]);
});
