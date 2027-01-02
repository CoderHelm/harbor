import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { person } from "./world";

const rows = (page: Page) => page.locator(".log tbody tr");
const box = (page: Page) => page.getByRole("searchbox", { name: "Ask who did something" });

test.use({ timezoneId: "America/New_York" });

test("a question is answered, and what was understood stands in the filters", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/activity");
  await expect(rows(page)).toHaveCount(10);
  await box(page).fill("who froze Mateo Abara's membership");
  await box(page).press("Enter");
  await expect(page.getByRole("status", { name: "Answer" })).toContainText(/Jo Ek, on Dec 23, 5:31\sPM/);
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page)).toContainText("Reason: Knee operation");
  const filters = page.getByRole("group", { name: "Filters" });
  await expect(filters.getByRole("button", { name: "What Memberships frozen" })).toBeVisible();
  await expect(filters.getByRole("button", { name: "Member Mateo Abara" })).toBeVisible();
  // Changed by hand, the list follows and the answer to the question goes.
  await filters.getByRole("button", { name: "Remove What" }).click();
  await expect(rows(page)).toHaveCount(3);
  await expect(page.getByRole("status", { name: "Answer" })).toHaveCount(0);
  await page.goBack();
  await expect(rows(page)).toHaveCount(1);
  expect(await problems(page)).toEqual([]);
});

test("a name that fits several is asked about, and words nobody understood are said", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/activity?q=who+changed+Priya");
  const answer = page.getByRole("status", { name: "Answer" });
  await expect(answer).toContainText("Who is “Priya”?");
  await expect(rows(page)).toHaveCount(0);
  await expect(answer.getByRole("listitem")).toHaveCount(5);
  await expect(answer.getByRole("listitem").nth(1)).toHaveText("Priya Shah Front desk at Tidewater Harbourpshah@tidewater.example.com");
  await answer.getByRole("button").first().click();
  await expect(page).toHaveURL(/\/activity\?subject_id=staff-/);
  await expect(box(page)).toHaveValue("");
  await box(page).fill("flurble");
  await page.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(answer).toContainText("Harbor didn't understand “flurble”");
});

test("one line that stands for many opens", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/activity");
  await page.getByRole("button", { name: "Show all 214" }).click();
  await expect(page.locator(".log tr.inner:not(.whole-row)")).toHaveCount(50);
  await page.getByRole("button", { name: "Show more" }).first().click();
  await expect(page.locator(".log tr.inner:not(.whole-row)")).toHaveCount(100);
  await page.getByRole("button", { name: "Close", exact: true }).click();
  await expect(page.locator(".log tr.inner")).toHaveCount(0);
});

test("one of thousands who work here is found by typing", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/activity");
  await page.getByRole("button", { name: "Filter" }).click();
  await page.getByRole("button", { name: "Who did it" }).click();
  await page.getByRole("dialog", { name: "Add a filter" }).getByRole("button", { name: "Who did it" }).click();
  await page.keyboard.type("grace");
  await page.getByRole("option", { name: /Grace/ }).first().click();
  await expect(page).toHaveURL(/by=staff-/);
  await expect(page.getByRole("button", { name: /^Who did it .*Grace/ })).toBeVisible();
});

test("the history of a role stands on its page for those who can see Activity", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/settings/roles/role-desk");
  const history = page.locator(".section").filter({ has: page.getByRole("heading", { name: "History" }) });
  await expect(history.getByRole("row", { name: /Changed the role Front desk/ })).toBeVisible();
  // It is about this role already, so its name is no link to where you are.
  await expect(history.getByRole("link", { name: "Front desk" })).toHaveCount(0);
  await history.getByRole("link", { name: "See all" }).click();
  await expect(page).toHaveURL(/\/activity\?subject_id=role-desk/);
});

test("the front desk sees nothing of it", async ({ page }) => {
  const asked: string[] = [];
  page.on("request", (r) => { if (r.url().includes("/v1/audit-log")) asked.push(r.url()); });
  await world(page, { role: "front-desk" });
  const theirs = Array.from({ length: 2000 }, (_, n) => person(n)).find((p) => p.club_id === "club-0-3")!;
  await page.goto(`/members/${theirs.id}/history`);
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  await expect(page.getByRole("link", { name: "See all activity" })).toHaveCount(0);
  await page.goto("/activity");
  await expect(rows(page)).toHaveCount(0);
  await expect(box(page)).toHaveCount(0);
  expect(asked).toEqual([]);
});

for (const width of [390, 1440, 2560]) test(`activity fits at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 1000 });
  await world(page, { role: "administrator" });
  await page.goto("/activity?q=who+froze+Mateo+Abara%27s+membership");
  await expect(rows(page)).toHaveCount(1);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
  await page.goto("/activity");
  await expect(rows(page)).toHaveCount(10);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
  expect(await problems(page)).toEqual([]);
});

const whens = (page: Page) => rows(page).locator("td:first-child").allInnerTexts().then((all) => all.map((t) => t.replaceAll(/\s+/g, " ")));

test.describe("somebody in Amsterdam", () => {
  test.use({ timezoneId: "Europe/Amsterdam" });

  test("a list over clubs in several zones has one clock, and the one of a club its own", async ({ page }) => {
    await world(page, { role: "administrator" });
    await page.goto("/activity");
    await expect(page.getByRole("columnheader", { name: "When, GMT+1" })).toBeVisible();
    // Newest first, and no line is told by another clock than the one before it.
    await expect.poll(() => whens(page)).toEqual(["11:31 PM", "10:44 PM", "9:57 PM", "9:10 PM", "8:23 PM", "Dec 22, 7:36 PM", "Dec 22, 6:49 PM", "Dec 22, 6:02 PM", "Dec 18, 2025, 5:15 PM", "Dec 17, 2025, 4:28 PM"]);
    await page.goto("/activity?club_id=club-0-3");
    await expect(page.getByRole("columnheader", { name: "When, EST" })).toBeVisible();
    await expect.poll(async () => (await whens(page))[0]).toBe("5:31 PM");
    await page.goto("/activity?q=who+froze+Mateo+Abara%27s+membership");
    await expect(page.getByRole("status", { name: "Answer" })).toContainText(/Jo Ek, on Dec 23, 11:31\sPM/);
  });
});
