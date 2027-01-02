import { expect, type Locator, type Page } from "@playwright/test";
import { problems } from "./readable";
import { test } from "./sign-in";

type Space = { id: string; name: string; club_id: string; version: number };
type Setup = { spaces: Space[]; activities: { id: string; name: string }[] };
const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const send = async <T>(page: Page, method: string, path: string, data: unknown, version?: number) => {
  const r = await page.request.fetch(path, { method, data, headers: { "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID(), ...(version ? { "If-Match": `"${version}"` } : {}) } });
  expect(r.ok(), `${path}: ${await r.text()}`).toBe(true);
  return (await r.json()) as T;
};
const harbour = async (page: Page) => (await get<{ id: string; name: string }[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
/** Far enough ahead that nothing of the made-up club is there. */
const day = new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: "America/New_York" }).format(Date.now() + 40 * 86_400_000);

test.beforeEach(async ({ page }) => {
  const club = await harbour(page);
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
});

/** A room of its own for each test, and a class in it when a time is given. */
async function room(page: Page, name: string, clock?: string) {
  const club = await harbour(page), made = await send<Space>(page, "POST", "/v1/spaces", { club_id: club, kind: "court", name: `${name} ${crypto.randomUUID().slice(0, 4)}`, holds: 40 });
  return { ...made, club, class: clock ? await into(page, club, made.id, clock) : undefined };
}
async function into(page: Page, club: string, space: string, clock: string, more = {}) {
  const ride = (await get<Setup>(page, "/v1/schedule/setup")).activities.find((a) => a.name === "Ride 45")!;
  return send<{ id: string }>(page, "POST", "/v1/schedule/sessions", { activity_id: ride.id, club_id: club, space_id: space, starts_local: `${day}T${clock}`, minutes: 60, publish: true, ...more });
}
/** Ticks a room in the list of the form that closes rooms. */
async function choose(page: Page, form: Locator, name: string) {
  await form.getByRole("button", { name: /^Rooms/ }).click();
  await page.keyboard.type(name);
  await page.getByRole("option", { name }).click();
  await page.keyboard.press("Escape");
}
const spaces = async (page: Page) => (await get<Setup>(page, "/v1/schedule/setup")).spaces;

test("a field is divided, and the calendar says why a half is not free", async ({ page }) => {
  test.setTimeout(120_000);
  const field = await room(page, "Field", "10:00");
  await page.goto("/schedule-setup/rooms");
  await page.getByRole("link", { name: field.name }).click();
  await page.getByRole("button", { name: "Divide it into parts" }).click();
  const form = page.getByRole("dialog", { name: `Parts of ${field.name}` });
  await form.getByRole("button", { name: "Add parts" }).click();
  await page.getByRole("menuitem", { name: "Two halves" }).click();
  await form.getByRole("button", { name: "Add parts" }).click();
  await page.getByRole("menuitem", { name: "Three thirds" }).click();
  // Six squares are enough for both, and a third covers two of them.
  await expect(form.getByRole("checkbox")).toHaveCount(6);
  await expect(form.getByRole("list", { name: "Parts" }).getByRole("listitem")).toHaveCount(5);
  await expect(form.getByRole("checkbox", { checked: true })).toHaveCount(2);
  await form.getByRole("list", { name: "Parts" }).getByLabel("Name").first().fill(`${field.name} north`);
  await expect(form.getByRole("checkbox", { checked: true })).toHaveCount(3);
  for (const width of [390, 1024, 1440, 1728, 2560]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.screenshot({ path: `shots/parts-form-${width}.png` });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
  }
  expect.soft(await problems(page)).toEqual([]);
  await form.getByRole("button", { name: "Save parts" }).click();
  await expect(form).toHaveCount(0);
  await expect(page.getByRole("row").filter({ hasText: `${field.name} north` })).toContainText(`Part of ${field.name}`);

  // The class on the whole stands in the half with stripes, and leads to the class.
  const its = (await spaces(page)).filter((s) => s.name.startsWith(field.name)), north = its.find((s) => s.name.endsWith("north"))!;
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(`/schedule?view=day&by=room&day=${day}&room=${its.map((s) => s.id).join(",")}&empty=all`);
  const half = page.getByRole("region", { name: north.name, exact: true }), there = half.getByRole("button", { name: field.name });
  await expect(there).toContainText("Ride 45");
  for (const width of [1024, 1440, 1728, 2560]) { await page.setViewportSize({ width, height: 1000 }); await page.screenshot({ path: `shots/parts-day-${width}.png` }); }
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: "shots/parts-day-390.png" });
  expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), "sideways scroll at 390").toBeLessThanOrEqual(0);
  await page.setViewportSize({ width: 2560, height: 1000 });
  // It is one class, whatever it is drawn in. The widest screen has room to say so.
  await expect(page.getByRole("status").getByText("1 class", { exact: true })).toBeVisible();
  expect.soft(await problems(page)).toEqual([]);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await there.click();
  await expect(page.getByRole("complementary", { name: "Ride 45" })).toContainText(field.name);
  await page.goto(`/schedule?view=week&by=room&day=${day}&room=${its.map((s) => s.id).join(",")}&empty=all`);
  await expect(page.getByRole("row").filter({ hasText: north.name }).getByRole("button", { name: new RegExp(`${field.name}:? ?Ride 45`) })).toBeVisible();
  await page.screenshot({ path: "shots/parts-week-1440.png" });
  expect.soft(await problems(page)).toEqual([]);

  // Before the half is closed at that time it says which class is in the way, with the way to it.
  await page.goto("/closures");
  await page.getByRole("button", { name: "Close a room" }).first().click();
  const close = page.getByRole("dialog", { name: "Close a room" });
  await choose(page, close, north.name);
  await close.getByLabel("Purpose").fill("Mowing");
  await close.getByLabel("Day", { exact: true }).fill(day);
  await close.getByLabel("Day", { exact: true }).press("Tab");
  await close.getByLabel("From").fill("10:30");
  await close.getByLabel("Until").fill("11:30");
  await expect(close.getByRole("list", { name: "In the way" })).toContainText(`Ride 45, ${field.name}`);
  await expect(close.getByRole("button", { name: "Close room" })).toBeDisabled();
  await page.screenshot({ path: "shots/parts-refused-1440.png" });
  await close.getByRole("link", { name: "Ride 45" }).click();
  await expect(page.getByRole("complementary", { name: "Ride 45" })).toBeVisible();
});

