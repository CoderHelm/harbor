import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer, person, type Role } from "./world";

const who = (fits: (p: ReturnType<typeof person>) => boolean) => { for (let i = 100; ; i++) { const p = person(i); if (p.age > 30 && fits(p)) return p; } };
const open = async (page: Page, p: ReturnType<typeof person>, role: Role = "administrator") => {
  await world(page, { role });
  await page.goto(`/members/${p.id}`);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(p.name);
};
const main = (page: Page) => page.locator(".top .button.main");

test("the black button is what somebody needs next", async ({ page }) => {
  const owes = who((p) => p.owes_minor > 0 && p.status === "active");
  await open(page, owes);
  await expect(main(page)).toHaveText("Take payment");
  // It is there once, and beside the amount it is for.
  await expect(page.getByRole("button", { name: "Take payment" })).toHaveCount(1);
  await expect(page.getByRole("region", { name: "Needs attention" })).toContainText("Owes ");
  await main(page).click();
  await expect(page.getByRole("dialog")).toBeVisible();

  await page.goto(`/members/${who((p) => p.status === "ended" && !p.owes_minor).id}`);
  await expect(main(page)).toHaveText("Renew");
  await expect(page.locator(".standing")).toContainText("Membership ended");
  await main(page).click();
  await expect(page).toHaveURL(/\/members\/join\?person=p\d+$/);

  await page.goto(`/members/${who((p) => p.status === "frozen" && !p.owes_minor).id}`);
  await expect(main(page)).toHaveText("End the freeze");
  await expect(page.getByRole("button", { name: "End the freeze" })).toHaveCount(1);
  await expect(page.locator(".facts")).toContainText("on Jan 1, 2027Freeze fee");
  await main(page).click();
  await expect(page.getByRole("dialog", { name: "End the freeze" })).toBeVisible();

  await page.goto(`/members/${who((p) => p.status === "active" && !p.owes_minor).id}`);
  await expect(main(page)).toHaveText("Book");
  await main(page).click();
  await expect(page.getByRole("menuitem")).toHaveText([/^A class/, /^Time with a coach/]);
  await page.getByRole("menuitem", { name: /^Time with a coach/ }).click();
  await expect(page.getByRole("dialog", { name: /^Time with a coach for/ })).toBeVisible();
});

test("the payments of a member have their own button, and only one", async ({ page }) => {
  await open(page, who((p) => p.owes_minor > 0 && p.status === "active"));
  await page.getByRole("link", { name: "Payments", exact: true }).click();
  await expect(page.getByRole("button", { name: "Take payment" })).toHaveCount(1);
});

