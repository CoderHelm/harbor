import { expect as soon, type Page, test } from "@playwright/test";
import type { Schemas } from "../../src/api";
import { problems } from "../readable";
import { world } from "./open";

// More than a fixed amount was billed, and a person gives it back. The answers are invented.
test.setTimeout(120_000);
const expect = soon.configure({ timeout: 30_000 });
const RUN = "0193f0a0-0000-7000-8000-000000000001", CLUB = "club-0-3";
type Account = Schemas["BillingAccount"];

const part = (n: number, member: string, ends_on: string | null): Schemas["SplitRow"] => ({ id: `s-${n}`, membership_id: `m-${n}`, plan: "One Club", member, account_id: "acc-c", payer: "Saltmarsh Rowing", amount_minor: 5000, share_ppm: null, starts_on: "2026-01-01", ends_on, note: null });
const account: Account = {
  id: "acc-c", club_id: CLUB, club: "Tidewater", company_id: "c-1", person_id: null, payer: "Saltmarsh Rowing", currency: "USD", collect: "invoice", owes_minor: 0, credit_minor: 0, still_owed_minor: 0, way_to_pay: "none_stored", methods: [], entries: [], booking_fees: [], version: 1,
  splits: [part(1, "Ada Abara", null)], ended_splits: [part(2, "Noel Hale", "2026-11-14"), part(3, "Iris Adeyemi", "2026-06-30")],
};
const run: Schemas["BillingRun"] = {
  id: RUN, club_id: CLUB, club: "Tidewater", kind: "bill", period_start: "2026-12-01", period_end: "2026-12-31", state: "done", currency: "USD", total_minor: 12_900, net_minor: 12_900, tax_minor: 0, previous_minor: 12_900, payers: 1, not_billed_minor: 0, not_billed_payers: 0, nothing_to_pay: 0, needs_approval: false, first_only: false, by_itself: true, created_at: "2026-12-01T06:00:00Z", version: 3,
  by_state: [], by_how: [], by_change: [], odd: [], by_line: [], corrections: { count: 0, less_minor: 0, more_minor: 0, to_credit_minor: 0 }, prices: [], asked_one_by_one: { payers: 0, first: [] }, refused: false,
};
const row: Schemas["LeftOver"] = { membership_id: "m-2", account_id: "acc-c", person_id: null, payer: "Saltmarsh Rowing", plan: "One Club", reason: "fixed_above", days: 0, amount_minor: 10_000, note: "They pay a fixed 50.00 USD for the year and were billed 150.00. If that is wrong, give them the difference as credit for this membership.", in_the_way: [], credit_id: null };

/** One run with one row to look at, which goes when the credit for that membership covers it. */
async function told(page: Page) {
  const given: Schemas["GiveCredit"][] = [];
  await world(page, { at: CLUB });
  const says = (path: string, body: () => unknown) => page.route((url) => url.pathname === `/v1/${path}`, (route) => route.fulfill({ contentType: "application/json", body: JSON.stringify(body()) }));
  const back = () => given.filter((g) => g.membership_id === row.membership_id).reduce((sum, g) => sum + g.amount_minor, 0);
  await says(`billing/runs/${RUN}`, () => run);
  await says(`billing/runs/${RUN}/items`, () => ({ items: [], count: 0 }));
  await says(`billing/runs/${RUN}/check`, (): Schemas["RunCheck"] => ({ memberships: 1, billed: [], excused: [], endless_freezes: [], corrected_next: [], credit_left: [], old_days: [], booking_fees: [], booking_fees_minor: 0, listed: back() < row.amount_minor ? [{ ...row, amount_minor: row.amount_minor - back() }] : [] }));
  await says("billing/accounts/acc-c", () => account);
  await page.route((url) => url.pathname === "/v1/billing/accounts/acc-c/credit", async (route) => { given.push(route.request().postDataJSON()); await route.fulfill({ contentType: "application/json", body: JSON.stringify(account) }); });
  return given;
}

test("more than a fixed amount is given back from the row that names it", async ({ page }) => {
  const given = await told(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`/billing/${RUN}`);
  const listed = page.getByRole("table", { name: "To look at" });
  await expect(listed).toContainText("Billed more than their fixed amount");
  await expect(listed).toContainText("$100.00");
  await listed.getByRole("button", { name: "Give credit" }).click();
  const box = page.getByRole("dialog"), about = box.getByLabel("What it is for");
  // What runs comes first, and a part that has ended says so. The membership of the row is chosen already.
  await expect(about.locator("option")).toHaveText(["Choose", "Days of One Club for Ada Abara that were billed", "Days of One Club for Noel Hale (ended Nov 14, 2026) that were billed", "Days of One Club for Iris Adeyemi (ended Jun 30, 2026) that were billed", "Something else"]);
  await expect(about).toHaveValue("m-2");
  expect(await problems(page)).toEqual([]);
  await box.getByLabel("Amount").fill("100");
  await box.getByLabel("Reason").fill("Taken twice");
  await box.getByRole("button", { name: "Give $100.00" }).click();
  await expect(box).toHaveCount(0);
  await expect(page.getByText("Billed more than their fixed amount")).toHaveCount(0);
  expect(given).toEqual([{ amount_minor: 10_000, reason: "Taken twice", membership_id: "m-2", something_else: false }]);
});
