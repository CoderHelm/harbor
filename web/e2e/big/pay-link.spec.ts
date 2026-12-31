import { expect, test } from "@playwright/test";

const due = { club: "Tidewater Harbour", what: "pay", kind: "card", state: "new", url: null, words: null, amount_minor: 25800, currency: "USD" };

test("a payer sees which days they pay for", async ({ page }) => {
  let days = [{ from: "2026-11-01", to: "2026-12-31" }];
  await page.route("**/v1/method-links/read", (route) => route.fulfill({ json: { ...due, days } }));
  await page.goto("/pay#a-secret");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Pay $258.00");
  await expect(page.getByText("This is what you owe Tidewater Harbour today. It includes your bill for November 1 to December 31, 2026.")).toBeVisible();
  // A fee is not for any days.
  days = [];
  await page.goto("/");
  await page.goto("/pay#a-secret");
  await expect(page.getByText("This is what you owe Tidewater Harbour today.", { exact: true })).toBeVisible();
});
