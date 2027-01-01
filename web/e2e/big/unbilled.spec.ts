import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer } from "./world";

// Months nobody billed. The answers are invented, so only the page is tried here.
test.setTimeout(300_000);
const expect = soon.configure({ timeout: 90_000 });
const club = (answer("GET", "http://x/v1/clubs", null, "administrator").body as { id: string; name: string }[])[0]!;
const first = ["Ada", "Noel", "Iris", "Theo", "Zara", "Paul", "Uma", "Leo"], last = ["Abara", "Hale", "Adeyemi", "Quint", "Rahman", "Bell", "Umar"];
const one = (n: number, month: string, left: boolean) => {
  const person = `${first[n % 8]} ${last[n % 7]}`, end = month.replace("-01", "-30");
  return { membership_id: `m-${month}-${n}`, month, joining_fee: false, club_id: club.id, account_id: `a-${n}`, payer: n % 5 ? person : "Grace Lin", person_id: `p-${n}`, person, plan: n % 3 ? "All Clubs Plus" : "Off Peak", ended_on: left ? end : null, from: month, to: end, amount_minor: n % 3 ? 12900 : 7900, currency: "USD", run_id: null, raised: [], large: false, cannot_bill: null };
};
const all = [...Array.from({ length: 12 }, (_, n) => one(n, "2026-09-01", true)), ...Array.from({ length: 5 }, (_, n) => one(n + 12, "2026-09-01", false)), ...Array.from({ length: 3 }, (_, n) => one(n + 20, "2026-10-01", false))];
const sum = (of: typeof all) => of.reduce((n, m) => n + m.amount_minor, 0);
const in_months = ["2026-09-01", "2026-10-01"].map((month) => { const its = all.filter((m) => m.month === month), left = its.filter((m) => m.ended_on); return { month, count: its.length, amount_minor: sum(its), ended: left.length, ended_minor: sum(left) }; });
const said = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
type Sent = { action: string; key?: string; body: { select: { ids: string[] }; set: { club_id: string; month: string; amounts: Record<string, number>; joining_fees: Record<string, number>; reason?: string }; dry_run?: boolean; mark?: string } };

async function months(page: Page, not_known: object[] = []): Promise<Sent[]> {
  const sent: Sent[] = [];
  await world(page, { role: "administrator" });
  await page.route("**/v1/billing/unbilled?*", (r) => { const month = new URL(r.request().url()).searchParams.get("month"), its = all.filter((m) => !month || m.month === month); return r.fulfill(said({ count: its.length, months: its, in_months, not_known })); });
  await page.route("**/v1/bulk/unbilled.*", (r) => {
    const body = r.request().postDataJSON() as Sent["body"], action = r.request().url().split("/").pop()!, its = all.filter((m) => body.select.ids.includes(m.membership_id));
    sent.push({ action, key: r.request().headers()["idempotency-key"], body });
    if (!body.dry_run) return r.fulfill(said({ job_id: "j1" }, 202));
    return r.fulfill(said({ count: its.length, can: its.length, cannot: [], mark: "mark-1", effect: [{ name: "Comes to", value: `$${(sum(its) / 100).toFixed(2)}` }, ...(action.endsWith("bill") ? [{ name: "What happens", value: "Each payer gets an invoice. No one is charged now" }] : [])], rows: its.slice(0, 5).map((m) => ({ id: m.membership_id, name: m.person, detail: m.plan, was: null, value: `$${(m.amount_minor / 100).toFixed(2)}`, note: null })) }));
  });
  await page.addInitScript((id) => localStorage.setItem("harbor-scopes", JSON.stringify([`club:${id}`])), club.id);
  await page.goto(`/unbilled?club=${club.id}`);
  return sent;
}

test("the first rows are there before the months are added up", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await months(page);
  let add = () => {};
  const added = new Promise<void>((done) => { add = done; });
  await page.route("**/v1/billing/unbilled?*", async (r) => {
    if (new URL(r.request().url()).searchParams.get("rows_only") === "true") return r.fulfill(said({ count: null, months: all.slice(0, 12), in_months: null, not_known: null }));
    await added;
    return r.fulfill(said({ count: all.length, months: all, in_months, not_known: [] }));
  });
  await page.reload();
  const rows = page.getByRole("grid").locator("[aria-rowindex]").filter({ hasText: "Sep 30, 2026" });
  await expect(rows).toHaveCount(12);
  await expect(page.getByText("Adding up all months.")).toBeVisible();
  await expect(page.getByText(/not billed, \$/)).toHaveCount(0);
  expect(await problems(page)).toEqual([]);
  add();
  await expect(page.getByText(/^20 not billed, \$/)).toBeVisible();
  await expect(page.getByText("Adding up all months.")).toHaveCount(0);
  await expect(rows).toHaveCount(12);
});