test("two bookings in each other's way are shown before a room is divided", async ({ page }) => {
  const rink = await room(page, "Rink", "10:00"), left = await room(page, "Ice left", "10:30");
  await page.goto(`/schedule-setup/rooms?edit=${rink.id}&parts=yes`);
  const form = page.getByRole("dialog", { name: `Parts of ${rink.name}` });
  await form.getByLabel("Add a room you have").selectOption({ label: left.name });
  await expect(form).toContainText("Choose its squares in the picture.");
  await form.getByRole("checkbox").first().check();
  await expect(form).toContainText("Booked at the same time");
  await expect(form.getByRole("link", { name: "Ride 45" })).toHaveCount(2);
  await expect(form.getByRole("button", { name: "Save parts" })).toBeDisabled();
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.screenshot({ path: "shots/parts-in-the-way-1440.png" });
  await send(page, "POST", `/v1/schedule/sessions/${left.class!.id}/cancel`, { reason: "Ice" });
  await page.reload();
  await form.getByLabel("Add a room you have").selectOption({ label: left.name });
  await form.getByRole("checkbox").first().check();
  await form.getByRole("button", { name: "Save parts" }).click();
  await expect(form).toHaveCount(0);
  expect((await spaces(page)).find((s) => s.id === left.id)).toMatchObject({ floor_id: rink.id, touches: [rink.id] });

  // Without its part the rink is one room again, once somebody says what becomes of the part.
  await page.goto(`/schedule-setup/rooms?edit=${rink.id}&parts=yes`);
  await form.getByRole("button", { name: `Remove ${left.name}` }).click();
  await expect(form.getByRole("button", { name: "Save parts" })).toBeDisabled();
  await form.getByLabel(`What becomes of ${left.name}`).selectOption({ label: "Keep it as a room of its own" });
  await form.getByRole("button", { name: "Save parts" }).click();
  await expect(form).toHaveCount(0);
  expect((await spaces(page)).find((s) => s.id === left.id)).toMatchObject({ floor_id: null, touches: [], state: "open" });
});

