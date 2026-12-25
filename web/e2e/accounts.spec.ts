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

test("where prices include tax, three are sold and one comes back to the cent", async ({ page }) => {
  const first = (await get<Run[]>(page, "/v1/billing/runs"))[0]!.club_id;
  const club = (await get<{ club_id: string; kind: string }[]>(page, "/v1/access/points")).filter((p) => p.kind === "desk" && p.club_id !== first).at(-1)!.club_id;
  // Said for real, since the page and the server each work the tax out by themselves.
  const included = async (yes: boolean) => {
    const { settings } = await get<{ settings: { version: number } }>(page, `/v1/clubs/${club}/billing`);
    const said = await page.request.patch(`/v1/clubs/${club}/billing`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID(), "If-Match": `"${settings.version}"` }, data: { prices_include_tax: yes } });
    expect(said.ok(), await said.text()).toBe(true);
  };
  await included(true);
  try {
    await at(page, club);
    const item = (await get<{ name: string; price_minor: number; tax_ppm: number; tax_included: boolean }[]>(page, `/v1/stock?club_id=${club}`)).find((i) => i.name === "Swim goggles")!;
    expect(item).toMatchObject({ tax_included: true, price_minor: 2400 });
    const tax = 7200 - Math.round((7200 * 1_000_000) / (1_000_000 + item.tax_ppm)), dollars = (minor: number) => `$${(minor / 100).toFixed(2)}`;
    expect(tax).toBeGreaterThan(0);
    await page.goto("/desk");
    await expect(page.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
    const basket = page.getByRole("region", { name: "Basket" });
    for (const n of [1, 2, 3]) {
      await page.keyboard.type("0850001000061", { delay: 5 });
      await page.keyboard.press("Enter");
      await expect(basket.locator(".amount b")).toHaveText(String(n));
    }
    await expect(basket.locator("dt", { hasText: "Tax in the price" }).locator("xpath=following-sibling::dd[1]")).toHaveText(dollars(tax));
    await expect(basket.locator(".total dd")).toHaveText("$72.00");
    await sound(page, "accounts-tax-in-price");
    await basket.getByRole("button", { name: "Take $72.00" }).click();
    const paying = page.getByRole("dialog");
    await paying.getByRole("radio", { name: "Check" }).check();
    await paying.getByLabel("Check number").fill("1204");
    const [made] = await Promise.all([page.waitForResponse((r) => r.request().method() === "POST" && new URL(r.url()).pathname === "/v1/desk/sales"), paying.getByRole("button", { name: "Take $72.00" }).click()]);
    expect(made.status()).toBe(201);
    const sale = await made.json();
    expect(sale).toMatchObject({ total_minor: 7200, tax_minor: tax, net_minor: 7200 - tax });

    await page.goto(`/sales?sale=${sale.id}`);
    await page.getByRole("button", { name: "Return items" }).click();
    const back = page.getByRole("dialog");
    await back.getByLabel("How many of Swim goggles").selectOption("1");
    await back.getByLabel("Reason").fill("Too small");
    const [returned] = await Promise.all([page.waitForResponse((r) => r.url().endsWith("/returns")), back.getByRole("button", { name: "Give back $24.00" }).click()]);
    expect(returned.status()).toBe(201);
    expect(await returned.json()).toMatchObject({ total_minor: 2400, tax_minor: Math.floor(tax / 3) });
    await expect(page.getByText("$24.00 given back.")).toBeVisible();
    await expect(page.getByRole("complementary").getByText("Tax in the price")).toBeVisible();
  } finally {
    await included(false);
  }
});
