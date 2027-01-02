import { expect, type Page, test } from "@playwright/test";
import type { components } from "../../src/schema";
import { club, openClub, setup } from "../full-club";
import { problems } from "../readable";

type S = components["schemas"];
const rooms = (n: number) => setup.spaces.slice(0, n).map((s) => ({ id: s.id, name: s.name }));
const way = (n: number, more: Partial<S["ClosureConflict"]> = {}): S["ClosureConflict"] => ({ id: `way-${n}`, kind: "session", name: "Morning Flow", space_id: setup.spaces[0]!.id, space: setup.spaces[0]!.name, starts_local: `2027-01-${18 + n}T06:30`, minutes: 45, setup_minutes: 0, turnover_minutes: 10, people: 14, cannot: null, ...more });
const ways = [way(0), way(1), way(2, { id: "rental", kind: "rental", name: "Harbour Choir", people: 0, turnover_minutes: 0, cannot: "A rental is cancelled where it was asked for." })];
const closure = (more: Partial<S["Closure"]> = {}): S["Closure"] => ({ id: "clean", club_id: club, kind: "upkeep", kind_name: "Upkeep", title: "Deep clean", weekdays: [1, 2, 3, 4, 5, 6, 7], at_time: "06:00", minutes: 60, starts_on: "2027-01-04", ends_on: null, setup_minutes: null, turnover_minutes: null, rooms: rooms(12), next_on: "2027-01-14", ahead: 941, missed: 3, in_the_way: ways, version: 4, ...more });

/** A club with these closures, which answers a look and a change and keeps what was sent. */
async function open(page: Page, its: S["Closure"][], said: Partial<S["ClosureResult"]> = {}) {
  await openClub(page);
  const sent: Record<string, unknown>[] = [];
  const look: S["ClosureResult"] = { closure: null, closed: 1005, opened: 0, missed: 3, days: 84, classes: 2, bookings: 0, rentals: 1, others: 0, can_cancel: 2, people: 27, in_the_way: ways, job_id: null, ...said };
  await page.route("**/v1/schedule/closures**", (route) => {
    const r = route.request();
    if (r.method() === "GET") return route.fulfill({ json: its });
    const body = r.postDataJSON() as Record<string, unknown>;
    sent.push(body);
    return route.fulfill({ json: body["dry_run"] ? look : { ...look, closure: closure(), job_id: body["cancel"] ? "job-1" : null } });
  });
  return sent;
}
const sizes = async (page: Page, name: string) => {
  for (const [scheme, widths] of [["light", [390, 1024, 1440, 1728, 2560]], ["dark", [390, 1440]]] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    for (const width of widths) {
      await page.setViewportSize({ width, height: 1000 });
      await page.screenshot({ path: `shots/${name}-${scheme}-${width}.png` });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    }
    expect.soft(await problems(page), scheme).toEqual([]);
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1440, height: 1000 });
};

test("every room closes each week, and what is in the way is cancelled only when it is chosen", async ({ page }) => {
  test.setTimeout(90_000);
  const sent = await open(page, []);
  await page.goto("/closures");
  await page.getByRole("button", { name: "Close a room" }).first().click();
  const form = page.getByRole("dialog", { name: "Close a room" });
  await form.getByRole("button", { name: `Choose all ${setup.spaces.length}` }).click();
  await form.getByLabel("Purpose").fill("Deep clean");
  await form.getByRole("radio", { name: "Every week" }).check();
  await form.getByLabel("From").fill("06:00");
  await form.getByLabel("Until").fill("07:00");
  await expect(form).toContainText("1,005 dates are closed now, and one more week each week.");
  await expect(form).toContainText("3 dates cannot be closed yet. In the way: 2 classes and 1 rental.");
  await expect(form.getByRole("link", { name: "Harbour Choir" })).toHaveAttribute("href", "/closures/requests");
  await expect(form).toContainText("27 people get a message with your reason.");
  await sizes(page, "closures-form");
  await page.screenshot({ path: "shots/closures-form-top.png" });

  const save = form.getByRole("button", { name: "Close rooms" });
  await expect(save).toBeEnabled();
  await form.getByRole("radio", { name: /^Cancel 2 of them/ }).check();
  await expect(save).toBeDisabled();
  await form.getByRole("textbox", { name: "Reason" }).fill("The floor is being cleaned");
  await save.click();
  await expect(form).toHaveCount(0);
  await expect(page.getByText(/Deep clean is saved\. What is in the way is being cancelled/).first()).toBeVisible();
  expect(sent.slice(0, -1).every((b) => b["dry_run"] === true && b["cancel"] === false)).toBe(true);
  expect(sent.at(-1)).toMatchObject({ dry_run: false, cancel: true, reason: "The floor is being cleaned", at_time: "06:00", minutes: 60, weekdays: [3], starts_on: "2027-01-13", ends_on: null });
  expect((sent.at(-1)!["space_ids"] as string[]).length).toBe(setup.spaces.length);
});

test("a closure is one line, and says which dates could not be closed", async ({ page }) => {
  const sent = await open(page, [closure(), closure({ id: "snow", title: "Snow", weekdays: [], at_time: "00:00", minutes: 1440, starts_on: "2027-01-20", next_on: "2027-01-20", ahead: 1, missed: 0, in_the_way: [], rooms: rooms(1) })], { closed: 0, opened: 941, missed: 0, classes: 0, rentals: 0, can_cancel: 0, people: 0, in_the_way: [] });
  await page.goto("/closures");
  const list = page.getByRole("table", { name: "Closed rooms" });
  await expect(list.getByRole("row").filter({ hasText: "Deep clean" })).toContainText("3 dates not closed");
  await expect(list.getByRole("row").filter({ hasText: "Snow" })).toContainText("All day");
  await sizes(page, "closures-list");
  await list.getByRole("button", { name: "Deep clean" }).click();
  const one = page.getByRole("dialog", { name: "Deep clean" });
  await expect(one).toContainText("3 dates could not be closed");
  await sizes(page, "closures-one");

  await one.getByRole("button", { name: "End it" }).click();
  const end = page.getByRole("dialog", { name: "End Deep clean" });
  await expect(end).toContainText("941 dates are open again");
  await end.getByRole("button", { name: "End it" }).click();
  await expect(end).toHaveCount(0);
  expect(sent.at(-1)).toMatchObject({ dry_run: false, cancel: false, from: "2027-01-13", ends_on: "2027-01-13" });
});

test("a closure is changed from a day on", async ({ page }) => {
  const sent = await open(page, [closure()]);
  await page.goto("/closures");
  await page.getByRole("button", { name: "Deep clean" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Change" }).click();
  const form = page.getByRole("dialog", { name: "Change Deep clean" });
  await expect(form.getByLabel("Change from")).toHaveValue(/2027/);
  await form.getByLabel("Until").fill("07:30");
  await expect(form.getByRole("button", { name: "Save changes" })).toBeEnabled();
  await page.screenshot({ path: "shots/closures-change-1440.png" });
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(form).toHaveCount(0);
  expect(sent.at(-1)).toMatchObject({ dry_run: false, from: "2027-01-13", at_time: "06:00", minutes: 90, ends_on: "", weekdays: [1, 2, 3, 4, 5, 6, 7] });
});
