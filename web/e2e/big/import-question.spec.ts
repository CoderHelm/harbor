import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { NOW } from "./world";

// What an import asks about members whom Harbor has billed. The answers are invented, so only the page is tried here.
test.setTimeout(300_000);
const expect = soon.configure({ timeout: 90_000 });
const id = "0190a000-0000-7000-8000-000000000001";
const usd = (amount_minor: number) => ({ amount_minor, currency: "USD", cadence: "monthly" });
const of = (number: string, person: string, more: object) => ({
  number, person, other: number, plan: "All Clubs", ...usd(14900), starts_on: "2025-03-01", billed_through: "2026-12-31", other_starts_on: "2025-03-01", membership_id: `m-${number}`, member_id: `p-${number}`, payer: person, ends_on: null,
  later_prices: [], numbers: {}, shared: [], changed: [], differs: [], was: usd(12900), stays: [], pays: [], price_from: null, corrects_to: null, cannot: null, ...more,
});
const price = { what: "price", before: "129.00 USD", now: "149.00 USD" }, no = "Harbor billed this membership up to 2027-01-31. Make this change in Harbor.";
const payer = (n: number, name: string, before_minor: number, now_minor: number) => ({ name, number: `P${n}`, before_minor, now_minor });
const waiting = [
  of("M1041", "Iris Moran", { differs: [price], price_from: "2027-02-01" }),
  of("M1042", "Theo Lind", { differs: [price], price_from: "2027-02-01", stays: [{ what: "shared", before: "Marta Lind pays 50.00 USD", now: "Marta Lind pays 60.00 USD" }], pays: [payer(1, "Theo Lind", 7900, 9900), payer(2, "Marta Lind", 5000, 5000)] }),
  of("M1044", "Paul Quint", { ...usd(13900), differs: [{ ...price, now: "139.00 USD" }], price_from: "2027-03-01", billed_through: "2027-01-31" }),
  of("M1043", "Zara Umar", { differs: [{ what: "freezes", before: "2027-01-05 to 2027-01-20", now: "none" }], ...usd(12900), corrects_to: "2027-01-31" }),
  ...Array.from({ length: 130 }, (_, n) => of(`M2${String(n).padStart(3, "0")}`, `Ada Abara ${n + 1}`, { ...usd(12900), differs: [{ what: "payer", before: "Grace Lin", now: "Paul Bell" }], cannot: no })),
  of("M3001", "Noel Hale", { ...usd(12900), differs: [{ what: "plan", before: "One Club", now: "All Clubs" }], cannot: no }),
];
const file = { file: "memberships", rows: 400, created: 0, updated: 0, same: 400 - waiting.length, kept: 0, refused: waiting.length, missing: 0, held: 0, left: 0, waiting, needs_person: [], nobody_said: [] };
const delivery = {
  id, name: "January copy", state: "done", mapped: true, whole: true, overwrite: true, source: "old", started_by: "Grace Lin", sent_by_program: false, created_at: `${NOW}T15:00:00Z`, finished_at: `${NOW}T15:05:00Z`, counts: [file], preview: [file], charged_there: [], held_why: [],
  rows_done: 400, rows_total: 400, warnings: 0, reconcile: null, failure: null, shared_bills: null, never_billed: [], never_billed_count: 0, other_currency: [], needs_person: [], loads_itself: false, files_sum: "sum", taken_at: null, allowed_by: null, chosen: null, last_for: null,
};

async function open(page: Page): Promise<object[]> {
  const sent: object[] = [];
  await world(page, { role: "administrator" });
  await page.route(`**/v1/imports/${id}`, (r) => r.fulfill({ json: delivery }));
  await page.route(`**/v1/imports/${id}/problems*`, (r) => r.fulfill({ json: [] }));
  await page.route(`**/v1/imports/${id}/balances`, (r) => r.fulfill({ json: [] }));
  await page.route(`**/v1/imports/${id}/arrivals`, (r) => { sent.push(r.request().postDataJSON() as object); return r.fulfill({ status: 202, json: delivery }); });
  await page.goto(`/move/${id}`);
  return sent;
}

for (const width of [1440, 390]) test(`a new price says from which day it holds, and what a file can't change is apart at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 1000 });
  const sent = await open(page);
  const asks = page.locator("section").filter({ has: page.getByRole("heading", { name: "Changes to what Harbor charges" }) });
  const iris = asks.locator("tbody tr").filter({ hasText: "Iris Moran" }), theo = asks.locator("tbody tr").filter({ hasText: "Theo Lind" });
  for (const row of [iris, theo]) await expect(row).toContainText("From Feb 1, 2027. What Harbor billed before stays as it is.");
  await expect(theo).toContainText("A yes doesn't change this. Change it in Harbor.");
  await expect(theo).toContainText("Marta Lind pays $50.00, as now");
  await expect(asks.locator("tbody tr").filter({ hasText: "Zara Umar" })).toContainText("Harbor billed up to Jan 31, 2027. The days that are no longer frozen are worked out on the next bill.");
  // Nobody can say yes to the others. They are one line for each kind, however many a wrong file has.
  await expect(asks.getByRole("combobox")).toHaveCount(4);
  const apart = page.locator("section").filter({ has: page.getByRole("heading", { name: "Changes to make in Harbor" }) });
  await expect(apart.locator("summary")).toHaveText(["Payer, 130 memberships", "Plan, 1 membership"]);
  await expect(apart.getByRole("link", { name: "Noel Hale" })).toBeHidden();
  await apart.getByText("Plan, 1 membership").click();
  await expect(apart.getByRole("link", { name: "Noel Hale" })).toHaveAttribute("href", "/members/p-M3001");
  await expect(apart.getByRole("link", { name: "Noel Hale" })).toHaveCSS("color", await apart.locator("summary").first().evaluate((e) => getComputedStyle(e).color));
  await expect(apart).toContainText("Harbor billed this membership up to Jan 31, 2027. Make this change in Harbor.");
  await apart.getByText("Payer, 130 memberships").click();
  await expect(apart.getByRole("link", { name: /^Ada Abara/ })).toHaveCount(100);
  expect(await problems(page)).toEqual([]);
  // One press answers those whose price alone changes, each from its own day. Whoever has something else to look at is not among them.
  await expect(asks).toContainText("2 of them change only the price. Together that is $30.00 more a month. Each row says from which day.");
  await asks.getByRole("button", { name: "Change these 2" }).click();
  await asks.getByRole("button", { name: "Save 2 answers" }).click();
  await expect.poll(() => sent).toEqual([{ choices: ["M1041", "M1044"].map((number) => ({ number, other: number, same: false })), files_sum: "sum" }]);
});
