import { expect as soon, type Locator, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { clubs } from "./world";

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
  await expect(sure).toContainText("They stay, and the next bill is on Jan 1, 2027: $129.00.");
  expect(await problems(page)).toEqual([]);
  expect(undone).toEqual([]);
  await sure.getByRole("button", { name: "Undo this change" }).click();
  await expect(page.getByText(/^Leaving.* was cancelled\./)).toBeVisible();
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
  await expect(page.getByText(/ was cancelled\./)).toBeVisible();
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
  await expect(page.getByRole("button", { name: "Add a price increase" })).toBeVisible();
  await row(page, 1).locator(".lead a").click();
  await expect(page).toHaveURL(/\/price-increases\/rise-\d+$/);
});

test.describe("on a device where it is already the next day", () => {
  test.use({ timezoneId: "Pacific/Auckland" });

  test("what was done in the evening stands under the day it was at the club", async ({ page }) => {
    await world(page);
    // Eight in the evening of March 4 in New York.
    const at = "2026-03-05T01:00:00Z";
    const rise = (id: string, club_id: string | null) => ({ id, version: 1, state: "draft", status: "draft", plan: "One Club", cadence: "monthly", club_id, club: club_id && "Tidewater Harbour", effective_on: "2026-12-01", how: "percent", amount: 450, own_prices: false, reason: "Yearly review", by: "Jo Ek", created_at: at, currency: "USD", waiting: 40, left_out: 0, done: 0, refused: 0, more_minor: 16_000 });
    const rises = [rise("rise-here", "club-0-0"), rise("rise-all", null)];
    await page.route("**/v1/price-increases/page?*", (r) => r.fulfill({ json: { rows: rises, next: null, total: { count: 2, exact: true } } }));
    await page.route(/\/v1\/price-increases\/rise-[a-z]+$/, (r) => r.fulfill({ json: { ...rises.find((x) => r.request().url().endsWith(x.id)), steps: [], left_out_because: [] } }));
    await page.route(/\/v1\/price-increases\/rise-[a-z]+\/members/, (r) => r.fulfill({ json: [] }));
    await page.goto("/price-increases");
    await expect(row(page, 2)).toBeVisible();
    await page.getByRole("button", { name: "Columns" }).click();
    await page.getByRole("dialog", { name: "Columns" }).getByRole("checkbox", { name: "Made on" }).check();
    await page.keyboard.press("Escape");
    await expect(page.locator('.row [data-col="created"]')).toHaveText(["Mar 4, 2026", "Mar 4, 2026"]);
    for (const { id } of rises) {
      await page.goto(`/price-increases/${id}`);
      await expect(page.getByText("Jo Ek, Mar 4, 2026")).toBeVisible();
    }

    await page.route("**/v1/membership-changes/page?*", (r) => r.fulfill({ json: { rows: [{ id: "change-here", membership_id: "m-1", version: 4, kind: "cancel", title: "Leaving", text: "Asked for at the desk.", on: "2026-12-31", at, by: "Jo Ek", state: "scheduled", can_undo: false, waived: false, plan: "One Club", club_id: "club-0-0", club: "Tidewater Harbour", person: "Ada Moss" }], next: null, total: { count: 1, exact: true } } }));
    await page.goto("/coming");
    await row(page, 1).click();
    await expect(panel(page)).toContainText("Jo Ek, Mar 4, 2026");
  });
});

