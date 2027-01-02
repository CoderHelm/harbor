import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { clubs, regionRows } from "./world";

// One decision about the monthly billing of 250 clubs. The answers are invented.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const REFUSED = "Something changed at these clubs since you looked. Look at it again before you save it.";
type Asked = { clubs: string[]; bills: boolean; day?: number; hour?: number; also: string[]; seen?: string };

/** That day and hour of January on the clock of a club. */
const first = (day: number, hour: number, zone: string) => {
  const there = (hours: number) => new Date(Date.UTC(2027, 0, day, hours)), shown = Number(new Intl.DateTimeFormat("en-GB", { hour: "numeric", hourCycle: "h23", timeZone: zone }).format(there(12)));
  return there(hour + 12 - shown).toISOString();
};

/** What the server says: each eighth club has decided already, one is charged by another system, and two have no payment account. */
async function days(page: Page) {
  const asked: Asked[] = [], saved: Asked[] = [], kept = { refuse: false };
  const said = (body: Asked) => {
    const changes = [], left_out = [];
    for (const [n, c] of clubs.entries()) {
      if (!body.clubs.includes(c.id)) continue;
      const before = n % 8 === 3 ? { bills: true, day: 15, hour: 9 } : null;
      const why = n === 1 ? "other_system" : before && !body.also.includes("decided") ? "decided" : (n === 5 || n === 40) && body.bills && !body.also.includes("no_account") ? "no_account" : undefined;
      if (why) left_out.push({ club_id: c.id, club: c.name, why, before });
      else changes.push({ club_id: c.id, club: c.name, time_zone: c.time_zone, before, after: { bills: body.bills, day: body.day ?? 1, hour: body.hour ?? 6 }, first_at: body.bills ? first(body.day ?? 1, body.hour ?? 6, c.time_zone) : null, paused: n === 11, first_run: n === 2 });
    }
    return { changes, left_out, seen: JSON.stringify(body).length.toString() };
  };
  await page.route("**/v1/billing/by-itself**", async (route) => {
    const body = route.request().postDataJSON() as Asked, look = route.request().url().endsWith("/look");
    (look ? asked : saved).push(body);
    if (!look && kept.refuse) return route.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ type: "look_first", status: 409, detail: REFUSED }) });
    return route.fulfill({ json: said(body) });
  });
  return { asked, saved, kept };
}
const will = (page: Page) => page.getByRole("table", { name: "Clubs that will change" }).locator("tbody tr");
const noSideways = async (page: Page) => expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);