test("a class is not put in a half while the whole is in use", async ({ page }) => {
  const [hall, north] = ["Sports Hall", "Sports Hall North"], its = await spaces(page), one = (name: string) => its.find((s) => s.name === name)!;
  expect(one(north)).toMatchObject({ floor_id: one(hall).id, touches: [one(hall).id] });
  const at = await into(page, one(hall).club_id, one(hall).id, "13:00");
  await page.goto(`/rooms?day=${day}`);
  await page.getByRole("region", { name: north, exact: true }).getByRole("button", { name: /^Sports Hall ?Ride 45/ }).click();
  await expect(page.getByRole("complementary", { name: "Ride 45" })).toBeVisible();
  // The form says it before it asks the server.
  await page.goto(`/schedule?view=day&by=room&day=${day}`);
  await page.getByRole("button", { name: "Add a class" }).click();
  const form = page.getByRole("dialog", { name: "Add a class" });
  await form.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("Ride 45");
  await page.getByRole("option", { name: /Ride 45/ }).first().click();
  await form.getByLabel("Starts at").fill("13:15");
  await form.getByLabel("Room", { exact: true }).click();
  await page.keyboard.type(north);
  await page.getByRole("option", { name: north }).first().click();
  await expect(form).toContainText(`${north} is not free. Ride 45 is on ${hall}`);
  await send(page, "POST", `/v1/schedule/sessions/${at.id}/cancel`, { reason: "Test" });
});

test("a room asks for time to set up and to clear, and what is booked already stays", async ({ page }) => {
  test.setTimeout(120_000);
  const studio = await room(page, "Studio");
  for (const clock of ["10:00", "11:00"]) await into(page, studio.club, studio.id, clock, { turnover_minutes: 0 });
  await page.goto("/schedule-setup/rooms");
  await page.getByRole("link", { name: studio.name }).click();
  const form = page.getByRole("dialog", { name: `Edit ${studio.name}` });
  await form.getByLabel("Minutes to set up").fill("10");
  await form.getByLabel("Minutes to clear").fill("15");
  const told = form.locator(".effect");
  await expect(told).toContainText("2 bookings ahead keep the time around them as it is now.");
  await expect(told).toContainText("2 bookings stand closer together than this, and stay where they are.");
  await expect(told).toContainText(/Ride 45, 10:00\sAM, and then Ride 45, 11:00\sAM/);
  for (const width of [390, 1024, 1440, 1728, 2560]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.screenshot({ path: `shots/minutes-room-${width}.png` });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
  }
  expect.soft(await problems(page)).toEqual([]);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(form).toHaveCount(0);

  // A new class next to them has to leave the time. The form says so, and when it is free.
  await page.goto(`/schedule?view=day&by=room&day=${day}&room=${studio.id}&empty=all`);
  await page.getByRole("button", { name: "Add a class" }).click();
  const add = page.getByRole("dialog", { name: "Add a class" });
  await add.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("Ride 45");
  await page.getByRole("option", { name: /Ride 45/ }).first().click();
  await add.getByLabel("Starts at").fill("12:05");
  await add.getByLabel("Room", { exact: true }).click();
  await page.keyboard.type(studio.name);
  await page.getByRole("option", { name: studio.name }).first().click();
  await expect(add).toContainText(`${studio.name} is in use until 12:00\u00a0PM, and needs 10 minutes to be set up after that`);
  await expect(add).toContainText("Next free at 12:10\u00a0PM.");
  await expect(add.getByLabel("Minutes to set up")).toHaveAttribute("placeholder", "10");
  for (const width of [390, 1440, 2560]) { await page.setViewportSize({ width, height: 1000 }); await page.screenshot({ path: `shots/minutes-class-${width}.png` }); }
  expect.soft(await problems(page)).toEqual([]);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await add.getByLabel("Starts at").fill("13:00");
  await add.getByLabel("Minutes to clear").fill("30");
  await add.getByRole("button", { name: "Add class" }).click();
  await expect(add).toHaveCount(0);

  // The calendar shows the time with stripes, and it is no booking.
  const column = page.getByRole("region", { name: studio.name, exact: true });
  await expect(column.getByTitle(/^Being set up for Ride 45 from 12:50\sPM$/)).toBeVisible();
  await expect(column.getByTitle(/^Being cleared until 2:15\sPM$/)).toBeVisible();
  await expect(column.locator(".cal-around")).toHaveCount(2);
  await expect(column.getByRole("button")).toHaveCount(3);
  for (const width of [1024, 1440, 1728, 2560]) { await page.setViewportSize({ width, height: 1000 }); await page.screenshot({ path: `shots/minutes-day-${width}.png` }); }
  await page.setViewportSize({ width: 1440, height: 1000 });
  await column.getByRole("button", { name: /Ride 45/ }).last().click();
  await expect(page.getByRole("complementary", { name: "Ride 45" })).toContainText(/Being set up for this class from 12:50\sPM/);

  // Before the room is closed in that time it says why it cannot be.
  await page.goto("/closures");
  await page.getByRole("button", { name: "Close a room" }).first().click();
  const close = page.getByRole("dialog", { name: "Close a room" });
  await choose(page, close, studio.name);
  await close.getByLabel("Purpose").fill("Lamps");
  await close.getByLabel("Day", { exact: true }).fill(day);
  await close.getByLabel("Day", { exact: true }).press("Tab");
  await close.getByLabel("From").fill("14:00");
  await close.getByLabel("Until").fill("14:30");
  await page.screenshot({ path: "shots/minutes-closure-1440.png" });
  await expect(close.getByRole("list", { name: "In the way" })).toContainText("The room is kept free for 10 minutes before and 30 after");
  await expect(close.getByRole("button", { name: "Close room" })).toBeDisabled();
  await close.getByLabel("From").fill("14:15");
  await close.getByRole("button", { name: "Close room" }).click();
  await expect(close).toHaveCount(0);
});

