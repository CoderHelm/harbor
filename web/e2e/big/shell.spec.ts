import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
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
  await page.getByRole("button", { name: "Expand the menu" }).click();
  await page.reload();
  await expect(page.getByRole("button", { name: "Collapse the menu" })).toBeVisible();
  await page.getByRole("button", { name: "Collapse the menu" }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.reload();
  await expect(page.getByRole("button", { name: "Expand the menu" })).toBeVisible();
  // On a phone the menu is behind a button, and never folded.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Menu", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Room bookings" })).toBeVisible();
});

test("on a tablet every setting is in the menu, and nothing moves when one is loaded", async ({ page }) => {
  await world(page, { role: "administrator", at: "club-0-3" });
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.goto("/settings/clubs");
  const menu = page.getByRole("navigation", { name: "Menu" });
  await expect(menu.getByRole("link", { name: "Clubs" })).toHaveAttribute("aria-current", "page");
  const all = await menu.locator(".settings a").evaluateAll((links) => links.map((a) => a.getAttribute("href")!));
  expect(all.length).toBeGreaterThan(12);
  // The pages behind the tabs of a setting have less room next to the menu too.
  const wide = () => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  const seen = new Set(all), tabs: string[] = [];
  for (const to of all) {
    await page.goto(to);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    expect.soft(await wide(), `sideways scroll on ${to}`).toBeLessThanOrEqual(0);
    for (const tab of await page.locator("main .views a").evaluateAll((links) => links.map((a) => a.getAttribute("href")!))) if (!seen.has(tab)) { seen.add(tab); tabs.push(tab); }
    expect(await page.evaluate(() => document.documentElement.dataset.in), to).toBe("open");
    await expect(menu.locator(`.settings a[href="${to}"]`), to).toHaveAttribute("aria-current", "page");
  }
  expect(tabs.length).toBeGreaterThan(5);
  for (const to of tabs) {
    await page.goto(to);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    expect.soft(await wide(), `sideways scroll on ${to}`).toBeLessThanOrEqual(0);
  }
});

test("the settings open on something their reader can use, and are not there for whoever has none", async ({ page }) => {
  const menu = page.getByRole("navigation", { name: "Menu" });
  await world(page, { role: "finance" });
  await page.goto("/settings");
  await expect(page.getByRole("heading", { level: 1, name: "Club hours" })).toBeVisible();
  await expect(menu.getByRole("link", { name: "Images" })).toHaveCount(0);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await world(page, { role: "administrator" });
  await page.goto("/images");
  await expect(menu.getByRole("link", { name: "Images" })).toHaveAttribute("aria-current", "page");
  await expect(menu.getByRole("button", { name: "Products" })).toHaveAttribute("aria-expanded", "true");
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await world(page, { role: "front-desk" });
  await page.goto("/members");
  await expect(menu.getByRole("link", { name: "Members" })).toBeVisible();
  await expect(menu.getByRole("link", { name: "Settings" })).toHaveCount(0);
});

test("every area opens one after the other", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/");
  const menu = page.getByRole("navigation", { name: "Menu" }), closed = menu.getByRole("button", { expanded: false });
  await expect(menu.getByRole("link").first()).toBeVisible();
  for (let n = 0; n < 12 && (await closed.count()); n++) await closed.first().click();
  await expect(closed).toHaveCount(0);
  await expect(menu.getByRole("link", { name: "Payouts" })).toBeVisible();
  await expect(menu.getByRole("link", { name: "Companies" })).toBeVisible();
});

test("the area somebody is in stays open after the page is loaded again", async ({ page }) => {
  await world(page, { at: "club-0-3" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/schedule");
  const inside = page.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Room bookings" });
  await expect(inside).toBeVisible();
  await page.reload();
  await expect(inside).toBeVisible();
});

test("forty clubs that nobody charges take a few lines, and none is left out", async ({ page }) => {
  await world(page);
  await page.route("**/v1/run-by", (r) => r.fulfill({ json: [] }));
  await page.route("**/v1/billing/nobody-charges", (r) => r.fulfill({ json: Array.from({ length: 40 }, (_, n) => ({ club_id: `club-9-${n}`, club: `Tidewater ${n + 1}`, currency: "USD", memberships: 100 + n, monthly_minor: 1_000_000, since: "2026-12-01T00:00:00Z", why: "nobody_said" })) }));
  await page.goto("/billing");
  const lines = page.locator(".who-charges");
  await expect(lines).toHaveCount(4);
  await expect(lines.first()).toContainText("Tidewater 40");
  await expect(lines.last()).toContainText("The same at 37 more clubs, with 4,366 memberships.");
  await lines.last().getByRole("button", { name: "Show them" }).click();
  await expect(lines).toHaveCount(40);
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
  await expect(page.getByRole("button", { name: "Search members and pages" })).toBeVisible();
  await chooseCoach(page);
  await expect(page.locator(".finder [role=option]").first()).toBeVisible();
  await page.waitForTimeout(300);
  expect(await problems(page)).toEqual([]);
});

for (const width of [1440, 390]) test(`the line about who charges stands where the heading does, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page, { role: "administrator" });
  await page.route("**/v1/billing/nobody-charges", (r) => r.fulfill({ json: [{ club_id: "club-0-3", club: "Tidewater North Shore", currency: "USD", memberships: 212, monthly_minor: 2_140_000, since: "2026-12-01T00:00:00Z", why: "nobody_said" }] }));
  for (const to of ["/billing", "/owed", "/invoices", "/payments", "/matching"]) {
    await page.goto(to);
    const line = page.locator(".who-charges").first(), heading = page.getByRole("heading", { level: 1 });
    await expect(line).toBeVisible();
    await expect(heading).toBeVisible();
    // The words themselves, since a box can have room inside.
    const left = (e: Element) => { const words = document.createRange(); words.selectNodeContents(e); return words.getBoundingClientRect().left; };
    expect(Math.abs((await line.evaluate(left)) - (await heading.evaluate(left))), to).toBeLessThanOrEqual(1);
    // What fills the screen still ends with it.
    const under = await page.evaluate(() => { const whole = document.querySelector(".whole"); return whole ? whole.getBoundingClientRect().bottom - innerHeight : 0; });
    expect(under, to).toBeLessThanOrEqual(1);
  }
});

test("a filled button stays as easy to read under the mouse", async ({ page }) => {
  await world(page, { role: "administrator" });
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await page.goto("/settings/keys/new");
    const button = page.getByRole("button", { name: "Add key", exact: true });
    const look = () => button.evaluate((b) => { const s = getComputedStyle(b); return { opacity: s.opacity, background: s.backgroundColor }; });
    for (const kind of ["main", "blue"]) {
      await button.evaluate((b, kind) => { b.setAttribute("class", `button ${kind}`); }, kind);
      await page.mouse.move(0, 0);
      const rest = await look();
      await button.hover();
      const over = await look();
      expect(over.opacity).toBe("1");
      expect(over.background).not.toBe(rest.background);
      expect(await problems(page, ".button")).toEqual([]);
    }
  }
});