test("two clubs with one name each go by their own day", async ({ page }) => {
  await world(page, { role: "administrator" });
  // Eight in the evening of December 1 in New York, one at night on December 2 in London.
  const at = "2026-12-02T01:00:00Z";
  await page.clock.setFixedTime(new Date(at));
  const clubs = [["club-0-0", "Planned, from Dec 2, 2026.", "Dec 1, 2026"], ["club-8-0", "In effect, from Dec 2, 2026.", "Dec 2, 2026"]] as const;
  await page.route(/\/v1\/price-increases\/club-\d-0$/, (r) => { const club_id = r.request().url().split("/").at(-1); return r.fulfill({ json: { id: club_id, version: 2, state: "done", plan: "One Club", cadence: "monthly", club_id, club: "Tidewater Harbour", effective_on: "2026-12-02", how: "percent", amount: 450, own_prices: false, reason: "Yearly review", by: "Jo Ek", created_at: at, currency: "USD", waiting: 0, left_out: 0, done: 40, refused: 0, more_minor: 16_000, steps: [], left_out_because: [] } }); });
  await page.route(/\/v1\/price-increases\/club-\d-0\/members/, (r) => r.fulfill({ json: [] }));
  for (const [id, standing, made] of clubs) {
    await page.goto(`/price-increases/${id}`);
    await expect(page.getByText(standing)).toBeVisible();
    await expect(page.getByText(`Jo Ek, ${made}`)).toBeVisible();
  }

  const change = { version: 4, kind: "cancel", title: "Leaving", text: "Asked for at the desk.", on: "2026-12-31", at, by: "Jo Ek", state: "scheduled", can_undo: false, waived: false, plan: "One Club", club: "Tidewater Harbour", person: "Ada Moss" };
  await page.route("**/v1/membership-changes/page?*", (r) => r.fulfill({ json: { rows: clubs.map(([club_id], n) => ({ ...change, id: `change-${n}`, membership_id: `m-${n}`, club_id })), next: null, total: { count: 2, exact: true } } }));
  await page.goto("/coming");
  for (const [n, [, , made]] of clubs.entries()) {
    await row(page, n + 1).click();
    await expect(panel(page)).toContainText(`Jo Ek, ${made}`);
  }
});

for (const at of ["/coming", "/price-increases"]) test(`${at} fits a phone`, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page);
  await page.goto(at);
  await expect(page.locator(".phone-rows .row .lead a").first()).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  expect(await problems(page)).toEqual([]);
});

/** Opens a list that is searched, and takes what the words find. */
async function choose(page: Page, label: string, words: string) {
  await page.getByRole("dialog").getByLabel(label, { exact: true }).click();
  await page.getByRole("combobox", { name: `Find: ${label}` }).fill(words);
  await page.getByRole("option").filter({ hasText: words }).first().click();
}

test("with 250 clubs a price is asked for once its club is known, in the currency of that club", async ({ page }) => {
  await world(page, { role: "administrator" });
  let answer = () => {};
  const answered = new Promise<void>((done) => { answer = done; });
  await page.route("**/v1/plans", async (r) => { await answered; await r.fulfill({ json: Array.from({ length: 40 }, (_, n) => ({ id: `plan-${n}`, name: `Swim ${n + 10}`, people_covered: 1, billing_cadence: "monthly", usual_minor: null, currency: null })) }); });
  await page.goto("/price-increases");
  await page.getByRole("button", { name: "Add a price increase" }).click();
  const box = page.getByRole("dialog"), sum = box.getByLabel("New price", { exact: true });
  // The field has its shape before the plans are here, and keeps it.
  const plan = box.getByLabel("Plan", { exact: true });
  await expect(plan).toBeDisabled();
  await expect(plan).toHaveText("Loading");
  await expect(plan).toHaveAttribute("aria-haspopup", "listbox");
  const before = await plan.boundingBox();
  answer();
  await expect(plan).toBeEnabled();
  await expect(plan).toHaveAttribute("aria-haspopup", "listbox");
  expect(await plan.boundingBox()).toEqual(before);
  await expect(sum).toBeDisabled();
  await expect(box.getByText("Choose a plan or a club first.")).toBeVisible();
  await choose(page, "Plan", "Swim 31");
  const club = clubs.find((c) => c.currency === "GBP")!;
  await choose(page, "Club", club.name);
  await expect(sum).toBeEnabled();
  await expect(box.locator(".money-field")).toContainText("\u00a3");
  expect(await box.evaluate((e) => Math.max(...[...e.querySelectorAll(".picker")].map((p) => p.getBoundingClientRect().right)) < e.getBoundingClientRect().right)).toBe(true);
  expect(await problems(page)).toEqual([]);

  await page.route((url) => url.pathname === "/v1/content", (r) => r.fulfill({ json: { items: Array.from({ length: 40 }, (_, n) => ({ id: `rec-plan-${n}`, kind: "plan", title: `Swim ${n + 10}` })) } }));
  await page.goto("/prices");
  await page.getByRole("button", { name: "Add a price", exact: true }).click();
  const price = box.getByLabel("Price", { exact: true });
  await expect(price).toBeDisabled();
  await expect(box.getByLabel("What it is the price of")).toHaveAttribute("aria-haspopup", "listbox");
  await box.getByLabel("At", { exact: true }).click();
  await page.getByRole("combobox", { name: "Find: At" }).fill(club.name);
  await page.getByRole("option").filter({ hasText: club.name }).first().click();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(box.locator(".money-field")).toContainText("\u00a3");
  await price.fill("42");
  expect(await problems(page)).toEqual([]);
});

