import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { answer } from "./world";
import { world } from "./open";

// What a club does is told by its own clock, also to somebody whose device is a day ahead. The answers are invented.
test.setTimeout(120_000);
const expect = soon.configure({ timeout: 30_000 });
const club_id = "club-0-0";
// Five in the evening of December 17 in New York, and eight in the evening of December 1.
const last = "2026-12-17T22:00:00Z", at = "2026-12-02T01:00:00Z";
const failure = { payment_id: "pay-1", club_id, payer: "Ada Moss", person_id: "p1", account_id: "acc-1", amount_minor: 12_900, currency: "USD", kind: "dispute", code: "10.4", cause: "disputed", next: "stop", happened_at: at, answer_by: last, to_answer: true, held: true, waits_long: false, to_say: "The bank asked for the money back.", method: "Visa ending 4242" };

async function disputed(page: Page) {
  await world(page, { role: "administrator" });
  await page.route("**/v1/billing/failures?*", (r) => r.fulfill({ json: [failure] }));
  for (const none of ["billing/notices", "billing/paid-there", "billing/unseen"]) await page.route(`**/v1/${none}*`, (r) => r.fulfill({ json: [] }));
  await page.route("**/v1/payments/pay-1", (r) => {
    const its = answer("GET", "/v1/payments/pay-1", null, "administrator").body as object;
    return r.fulfill({ json: { ...its, club_id, payer: "Ada Moss", amount_minor: 12_900, taken_minor: 12_900, refunded_minor: 1000, currency: "USD", state: "paid", standing: "disputed", created_at: at, refunds: [{ id: "back-1", amount_minor: 1000, state: "done", reason: "Closed for a day", by: "Jo Ek", created_at: at }], disputes: [{ id: "dispute-1", amount_minor: 11_900, state: "open", reason: null, created_at: at }] } });
  });
}
const list = (page: Page) => page.getByLabel("Payments to decide on");

for (const [timezoneId, away] of [["Pacific/Auckland", true], ["America/New_York", false]] as const) test.describe(`on a device in ${timezoneId}`, () => {
  test.use({ timezoneId });

  test("a dispute has to be answered by the day at the club", async ({ page }) => {
    await disputed(page);
    await page.goto("/owed?filter=decide");
    await expect(list(page).getByText("Dec 17, 2026", { exact: true })).toBeVisible();
    // The zone is named only to whoever has another clock.
    await expect(list(page).getByText(/^5:00\sPM EST$/)).toHaveCount(away ? 1 : 0);
    await expect(list(page).getByText("Dec 1, 2026")).toBeVisible();
    expect(await problems(page)).toEqual([]);

    await list(page).getByRole("button", { name: /^Ada Moss/ }).click();
    const fact = (name: string) => page.locator("dt", { hasText: new RegExp(`^${name}$`) }).locator("xpath=following-sibling::dd[1]");
    await expect(fact("Answer by")).toHaveText(away ? /^Dec 17, 5:00\sPM EST$/ : /^Dec 17, 5:00\sPM$/);
    await expect(fact("When")).toHaveText(/^Dec 1, 8:00\sPM$/);
    // Given back, and disputed.
    await expect(page.locator("dt", { hasText: /^Dec 1, 2026$/ })).toHaveCount(2);
    expect(await problems(page)).toEqual([]);
  });

  test("a phone names the same day and zone in one line", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await disputed(page);
    await page.goto("/owed?filter=decide");
    await expect(list(page).getByText(away ? /answer by Dec 17, 2026, 5:00\sPM EST$/ : /answer by Dec 17, 2026$/).filter({ visible: true }).first()).toBeVisible();
    expect(await problems(page)).toEqual([]);
  });
});
