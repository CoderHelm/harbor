import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, type Route } from "@playwright/test";
import { test } from "./sign-in";

type Run = { id: string; club_id: string; state: string };
const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const at = (page: Page, club: string) => page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);

/** Looks at a page at every width, and changes nothing. */
async function sound(page: Page, name: string) {
  for (const width of [2560, 1728, 1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/${name}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
  }
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect.soft(violations.map((v) => `${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** Keeps what is sent from being saved, and gives it back. */
async function sent(page: Page, method: string, path: string, press: () => Promise<void>) {
  await page.route((url) => url.pathname === path, (r) => (r.request().method() === method ? r.fulfill({ status: 503, json: { title: "Not now" } }) : r.fallback()));
  const asked = page.waitForRequest((r) => r.method() === method && new URL(r.url()).pathname === path);
  await press();
  return (await asked).postDataJSON();
}

test("each product says where its account and tax come from", async ({ page }) => {
  const club = (await get<Run[]>(page, "/v1/billing/runs"))[0]!.club_id;
  await at(page, club);
  await page.goto("/billing-setup/accounts");
  const list = page.getByRole("table", { name: "Products" });
  await expect(list.getByText("From the product").first()).toBeVisible();
  await sound(page, "accounts-setup");
  await list.locator(".opens").first().click();
  const box = page.getByRole("dialog");
  const own = box.getByRole("checkbox", { name: /^Decide it for/ });
  await own.setChecked(false);
  await expect(box.getByRole("combobox")).toHaveCount(0);
  await own.check();
  await expect(box.getByRole("combobox")).toHaveCount(2);
  const body = await sent(page, "POST", `/v1/clubs/${club}/billing`, () => box.getByRole("button", { name: "Save" }).click());
  expect(body.product).toMatchObject({ product_id: expect.any(String), ledger_code: expect.any(String), tax_category: expect.any(String) });
});

test("a club that nobody chose a tax for says so, and No tax is a choice", async ({ page }) => {
  const club = (await get<Run[]>(page, "/v1/billing/runs"))[0]!.club_id;
  await at(page, club);
  await page.route(`**/v1/clubs/${club}/billing`, async (route: Route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const answer = await route.fetch(), all = await answer.json();
    await route.fulfill({ response: answer, json: { ...all, settings: { ...all.settings, default_tax: "none", default_chosen_at: null } } });
  });
  await page.goto("/billing-setup/accounts");
  await expect(page.getByText("Nobody has chosen how this club is taxed.")).toBeVisible();
  await page.getByRole("button", { name: "Choose", exact: true }).click();
  const box = page.getByRole("dialog"), save = box.getByRole("button", { name: "Save" });
  await expect(save).toBeDisabled();
  await box.getByLabel("Tax").selectOption("none");
  expect(await sent(page, "PATCH", `/v1/clubs/${club}/billing`, () => save.click())).toMatchObject({ default_tax: "none" });
});

test("a run that books products in another way is confirmed once", async ({ page }) => {
  const run = (await get<Run[]>(page, "/v1/billing/runs")).find((r) => r.state === "ready")!;
  await at(page, run.club_id);
  const change = (n: number) => ({ product_id: `00000000-0000-7000-8000-00000000000${n}`, product: `Product ${n}`, ledger_code: "income", account: "Membership income", was_ledger_code: "income", was_account: "Membership income", tax_category: "sales", tax: "Sales tax", was_tax_category: "none", was_tax: "No tax", tax_difference_minor: 1145 * n, more_minor: 1145 * n });
  await page.route(`**/v1/billing/runs/${run.id}`, async (route: Route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const answer = await route.fetch(), its = await answer.json();
    await route.fulfill({ response: answer, json: { ...its, needs_approval: false, booking_changes: [1, 2, 3].map(change), bookings_confirmed_at: null, bookings_confirmed_by: null } });
  });
  await page.goto(`/billing/${run.id}`);
  await expect(page.getByRole("heading", { name: "Tax changes for 3 products" })).toBeVisible();
  await sound(page, "accounts-run");
  await page.getByRole("button", { name: "Start billing" }).click();
  const box = page.getByRole("dialog");
  await expect(box.getByText("Tax changes for 3 products.")).toBeVisible();
  await page.screenshot({ path: "shots/accounts-confirm-1440.png" });
  await box.getByRole("checkbox", { name: "I looked at them and they are right" }).check();
  expect(await sent(page, "POST", `/v1/billing/runs/${run.id}`, () => box.getByRole("button", { name: /^Bill / }).click())).toMatchObject({ action: "start", confirm_bookings: true });
});

test("an item is sold as a product, found by its name", async ({ page }) => {
  const club = (await get<Run[]>(page, "/v1/billing/runs"))[0]!.club_id;
  await at(page, club);
  await page.goto("/stock");
  await page.getByRole("button", { name: "Add an item" }).click();
  const box = page.getByRole("dialog");
  await box.getByLabel("Name", { exact: true }).fill("Wool hat");
  await box.getByLabel(/^Price at/).fill("12.00");
  await box.getByLabel("Sold as").click();
  await page.getByRole("combobox", { name: "Find: Sold as" }).fill("not taxed");
  await page.getByRole("option", { name: /Shop, not taxed/ }).click();
  await page.screenshot({ path: "shots/accounts-item-1440.png" });
  const body = await sent(page, "POST", "/v1/stock", () => box.getByRole("button", { name: "Add item" }).click());
  expect(body).toMatchObject({ name: "Wool hat", product_id: expect.any(String) });
  expect(body.tax_rate).toBeUndefined();
});

test("an item without a settled tax stays out of the basket, also when it is scanned", async ({ page }) => {
  const club = (await get<Run[]>(page, "/v1/billing/runs"))[0]!.club_id;
  await at(page, club);
  const lacks = (i: { name: string }) => (i.name === "Swim cap" ? { ...i, not_yet: "Choose an account." } : i);
  await page.route(/\/v1\/stock\?/, async (route: Route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: (await answer.json()).map(lacks) });
  });
  await page.route("**/v1/desk/scan*", async (route: Route) => {
    const answer = await route.fetch(), said = await answer.json();
    await route.fulfill({ response: answer, json: said.item ? { ...said, item: lacks(said.item) } : said });
  });
  await page.goto("/desk");
  await expect(page.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
  await page.keyboard.type("0850001000078", { delay: 5 });
  await page.keyboard.press("Enter");
  await expect(page.getByText("Swim cap cannot be sold yet. Choose an account.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Basket" })).toHaveCount(0);
});