test("a fee of a policy, and one of a plan at some clubs, is written in the currency of the clubs it is for", async ({ page }) => {
  const london = clubs.find((c) => c.currency === "GBP")!, own = { type: "money", name: "joining_fee", label: "Joining fee" };
  const at = async (inside: Locator, label: string) => {
    await inside.getByRole("button", { name: label, exact: true }).click();
    await page.getByRole("combobox", { name: `Find: ${label}` }).fill(london.name);
    await page.getByRole("option").filter({ hasText: london.name }).first().click();
    await page.getByRole("button", { name: "Done" }).click();
  };
  const record = (id: string, kind: string, values: object) => ({
    id, kind, title: "Ordinary", held_by: 0, later: [], live: null, missing: [], related: [], may: { write: true, publish: true },
    draft: { version: 1, status: "writing", values, changes: [], problems: [], writers: [], outdated: false, retires: false, updated_at: "2026-12-24T12:00:00Z" },
  });
  await world(page, { role: "administrator" });
  await page.route("**/v1/content/kinds", async (r) => {
    const kinds = [];
    for (const code of ["freeze_policy", "plan"]) kinds.push({ code, name: code, plural: code, section: code === "plan" ? "sell" : "rules", about: "", public: true, sold: false, needs_review: true, position: 1, title_from: "name", summary_from: [], fields: [] as object[] });
    kinds[1]!.fields = [own, { type: "lines", name: "at_clubs", label: "Other terms at some clubs", fields: [{ type: "clubs", name: "clubs", label: "At", required: true }, own] }];
    kinds[0]!.fields = [{ type: "money", name: "monthly_fee", label: "Fee" }];
    await r.fulfill({ json: kinds });
  });
  await page.route("**/v1/content/rule-1", (r) => r.fulfill({ json: record("rule-1", "freeze_policy", { name: "Ordinary" }) }));
  await page.route("**/v1/content/plan-1", (r) => r.fulfill({ json: record("plan-1", "plan", { name: "Annual", at_clubs: [{}] }) }));
  await page.route("**/v1/content/*/preview", (r) => r.fulfill({ json: { title: "Ordinary", facts: [], says: "A freeze costs nothing." } }));

  await page.goto("/rules/freeze_policy/rule-1");
  const fee = page.getByRole("textbox", { name: "Fee", exact: true });
  await expect(fee).toBeDisabled();
  await expect(page.getByText("Choose clubs with one currency first.")).toBeVisible();
  await at(page.locator(".rule"), "Clubs");
  await expect(fee).toBeEnabled();
  await fee.fill("15");
  await expect(page.locator(".money-field")).toContainText("\u00a3");
  expect(await problems(page)).toEqual([]);

  // The clubs change and the amount stays, so it is said at the amount before anybody publishes it.
  const dollars = clubs.find((c) => c.currency === "USD")!;
  await page.locator(".rule").getByRole("button", { name: "Clubs", exact: true }).click();
  for (const club of [london, dollars]) {
    await page.getByRole("combobox", { name: "Find: Clubs" }).fill(club.name);
    await page.getByRole("option").filter({ hasText: club.name }).first().click();
  }
  await page.getByRole("button", { name: "Done" }).click();
  const late = page.locator('[data-field="monthly_fee"]').getByText("This amount is in GBP, and the clubs chosen use USD. Write the amount again.");
  await expect(late).toBeVisible();
  expect(await problems(page)).toEqual([]);
  await fee.fill("20");
  await expect(late).toHaveCount(0);
  await expect(page.locator(".money-field")).toContainText("$");

  await page.goto("/plans/plan/plan-1");
  const sums = page.getByLabel("Joining fee");
  await expect(sums).toHaveCount(2);
  await expect(sums.first()).toBeDisabled();
  const line = page.locator(".row-fields");
  await expect(line.getByLabel("Joining fee")).toBeDisabled();
  await at(line, "At");
  await expect(line.getByLabel("Joining fee")).toBeEnabled();
  await expect(line.locator(".money-field")).toContainText("\u00a3");
  await expect(sums.first()).toBeDisabled();
});
