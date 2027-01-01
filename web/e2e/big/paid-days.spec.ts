import { expect as soon, type Page, test } from "@playwright/test";
import type { Schemas } from "../../src/api";
import { problems } from "../readable";
import { world } from "./open";

// Days that another system billed or calls paid wait for a person. The answers are invented, so only the pages are tried here.
test.setTimeout(300_000);
const expect = soon.configure({ timeout: 90_000 });
const id = (n: number) => `0193f0a0-0000-7000-8000-${String(n).padStart(12, "0")}`;
const RUN = id(1), IMPORT = id(2), CLUB = "club-0-3";

const says = (page: Page, path: string, body: unknown) => page.route((url) => url.pathname === `/v1/${path}`, (route) => (route.request().method() === "GET" ? route.fulfill({ json: body }) : route.fallback()));
/** A picture of the whole page at each width. With `part` it is what is seen of a dialog. */
async function seen(page: Page, name: string, part = false) {
  for (const width of [390, 1024, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/paid-days-${name}-${width}.png`, fullPage: !part });
  }
}

const line = (n: number, description: string, net_minor: number): Schemas["RunLine"] => ({ description, detail: null, amount_minor: net_minor, net_minor, tax_minor: 0, membership_id: id(300 + n), person_id: id(200 + n), from: "2026-12-01", to: "2026-12-31", booking_id: null, corrects: false, to_credit: false });
const item = (n: number, payer: string, lines: Schemas["RunLine"][], more: Partial<Schemas["RunItem"]> = {}): Schemas["RunItem"] => {
  const sum = lines.reduce((all, l) => all + l.net_minor, 0);
  return { id: id(100 + n), account_id: id(400 + n), person_id: id(200 + n), payer, state: "new", net_minor: sum, tax_minor: 0, total_minor: sum, credit_minor: 0, waits_minor: 0, previous_minor: sum, currency: "USD", how: "card", method: "Visa ending 4242", lines, changes: [], odd: [], waits_for: [], billed_in_part: [], raised: [], ...more };
};
const priya = { id: id(101), payer: "Priya Nolan" };
const items = [
  item(1, "Priya Nolan", [line(1, "One Club", 12_900)], { said_paid_to: "2026-12-31", waits_for: [priya] }),
  item(2, "Omar Reyes", [line(2, "One Club, a part of it", 5_000)], { waits_for: [priya] }),
  item(3, "Iris Moran", [], { billed_in_part: [{ membership_id: id(303), person: "Iris Moran", plan: "All Clubs" }] }),
  item(4, "Grace Lin", [line(4, "One Club", 8_900)], { billed_in_part: [{ membership_id: id(305), person: "Theo Lin", plan: "All Clubs" }] }),
  item(5, "Paul Bell", [line(6, "One Club", 12_900)]),
];
const run: Schemas["BillingRun"] = {
  id: RUN, club_id: CLUB, club: "Tidewater", kind: "bill", period_start: "2026-12-01", period_end: "2026-12-31", state: "ready", currency: "USD", total_minor: 21_800, net_minor: 21_800, tax_minor: 0, previous_minor: 21_800, payers: 2, not_billed_minor: 17_900, not_billed_payers: 3, nothing_to_pay: 0, needs_approval: false, first_only: false, by_itself: false,
  created_at: "2026-12-23T06:00:00Z", version: 3, by_state: [{ key: "new", count: 5, amount_minor: 21_800 }], by_how: [{ key: "card", count: 2, amount_minor: 21_800 }], by_change: [], odd: [], by_line: [{ key: "One Club", count: 2, amount_minor: 21_800 }], corrections: { count: 0, less_minor: 0, more_minor: 0, to_credit_minor: 0 }, prices: [], asked_one_by_one: { payers: 0, first: [] }, refused: false, no_last_day: 0,
};

test("a preview names who waits for an answer and leaves them out of its sum", async ({ page }) => {
  await world(page, { role: "administrator", at: CLUB });
  await says(page, `billing/runs/${RUN}`, run);
  await says(page, `billing/runs/${RUN}/check`, { memberships: 5, billed: [], excused: [], endless_freezes: [], corrected_next: [], credit_left: [], old_days: [], booking_fees: [], booking_fees_minor: 0, listed: [] } satisfies Schemas["RunCheck"]);
  await page.route((url) => url.pathname === `/v1/billing/runs/${RUN}/items`, (route) => {
    const some = new URL(route.request().url()).searchParams.get("waits") ? items.slice(0, 3) : items;
    return route.fulfill({ json: { items: some, count: some.length, total_minor: some.length === 3 ? 17_900 : 39_700 } satisfies Schemas["ItemPage"] });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`/billing/${RUN}`);
  const row = (name: string) => page.locator("#payers .row, #payers tbody tr").filter({ hasText: name }).first();
  await expect(row("Priya Nolan")).toContainText("Waits for an answer");
  await expect(row("Priya Nolan")).toContainText("The other system says this is paid up to Dec 31, 2026");
  await expect(row("Omar Reyes")).toContainText("Shares a membership with Priya Nolan");
  await expect(row("Iris Moran")).toContainText("The old system billed a part of the month");
  await expect(row("Grace Lin")).toContainText("All Clubs of Theo Lin waits for an answer");
  await expect(row("Grace Lin")).toContainText("The others are billed");
  await expect(row("Paul Bell")).not.toContainText("answer");
  await expect(page.locator("#payers").getByRole("status")).toHaveText("5 payers, $397.00, of which $179.00 waits for an answer");
  await seen(page, "preview");
  // The reason leads to the very question, also of whoever waits because of somebody else.
  const asked = page.getByRole("dialog");
  await says(page, "billing/said-paid", { count: 1, days: [days(1, "Priya Nolan", [])] } satisfies Schemas["SaidPaid"]);
  await says(page, "billing/unbilled", { count: 0, months: [], in_months: [], not_known: [], in_part: [{ ...rest, parts: [{ ...rest.parts[0]!, in_files_minor: null }] }] } satisfies Schemas["UnbilledMonths"]);
  for (const width of [1440, 390]) for (const [name, title] of [["Priya Nolan", "Has Priya Nolan paid up to Dec 31, 2026?"], ["Omar Reyes", "Has Priya Nolan paid up to Dec 31, 2026?"], ["Iris Moran", /^How much of the \$50.00 for December/]] as const) {
    await page.setViewportSize({ width, height: 900 });
    await row(name).getByRole("link", { name: "Waits for an answer" }).filter({ visible: true }).click();
    await expect(asked.getByRole("heading")).toHaveText(title);
    await asked.getByRole("button", { name: "Cancel" }).click();
    await expect(asked).toHaveCount(0);
    await page.goBack();
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByLabel("People to look at").getByRole("button", { name: /^Waits for an answer/ }).click();
  await expect(row("Paul Bell")).toHaveCount(0);
  await page.locator("#payers").getByRole("button", { name: /^Iris Moran/ }).click();
  const panel = page.getByRole("complementary", { name: "Iris Moran" });
  await expect(panel).toContainText("Waits for an answer, because the old system billed a part of the month: All Clubs of Iris Moran.");
  await expect(panel.getByRole("link", { name: "Open Months not billed" })).toHaveAttribute("href", `/unbilled?club=${CLUB}&asked=${id(303)}`);
  await expect(panel).not.toContainText("$");
  await seen(page, "preview-one", true);
});

const rest: Schemas["BilledInPart"] = {
  membership_id: id(303), month: "2026-12-01", club_id: CLUB, person_id: id(203), person: "Iris Moran", plan: "All Clubs", yearly: false, period_from: "2026-12-01", period_to: "2026-12-31", billed_to: "2026-12-10", amount_minor: 8_739, currency: "USD", cannot_bill: null,
  parts: [{ account_id: id(403), payer: "Saltmarsh Rowing", of_minor: 5_000, in_files_minor: 1_613 }],
};

test("the rest of a month is billed once somebody says how much was billed before", async ({ page }) => {
  await world(page, { role: "administrator", at: CLUB });
  const sent: { key?: string; body: Schemas["RestOfMonth"] }[] = [];
  await page.route((url) => url.pathname === "/v1/billing/unbilled", (route) => route.fulfill({ json: { count: 0, months: [], in_months: [], not_known: [], in_part: sent.length ? [] : [rest] } satisfies Schemas["UnbilledMonths"] }));
  await page.route("**/v1/billing/unbilled/*/2026-12-01/rest/preview", (route) => {
    const left = 5_000 - (route.request().postDataJSON() as Schemas["RestWish"]).parts[0]!.billed_minor;
    return route.fulfill({ json: { currency: "USD", payers: [{ account_id: id(403), payer: "Saltmarsh Rowing", amount_minor: left }, { account_id: id(404), payer: "Iris Moran", amount_minor: 8_739 - left }] } satisfies Schemas["WhoPaysRest"] });
  });
  await page.route("**/v1/billing/unbilled/*/2026-12-01/rest", (route) => { sent.push({ key: route.request().headers()["idempotency-key"], body: route.request().postDataJSON() as Schemas["RestOfMonth"] }); return route.fulfill({ json: {} }); });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/unbilled");
  const section = page.locator("section").filter({ has: page.getByRole("heading", { name: "Billed in part before Harbor" }) });
  await expect(section).toContainText("$50.00 a month from Saltmarsh Rowing");
  await expect(section).toContainText("Not billed: $87.39");
  await seen(page, "part-month");
  await section.getByRole("button", { name: /^Iris Moran/ }).click();
  const box = page.getByRole("dialog"), bill = box.getByRole("button", { name: "Bill the rest of December" });
  await expect(box.getByRole("heading")).toHaveText("How much of the $50.00 for December did your old system already bill to Saltmarsh Rowing?");
  await expect(box.getByLabel("Already billed")).toHaveValue("16.13");
  await expect(box.getByRole("status")).toHaveText("Saltmarsh Rowing pays $33.87. Iris Moran pays $53.52.");
  await box.getByLabel("Already billed").fill("60");
  await expect(box).toContainText("Enter $50.00 or less.");
  await box.getByLabel("How you know").fill("It is on their last bill");
  await expect(bill).toBeDisabled();
  await box.getByLabel("Already billed").fill("20");
  await expect(box.getByRole("status")).toHaveText("Saltmarsh Rowing pays $30.00. Iris Moran pays $57.39.");
  await expect(bill).toBeEnabled();
  await seen(page, "part-month-answer", true);
  await bill.click();
  await expect(box).toHaveCount(0);
  await expect(section).toHaveCount(0);
  expect(sent).toEqual([{ key: expect.any(String), body: { amount_minor: 8_739, parts: [{ account_id: id(403), of_minor: 5_000, billed_minor: 2_000 }], reason: "It is on their last bill" } }]);
});

const usd = (amount_minor: number) => ({ amount_minor, currency: "USD", cadence: "monthly" });
const days = (n: number, person: string, differs: Schemas["DaysSaidPaid"]["differs"]): Schemas["DaysSaidPaid"] => ({
  id: id(500 + n), membership_id: id(300 + n), club_id: CLUB, account_id: id(400 + n), payer: person, person_id: id(200 + n), person, plan: "One Club", source: "tidewater", paid_to: "2026-12-31", settled_to: "2026-11-30", not_billed: true, billed_too: null, differs, first_day: "2026-12-01", prices_minor: [12_900], currency: "USD", import_id: IMPORT, told_at: "2026-12-23T15:05:00Z",
});
const price = { what: "price", before: "129.00 USD", now: "149.00 USD" };
const both = {
  number: "M1041", person: "Priya Nolan", other: "M1041", plan: "One Club", ...usd(14_900), was: usd(12_900), starts_on: "2025-03-01", billed_through: "2026-12-31", other_starts_on: "2025-03-01", membership_id: id(301), member_id: id(201), payer: "Priya Nolan", ends_on: null,
  later_prices: [], numbers: {}, shared: [], changed: [], differs: [price], stays: [], pays: [], price_from: "2026-12-01", corrects_to: null, cannot: null, also_paid: { what: "billed_through", before: "2026-11-30", now: "2026-12-31" }, billed_first_to: null,
};
const file = { file: "memberships", rows: 400, created: 0, updated: 0, same: 400, kept: 0, refused: 0, missing: 0, held: 0, left: 0, waiting: [both], needs_person: [], nobody_said: [] };
const delivery = {
  id: IMPORT, name: "December copy", state: "done", mapped: true, whole: true, overwrite: true, source: "tidewater", started_by: "Grace Lin", sent_by_program: false, created_at: "2026-12-23T15:00:00Z", finished_at: "2026-12-23T15:05:00Z", counts: [file], preview: [file], charged_there: [], held_why: [],
  rows_done: 400, rows_total: 400, warnings: 0, reconcile: null, failure: null, shared_bills: null, never_billed: [], never_billed_count: 0, other_currency: [], needs_person: [], loads_itself: false, files_sum: "sum", taken_at: null, allowed_by: null, chosen: null, last_for: null,
};

test("an import asks about the days and about the price, and takes either answer about the days", async ({ page }) => {
  await world(page, { role: "administrator", at: CLUB });
  const open = [days(1, "Priya Nolan", [price]), days(7, "Noel Hale", [])], sent: object[] = [];
  await says(page, `imports/${IMPORT}`, delivery);
  for (const part of ["problems", "balances", "arrivals"]) await says(page, `imports/${IMPORT}/${part}`, []);
  await page.route((url) => url.pathname === "/v1/billing/said-paid", (route) => route.fulfill({ json: { count: open.length, days: open } satisfies Schemas["SaidPaid"] }));
  await page.route(`**/v1/clubs/${CLUB}/billing/said-paid`, (route) => {
    const body = route.request().postDataJSON() as { ids: string[] };
    sent.push(body);
    for (const one of body.ids) open.splice(open.findIndex((d) => d.id === one), 1);
    return route.fulfill({ json: { answered: body.ids.length } });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`/move/${IMPORT}`);
  const asks = page.locator("section").filter({ has: page.getByRole("heading", { name: "Changes to what Harbor charges" }) });
  const list = page.locator("section").filter({ has: page.getByRole("heading", { name: "Paid in the other system?" }) });
  await expect(asks).toContainText("A yes to the change does not say that they paid");
  await expect(list).toContainText("Noel Hale");
  // Both questions about one membership stand together, so it isn't in the second list.
  await expect(list).not.toContainText("Priya Nolan");
  await seen(page, "import");

  await asks.getByRole("button", { name: "Paid up to Dec 31, 2026?" }).click();
  const box = page.getByRole("dialog"), save = box.getByRole("button", { name: "Save" });
  await box.getByLabel("How you know").fill("Nothing came in for December");
  await box.getByLabel("Who is right").selectOption("harbor");
  const old = box.getByLabel("Bill December at $129.00, the price before this change");
  await expect(old).not.toBeChecked();
  await save.click();
  await expect(box.getByRole("alert")).toHaveText("Tick this to bill these days at that price.");
  expect(sent).toEqual([]);
  await seen(page, "not-ticked", true);
  await old.check();
  await expect(box.getByRole("alert")).toHaveCount(0);
  await seen(page, "harbor-is-right", true);
  await save.click();
  await expect(box).toHaveCount(0);
  await expect(asks.getByRole("button", { name: "Paid up to Dec 31, 2026?" })).toHaveCount(0);

  await list.getByRole("button", { name: /^Noel Hale/ }).click();
  await box.getByLabel("How you know").fill("The bill for December is paid");
  await box.getByLabel("Who is right").selectOption("files");
  await expect(box.getByRole("checkbox")).toHaveCount(0);
  await seen(page, "files-are-right", true);
  await save.click();
  await expect(list).toHaveCount(0);
  expect(sent).toEqual([
    { ids: [id(501)], harbor_is_right: true, at_prices_minor: [12_900], reason: "Nothing came in for December" },
    { ids: [id(507)], harbor_is_right: false, reason: "The bill for December is paid" },
  ]);
});
