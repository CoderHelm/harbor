import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer } from "./world";

test.setTimeout(120_000);
const expect = soon.configure({ timeout: 30_000 });
const refused = { status: 503, json: { error: { code: "busy", message: "Harbor is busy. Try again." } } };
const onlyOne = async (page: Page) => {
  const [first] = answer("GET", "http://x/v1/clubs", null, "administrator").body as object[];
  await page.route("**/v1/clubs", (r) => r.fulfill({ json: [first] }));
};

test("a search that did not work says so, and never that nobody was found", async ({ page }) => {
  let works = false;
  await world(page);
  await page.route((u) => u.pathname === "/v1/people" && u.searchParams.has("search"), (r) => r.fulfill(works ? { json: { people: [{ id: "p-1", first_name: "Ada", last_name: "Abara", email: "ada@example.com", status: "active" }], next: null } } : refused));
  await page.goto("/members");
  await page.getByRole("button", { name: "Search members and pages" }).click();
  const box = page.getByRole("combobox", { name: "Find a member or a page" });
  await box.fill("ada");
  const said = page.getByRole("alert").filter({ hasText: "Members could not be searched." });
  await expect(said).toBeVisible();
  await expect(page.getByText(/^Nothing matches/)).toHaveCount(0);
  expect(await problems(page)).toEqual([]);
  works = true;
  await said.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("option").filter({ hasText: "Ada" }).first()).toBeVisible();
  await expect(said).toHaveCount(0);
  await expect(box).toBeFocused();
});

test("somebody with one club is not asked which club", async ({ page }) => {
  await world(page, { role: "administrator" });
  await onlyOne(page);
  await page.goto("/documents");
  await expect(page.getByRole("link", { name: "Ada Abara" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Choose a club" })).toHaveCount(0);
});

for (const width of [1440, 390]) test(`one of 250 clubs is found by typing, the last ones first, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page, { role: "administrator" });
  await page.addInitScript(() => localStorage.setItem("harbor-scopes", JSON.stringify(["region:region-0", "club:club-0-3"])));
  await page.goto("/documents");
  const rows = page.getByRole("table", { name: "Clubs" }).locator("tbody tr");
  await expect(rows).toHaveCount(10);
  await expect(rows.first()).toContainText("Tidewater North Shore");
  await expect(page.getByText("240 more. Type a few letters.")).toBeVisible();
  expect(await problems(page)).toEqual([]);
  const find = page.getByRole("searchbox", { name: "Find a club" });
  await find.fill("nothing like it");
  await expect(page.getByText("No club by that name.")).toBeVisible();
  await find.fill("chicago orch");
  await expect(rows).toHaveCount(1);
  await find.press("Enter");
  await expect(page.getByRole("link", { name: "Ada Abara" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 })).toBeFocused();
});

for (const width of [1440, 1024, 390]) test(`a class that needs cover is given to somebody from its row, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page);
  let given: unknown;
  await page.route("**/v1/cover/*/take", (r) => { given = r.request().postDataJSON(); return r.fulfill({ json: { taken_by: "Alba Okafor" } }); });
  await page.goto("/coaches/cover");
  const row = page.locator(".row").filter({ hasText: width === 390 ? "3 free" : "and 2 more" }).first();
  await expect(row).toBeVisible();
  await expect(row.getByRole("button")).toHaveCount(0);
  // All clubs have the same first word. It is left out, and the whole name shows on hover.
  if (width !== 390) await expect(row.locator("[data-col=club] [title^='Tidewater ']")).not.toContainText("Tidewater");
  await row.locator(".lead a").click();
  const panel = page.locator(".panel"), who = panel.getByLabel("Who teaches it");
  await expect(who.locator("option")).toHaveCount(3);
  await expect(panel.getByRole("button", { name: "Not needed" })).toBeInViewport({ ratio: 1 });
  await page.waitForTimeout(300);
  expect(await problems(page)).toEqual([]);
  const second = await who.locator("option").nth(1).getAttribute("value");
  await who.selectOption(second!);
  await panel.getByRole("button", { name: "Give them the class" }).click();
  await expect(page.getByText(/^Alba Okafor teaches /)).toBeVisible();
  expect(given).toEqual({ instructor_id: second });
  await expect(panel).toHaveCount(0);
});

test("a class that nobody can take leads to the class itself", async ({ page }) => {
  await world(page);
  await page.goto("/coaches/cover");
  await page.locator(".row").filter({ hasText: "Nobody" }).first().locator(".lead a").click();
  const panel = page.locator(".panel");
  await expect(panel).toContainText("Nobody who is qualified is free then.");
  await expect(panel.getByRole("link", { name: "Open the class" }).last()).toHaveAttribute("href", /\/schedule\?day=2026-12-\d\d&class=/);
  await page.keyboard.press("Escape");
  const settled = page.getByRole("radio", { name: "Settled" });
  await settled.click();
  await expect(settled).toBeChecked();
  await expect(settled).toBeFocused();
  await expect(page.getByRole("columnheader", { name: "Teaches it" })).toBeVisible();
});

test("the titles of Coaches and Approvals stay where they are from view to view", async ({ page }) => {
  await world(page, { role: "administrator" });
  for (const views of [["/coaches", "/coaches/cover", "/coaches/pay"], ["/changes", "/changes/releases", "/changes/calendar"]]) {
    const seen = new Set<string>();
    for (const to of views) {
      await page.goto(to);
      const h1 = page.getByRole("heading", { level: 1 }), first = page.locator(".view-line a").first();
      await expect(h1).toBeVisible();
      const [a, b] = [(await h1.boundingBox())!, (await first.boundingBox())!];
      seen.add([await h1.textContent(), a.x, a.y, b.x, b.y].map((n) => (typeof n === "number" ? Math.round(n) : n)).join());
    }
    expect([...seen]).toHaveLength(1);
  }
});

test("who cannot see the hours of coaches gets the page that says it", async ({ page }) => {
  await world(page, { role: "front-desk" });
  await page.goto("/coaches/pay");
  await expect(page.getByRole("heading", { level: 1, name: "You cannot see this page" })).toBeVisible();
  await expect(page.getByLabel("From")).toHaveCount(0);
});

test("the buttons of a long form stay in sight", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 700 });
  await world(page, { role: "administrator", at: "club-0-3" });
  await page.goto("/schedule-setup?edit=new");
  const dialog = page.getByRole("dialog", { name: "Add a class type" });
  await expect(dialog.getByRole("button", { name: "Add class type" })).toBeInViewport({ ratio: 1 });
  for (const name of ["Booking", "Who may come", "More"]) await expect(dialog.getByRole("heading", { name, exact: true })).toBeVisible();
});

test("roles are beside each other before anybody chooses", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/settings/roles/compare");
  await expect(page.getByRole("columnheader")).toHaveCount(3);
});