test("a month opens to the members who left, and one answer is given for all of them", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const sent = await months(page);
  await page.getByRole("list", { name: "Members who left" }).getByRole("link", { name: /^September 2026: 12 members who left/ }).click();
  await expect(page.getByRole("grid").locator("[aria-rowindex]").filter({ hasText: "Sep 30, 2026" })).toHaveCount(12);
  const rows = page.locator(".row:not(.wait)").filter({ has: page.locator(".pick") });
  await rows.nth(1).locator(".pick").click();
  await page.getByRole("button", { name: "Choose all 12" }).click();
  await page.getByRole("button", { name: "Don't bill", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Don't bill September 2026" }), left = all.slice(0, 12);
  // Nothing is asked of the server until there is a reason.
  await expect(dialog.getByRole("button", { name: "Don't bill", exact: true })).toBeDisabled();
  expect(sent).toHaveLength(0);
  await dialog.getByLabel("Reason").fill("The pool was closed");
  await dialog.getByRole("button", { name: "Don't bill 12 members" }).click();
  await expect(dialog).toHaveCount(0);
  const done = sent.filter((s) => !s.body.dry_run);
  expect(done).toHaveLength(1);
  expect(done[0]!.key).toBeTruthy();
  expect(done[0]!.action).toBe("unbilled.let-go");
  expect(done[0]!.body.mark).toBe("mark-1");
  expect(new Set(done[0]!.body.select.ids)).toEqual(new Set(left.map((m) => m.membership_id)));
  expect(done[0]!.body.set).toEqual({ club_id: club.id, month: "2026-09-01", amounts: Object.fromEntries(left.map((m) => [m.membership_id, m.amount_minor])), joining_fees: {}, reason: "The pool was closed" });
});

test("a search leaves nobody chosen who is not seen", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const sent = await months(page);
  await page.getByRole("link", { name: "September 2026", exact: true }).click();
  await page.getByLabel("Search months not billed").fill("ada");
  const seen = all.filter((m) => m.month === "2026-09-01" && `${m.person} ${m.payer} ${m.plan}`.toLowerCase().includes("ada"));
  const rows = page.locator(".row:not(.wait)").filter({ hasText: "Ada" });
  await expect(rows).toHaveCount(seen.length);
  await rows.first().locator(".pick").click();
  await page.getByRole("button", { name: `Choose all ${seen.length}` }).click();
  await page.getByRole("button", { name: "Bill", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: `Bill ${seen.length} members` }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(new Set(sent.at(-1)!.body.select.ids)).toEqual(new Set(seen.map((m) => m.membership_id)));
  expect(sent.at(-1)!.body.set.reason).toBeUndefined();
});

for (const width of [1440, 390]) test(`the months can be read at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await months(page);
  await expect(page.getByRole("list", { name: "Members who left" })).toBeVisible();
  expect(await problems(page)).toEqual([]);
});

for (const width of [1440, 390]) test(`members whose last billed day nobody knows are named with what the month would cost at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await months(page, [
    { membership_id: "u-1", club_id: "club-0-3", person_id: "p1", person: "Iris Moran", payer: "Iris Moran", plan: "One Club", starts_on: "2025-03-01", ends_on: "2026-09-30", month_minor: null, currency: "USD" },
    { membership_id: "u-2", club_id: "club-0-3", person_id: "p2", person: "Theo Lind", payer: "Marta Lind", plan: "All Clubs", starts_on: "2024-11-15", ends_on: null, month_minor: 12900, currency: "USD" },
  ]);
  const part = page.locator(".unbilled-unknown");
  await expect(part.getByRole("heading", { name: "Not known until when the other system billed" })).toBeVisible();
  await expect(part.getByRole("listitem")).toHaveCount(2);
  await expect(part.getByRole("listitem").nth(1)).toContainText("paid by Marta Lind");
  await expect(part.getByRole("listitem").nth(0)).not.toContainText("$");
  await expect(part.getByRole("listitem").nth(1)).toContainText("$129.00 for the month before tax");
  expect(await problems(page)).toEqual([]);
});