test("two rooms close every week, one date is opened again, and a class in the way is cancelled when it is chosen", async ({ page }) => {
  test.setTimeout(120_000);
  const hall = await room(page, "Hall", "10:00"), annex = await room(page, "Annex");
  await page.goto("/closures");
  await page.getByRole("button", { name: "Close a room" }).first().click();
  const form = page.getByRole("dialog", { name: "Close a room" });
  await choose(page, form, hall.name);
  await choose(page, form, annex.name);
  const title = `Deep clean ${crypto.randomUUID().slice(0, 4)}`;
  await form.getByLabel("Purpose").fill(title);
  await form.getByRole("radio", { name: "Every week" }).check();
  await form.getByLabel("First day").fill(day);
  await form.getByLabel("First day").press("Tab");
  // The weekday of the day that was asked for, and no other.
  const name = new Intl.DateTimeFormat("en-US", { weekday: "short", timeZone: "UTC" }).format(new Date(`${day}T12:00:00Z`));
  for (const b of await form.getByRole("button", { pressed: true }).all()) await b.click();
  await form.getByRole("button", { name, exact: true }).click();
  await form.getByLabel("From").fill("10:00");
  await form.getByLabel("Until").fill("11:00");
  await expect(form).toContainText("1 date cannot be closed yet. In the way: 1 class.");
  await expect(form.getByRole("list", { name: "In the way" })).toContainText(`Ride 45, ${hall.name}`);
  await form.getByRole("button", { name: "Close rooms" }).click();
  await expect(form).toHaveCount(0);

  const row = page.getByRole("table", { name: "Closed rooms" }).getByRole("row").filter({ hasText: title });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("1 date not closed");
  await page.screenshot({ path: "shots/closures-real-list.png" });
  await row.getByRole("button", { name: title }).click();
  const one = page.getByRole("dialog", { name: title });
  await expect(one).toContainText("1 date could not be closed");
  await one.getByRole("button", { name: "Change" }).click();
  const change = page.getByRole("dialog", { name: `Change ${title}` });
  await change.getByRole("radio", { name: /^Cancel it/ }).check();
  await change.getByRole("textbox", { name: "Reason" }).fill("The hall is being cleaned");
  await change.getByRole("button", { name: "Save changes" }).click();
  await expect(change).toHaveCount(0);
  await expect(row).not.toContainText("not closed");
  expect((await get<{ state: string }>(page, `/v1/schedule/sessions/${hall.class!.id}`)).state).toBe("cancelled");

  // One date of one room is opened from the day itself, and the way to all of it is there.
  await page.goto(`/rooms?day=${day}`);
  const closed = page.getByRole("button", { name: new RegExp(title) });
  await expect(closed).toHaveCount(2);
  await closed.first().click();
  const date = page.getByRole("dialog", { name: title });
  await expect(date).toContainText("every week, in 2 rooms");
  await date.getByRole("button", { name: "Open this date again" }).click();
  await expect(closed).toHaveCount(1);
  expect.soft(await problems(page)).toEqual([]);
});