test("whoever may not take payments is not offered it", async ({ page }) => {
  await open(page, who((p) => p.owes_minor > 0 && p.status === "active" && p.club_id === "club-0-3"), "front-desk");
  await expect(main(page)).toHaveText("Book");
  await expect(page.getByRole("button", { name: "Take payment" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Change plan" })).toHaveCount(0);
});

test("the front desk has the pages of its work, and what the one in front of them owes", async ({ page }) => {
  await open(page, who((p) => p.owes_minor > 0 && p.status === "active" && p.club_id === "club-0-3"), "front-desk");
  await expect(page.getByRole("navigation", { name: "Menu" }).getByRole("link")).toHaveText(["Front desk", "Check-ins", "Sales", "Stock", "Calendar", "Members", "Signatures"]);
  await expect(page.getByRole("region", { name: "Needs attention" })).toContainText("Owes ");
  await expect(page.getByRole("link", { name: "Payments", exact: true })).toBeVisible();
  // Who owes in the whole club is not theirs to look through.
  await page.goto("/members");
  await expect(page.getByRole("navigation", { name: "Views" }).getByRole("link")).toHaveText(["All", "Frozen", "Leaving soon"]);
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.locator(".row .late")).toHaveCount(0);
});

test("money that waits is said where the credit would stand, and in no sum", async ({ page }) => {
  const kind = {
    code: "ordinary", name: "Ordinary", fee_minor: 0, fee_once: false, counts: false, own_year: false, notice_days: 0, begins_with_month: false, not_first_days: 0, not_while_owing: false,
    not_after_notice: false, back_days: 0, extends_commitment: false, rule_id: "rule-freeze", rule: "Freezes", why: "This is the rule of every club.", first_day: "2026-12-24", on: "2026-12-24", shortest: "2026-12-24",
  };
  await open(page, who((p) => p.status === "active" && !p.owes_minor));
  await page.route(/\/v1\/memberships\/[^/]+\/freezes(\?|$)/, (route) => route.fulfill({ json: [kind] }));
  await page.route(/\/v1\/memberships\/[^/]+\/changes\/preview$/, async (route) => {
    const said = answer("POST", route.request().url(), route.request().postData(), "administrator").body as { held_back: unknown };
    said.held_back = [
      { waits_for: "dispute", amount_minor: 722, text: "7.22 USD back for days already billed, once the dispute is settled." },
      { waits_for: "answer", amount_minor: -150, text: "1.50 USD more for days already billed, once the payment has an answer." },
      { waits_for: "other_club", amount_minor: 300, text: "3.00 USD back for days already billed at Tidewater South. Harbor doesn't give this back by itself. Open Payments, then choose More, Give credit.", person_id: "p7" },
      { waits_for: "other_club", text: "Days billed in EUR at Tidewater Lakes are settled there." },
    ];
    await route.fulfill({ json: said });
  });
  await page.getByRole("button", { name: "Freeze", exact: true }).click();
  const facts = page.getByRole("dialog").locator(".effect");
  await expect(facts).toContainText("Back later$7.22 back for days already billed, once the dispute is settled.");
  await expect(facts).toContainText("More later$1.50 more for days already billed, once the payment has an answer.");
  await expect(facts).toContainText("Back later$3.00 back for days already billed at Tidewater South.");
  await expect(facts.getByRole("link")).toHaveAttribute("href", "/members/p7/payments");
  await expect(facts).toContainText("Other clubDays billed in EUR at Tidewater Lakes are settled there.");
  await expect(facts).not.toContainText("next bill");
  expect(await problems(page)).toEqual([]);
});

test("what is done to a membership are buttons, and the rest is in groups", async ({ page }) => {
  await open(page, who((p) => p.status === "active" && !p.owes_minor && Boolean(p.company)));
  for (const name of ["Freeze", "Change plan", "End"]) await expect(page.getByRole("button", { name, exact: true })).toBeVisible();
  await page.getByRole("button", { name: "More changes to this membership" }).click();
  await expect(page.locator(".menu > p")).toHaveText(["Membership", "Price", "Payer", "People"]);
  expect(await problems(page)).toEqual([]);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Edit details" }).click();
  await expect(page.getByRole("dialog", { name: /^Edit / })).toBeVisible();
});

test("the next payment is what this payer pays, and the company's part stands below", async ({ page }) => {
  await open(page, who((p) => p.status === "active" && Boolean(p.company) && p.currency === "USD"));
  await expect(page.locator(".facts > div", { hasText: "Next payment" })).toHaveText(/^Next payment\$[\d,.]+ on Jan 1, 2027Saltmarsh Logistics pays \$[\d,.]+$/);
});

test("what is closed is named, with what to ask for", async ({ page }) => {
  await open(page, who((p) => p.why === "closed" && p.status === "active"));
  await expect(page.getByRole("region", { name: "Needs attention" })).toContainText("The bank account is closed. Ask for another card or account.");
});

test("the next three bookings lead to all of them", async ({ page }) => {
  await open(page, who((p) => p.status === "active"));
  const next = page.locator(".section", { has: page.getByRole("heading", { name: "Next bookings" }) });
  await expect(next.locator("tbody tr")).toHaveCount(3);
  await next.getByRole("link", { name: "All bookings" }).click();
  await expect(page).toHaveURL(/\/bookings$/);
});

test("the household opens from the overview", async ({ page }) => {
  await open(page, who((p) => p.status === "active"));
  await page.getByRole("link", { name: "Open the household" }).click();
  await expect(page.getByRole("heading", { name: "Who may do what" })).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Member", exact: true }).getByRole("link", { name: "Overview", exact: true })).toHaveAttribute("aria-current", "page");
});

test("the page fits every screen", async ({ page }) => {
  await open(page, who((p) => p.owes_minor > 0 && p.status === "leaving"));
  for (const width of [2560, 1440, 1024, 390]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `at ${width}`).toBeLessThanOrEqual(0);
    expect(await problems(page)).toEqual([]);
  }
});