test("250 clubs are decided about in one save, after a look at each of them", async ({ page }) => {
  await world(page, { role: "administrator" });
  const { asked, saved } = await days(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/billing-setup");
  await page.getByRole("link", { name: "Monthly billing", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Monthly billing" })).toBeVisible();
  await page.getByLabel("Day of the month").fill("5");
  await page.getByLabel("Hour").selectOption("9");
  const decided = clubs.filter((_, n) => n % 8 === 3).length, first = clubs.length - decided - 3;
  await expect(page.getByRole("heading", { name: `${first} clubs will change` })).toBeVisible();
  expect(asked.at(-1)).toMatchObject({ bills: true, day: 5, hour: 9, also: [] });
  expect(asked.at(-1)!.clubs).toHaveLength(clubs.length);
  await expect(will(page)).toHaveCount(8);
  await expect(will(page).first()).toContainText(/Not decided.*The 5th at 9:00.AM.*Jan 5, 2027/);
  await expect(page.getByText("A person starts the first run after the move.")).toBeVisible();
  expect(await problems(page)).toEqual([]);
  await noSideways(page);
  // Each field is wide enough for what stands in it, and nothing lies over the table.
  for (const field of ["Day of the month", "Hour"]) expect((await page.getByLabel(field).boundingBox())!.width).toBeGreaterThan(120);
  await page.screenshot({ path: "shots/billing-days-1440.png", fullPage: true });

  // Who is left out is named under each reason. Another system's clubs have no tick.
  const left = page.getByRole("list", { name: "Left out" });
  await left.getByRole("button", { name: /^No payment account is on/ }).click();
  await expect(left.getByRole("list", { name: "No payment account is on" }).getByRole("listitem")).toHaveCount(2);
  await expect(left.getByRole("checkbox")).toHaveCount(2);
  await left.getByRole("checkbox", { name: /^Decided otherwise already/ }).check();
  await expect(page.getByRole("heading", { name: `${first + decided} clubs will change` })).toBeVisible();
  await page.getByRole("button", { name: `Show all ${first + decided}` }).click();
  await expect(will(page)).toHaveCount(first + decided);
  await expect(will(page).filter({ hasText: "The 15th at 9:00" })).toHaveCount(decided);
  expect(await problems(page)).toEqual([]);
  await page.screenshot({ path: "shots/billing-days-all-1440.png", fullPage: true });
  await page.getByRole("button", { name: `Save for ${first + decided} clubs` }).click();
  await expect(page.getByText(`Saved for ${first + decided} clubs.`)).toBeVisible();
  expect(saved).toHaveLength(1);
  expect(saved[0]).toMatchObject({ day: 5, hour: 9, also: ["decided"], seen: expect.any(String) });
});

test("a region and single clubs are chosen by name, and a person can start each month", async ({ page }) => {
  await world(page, { role: "administrator" });
  const { asked } = await days(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/billing-setup/days");
  await page.getByRole("checkbox", { name: "All clubs" }).uncheck();
  await expect(page.getByText("Choose at least one club.")).toBeVisible();
  await page.getByLabel("These clubs and regions").click();
  await page.keyboard.type("midwest");
  await page.getByRole("option", { name: /Midwest/ }).click();
  await page.keyboard.type("quayside");
  await page.getByRole("option", { name: "Tidewater Quayside", exact: true }).click();
  await page.getByRole("button", { name: "Done" }).click();
  const chosen = [...regionRows[3]!.clubs, clubs.find((c) => c.name === "Tidewater Quayside")!.id].toSorted();
  await expect(page.getByText(`${chosen.length} clubs in all`)).toBeVisible();
  await expect.poll(() => asked.at(-1)?.clubs).toEqual(chosen);
  await expect(will(page).first()).toBeVisible();
  await noSideways(page);
  expect(await problems(page)).toEqual([]);
  await page.screenshot({ path: "shots/billing-days-390.png", fullPage: true });
  await page.setViewportSize({ width: 1024, height: 900 });
  await noSideways(page);
  await page.screenshot({ path: "shots/billing-days-1024.png", fullPage: true });
  await page.getByRole("radio", { name: "A person starts the billing" }).check();
  await expect(page.getByLabel("Day of the month")).toHaveCount(0);
  await expect(will(page).first()).toContainText("A person starts it");
  await expect(page.getByText("First billing")).toHaveCount(0);
  expect(asked.at(-1)).not.toHaveProperty("day");
});

test("what is not looked at is not saved", async ({ page }) => {
  await world(page, { role: "administrator" });
  const { saved, kept } = await days(page);
  await page.goto("/billing-setup/days");
  const save = page.getByRole("button", { name: /^Save/ });
  await expect(save).toBeEnabled();
  await page.getByLabel("Day of the month").fill("31");
  await expect(page.getByText("From 1 to 28.", { exact: true })).toBeVisible();
  await expect(save).toBeDisabled();
  await page.getByLabel("Day of the month").fill("7");
  await expect(save).toBeEnabled();
  // Somebody else was faster: the page says so, and looks again.
  kept.refuse = true;
  await save.click();
  await expect(page.getByText(REFUSED)).toBeVisible();
  expect(saved).toHaveLength(1);
});

test("whoever may not decide sees no button and no form", async ({ page }) => {
  await world(page, { role: "finance" });
  await days(page);
  await page.goto("/billing-setup");
  await expect(page.getByRole("heading", { level: 1, name: "Billing setup" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Monthly billing", exact: true })).toHaveCount(0);
  await page.goto("/billing-setup/days");
  await expect(page.getByText("You cannot change this")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Save/ })).toHaveCount(0);
});
