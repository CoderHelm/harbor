import AxeBuilder from "@axe-core/playwright";
import { expect, type Locator, type Page, test } from "@playwright/test";
import type { Schemas } from "../src/api";
import { across } from "./across";
import { clocks, openClub, setup as known, timetable } from "./full-club";

/** The calendar at its full size, against an invented club: no server answers here. */
type Sent = { method: string; path: string; body: Record<string, unknown> }[];
const wide = { width: 1728, height: 1050 }, phone = { width: 390, height: 844 };
const start = async (page: Page, path: string, size = wide) => {
  await page.setViewportSize(size);
  const { sent } = (await openClub(page)) as unknown as { sent: Sent };
  await page.goto(path);
  await expect(page.locator("[data-id]").first()).toBeVisible();
  return sent;
};
const middle = async (l: Locator) => { const b = (await l.boundingBox())!; return { x: b.x + b.width / 2, y: b.y + Math.min(12, b.height / 2), box: b }; };
/** Away from the edges, where the calendar scrolls under the hand. */
const centre = (l: Locator) => l.evaluate((e) => e.scrollIntoView({ block: "center" }));
/** Takes something with the mouse and moves it, and holds it there. */
const pull = async (page: Page, l: Locator, x: number, y: number) => {
  await centre(l);
  const at = await middle(l);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + x / 2, at.y + y / 2, { steps: 4 });
  await page.mouse.move(at.x + x, at.y + y, { steps: 4 });
  await expect(page.locator(".cal-ghost")).toBeVisible();
};
const block = (page: Page, description: RegExp) => page.locator(".cal-block").and(page.getByRole("button", { description }));

test("a week of nine hundred classes has only what is on the screen in the page", async ({ page }) => {
  await start(page, "/schedule");
  await expect(page.getByRole("table", { name: "Jan 11 to Jan 17, by room" })).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "885 classes" })).toBeVisible();
  expect(await page.locator("[data-id]").count()).toBeLessThan(450);
  await page.getByRole("button", { name: /^Studios/ }).click();
  await expect(page.getByText("Ride Studio 1", { exact: true })).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("button", { name: /^Studios/ })).toHaveAttribute("aria-expanded", "false");
});

test("no class is missing from a day by room, in divided rooms, in none and in one nobody knows", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await openClub(page);
  const day = "2027-01-12", its = timetable(day, day), named = (s: { space?: string | null }, name: string) => s.space === name;
  const loose = its.sessions.filter((s) => named(s, "Court 1"))[0]!, lost = its.sessions.filter((s) => named(s, "Court 2"))[0]!, hall = ["Gymnastics Hall", "Field House North", "Field House South"];
  const north = known.spaces.find((s) => s.name === hall[1])!.id, south = known.spaces.find((s) => s.name === hall[2])!.id, whole = known.spaces.find((s) => s.name === hall[0])!.id;
  await page.route("**/v1/schedule/setup*", (route) => route.fulfill({ json: { ...known, spaces: known.spaces.map((s) => (s.id === whole ? { ...s, rows: 1, across: 2, touches: [north, south] } : s.id === north || s.id === south ? { ...s, floor_id: whole, cells: [s.id === north ? 1 : 2], touches: [whole] } : s)) } }));
  await page.route((url) => url.pathname === "/v1/schedule", (route) => route.fulfill({ json: { ...its, sessions: its.sessions.map((s) => (s.id === loose.id ? { ...s, space_id: null, space: null } : s.id === lost.id ? { ...s, space_id: "00000000-0000-4000-8000-00000000dead", space: "Old Gym" } : s)) } }));
  await page.goto(`/schedule?view=day&by=room&day=${day}`);
  await expect(page.locator(".cal-column [data-id]").first()).toBeVisible();
  // What is not in the page at first is further to the right.
  expect(await page.locator(".cal-column").count()).toBeLessThan(40);
  expect([...(await across(page))].toSorted()).toEqual(its.sessions.map((s) => s.id).toSorted());
});

test("a class opened from a link is in sight, however late in the day it is", async ({ page }) => {
  await start(page, "/schedule");
  const id = await page.locator(".cal-entry").filter({ hasText: /7:30p/ }).first().getAttribute("data-id");
  await page.goto(`/schedule?view=day&day=2027-01-12&class=${id}`);
  const one = page.locator(`.cal-block[data-id="${id}"]`);
  await expect(one).toHaveAttribute("aria-current", /./);
  await expect(one).toBeInViewport({ ratio: 1 });
});

test("view, order and filters stand in the address", async ({ page }) => {
  await start(page, "/schedule");
  await page.getByRole("radio", { name: "Day" }).click();
  await page.getByRole("radio", { name: "By coach" }).click();
  await page.getByRole("button", { name: "Class type" }).click();
  await page.getByRole("menuitemradio", { name: "Courts" }).click();
  await expect(page).toHaveURL(/view=day/);
  await expect(page).toHaveURL(/by=coach/);
  await page.reload();
  const chip = page.getByRole("button", { name: "Remove Courts" });
  await chip.click();
  await expect(chip).toHaveCount(0);
});

test("a class with people in it is looked at before it moves, and can be put back", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  const ride = block(page, /^Ride 45, 5:00/);
  await pull(page, ride, 0, -48);
  await page.mouse.up();
  const look = page.getByRole("dialog", { name: "Change Ride 45?" });
  await expect(look).toContainText("5:00 PM to 5:45 PM");
  await expect(look).toContainText("7 booked. They keep their spots and will be told.");
  await look.getByRole("button", { name: "Keep it as is" }).click();
  expect(sent).toHaveLength(0);
});

test("a class goes to another room and comes back with undo", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await pull(page, block(page, /^Ride 45, 5:00/), 132 * 4, -48);
  await expect(page.locator(".cal-ghost")).toContainText("4:30 PM to 5:15 PM, Studio A");
  await page.mouse.up();
  await page.getByRole("button", { name: "Change class" }).click();
  await expect(block(page, /^Ride 45, 4:30.*Studio A/)).toBeVisible();
  expect(sent.map((s) => s.method)).toEqual(["PATCH"]);
  expect(Object.keys(sent[0]!.body).filter((k) => ["starts_local", "space_id", "minutes", "staff"].includes(k)).sort()).toEqual(["space_id", "starts_local"]);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(block(page, /^Ride 45, 5:00.*Ride Studio 1/)).toBeVisible();
});

test("a taken room says so while the class is in the hand, and nothing is saved", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await pull(page, block(page, /^Ride 45, 5:00/), 132 * 2, 0);
  await expect(page.locator(".cal-ghost.wrong")).toContainText("Ride Studio 3 is taken by Endurance Ride");
  await page.mouse.up();
  await expect(page.getByText(/Ride 45 was not moved/)).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(sent).toHaveLength(0);
});

test("Escape puts a class back while it is dragged", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await pull(page, block(page, /^Ride 45, 5:00/), 0, 96);
  await page.keyboard.press("Escape");
  await expect(page.locator(".cal-ghost")).toBeHidden();
  await page.mouse.up();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(sent).toHaveLength(0);
});

test("its lower edge makes a class longer", async ({ page }) => {
  await start(page, "/schedule?view=day");
  const ride = block(page, /^Ride 45, 5:00/);
  await centre(ride);
  const { box } = await middle(ride);
  await page.mouse.move(box.x + 40, box.y + box.height - 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 40, box.y + box.height + 22, { steps: 6 });
  await page.mouse.up();
  await expect(page.getByRole("dialog", { name: "Change Ride 45?" })).toContainText("5:00 PM to 6:00 PM");
});

test("a new class is drawn where it is to be", async ({ page }) => {
  await start(page, "/schedule?view=day");
  const ride = block(page, /^Ride 45, 5:00/);
  await centre(ride);
  const { box } = await middle(ride);
  // Two hours above it the room is empty.
  await page.mouse.move(box.x + 40, box.y - 191);
  await page.mouse.down();
  await page.mouse.move(box.x + 40, box.y - 96, { steps: 6 });
  await expect(page.locator(".cal-ghost")).toContainText("3:00 PM to 4:00 PM, Ride Studio 1");
  await page.mouse.up();
  await expect(page.getByRole("dialog")).toContainText("Add a class");
  await expect(page.getByRole("dialog").getByLabel("Minutes", { exact: true })).toHaveValue("60");
});

test("many classes move together, and the ones that cannot say why", async ({ page }) => {
  const sent = await start(page, "/schedule");
  for (const n of [1, 3, 5, 8, 9, 12, 14, 17]) await page.locator(".cal-entry.published:not(.past)").nth(n).click({ modifiers: ["ControlOrMeta"] });
  const bar = page.getByRole("region", { name: "Chosen classes" });
  await expect(bar).toContainText("8 classes chosen");
  await bar.getByRole("button", { name: "Move" }).click();
  const look = page.getByRole("dialog", { name: "Move 8 classes" });
  await look.getByLabel("Time", { exact: true }).selectOption("60");
  await expect(look).toContainText("6 of 8 classes can be moved. 2 cannot.");
  await expect(look).toContainText("Ride Studio 2 is taken by Ride 45");
  // One that is in the way of something gets another room where it stands.
  await look.getByRole("button", { name: /^Another room for/ }).first().click();
  await page.getByRole("listbox").getByRole("option").first().click();
  await expect(look).toContainText("7 of 8 classes can be moved. 1 cannot.");
  await look.getByRole("button", { name: "Move 7 classes" }).click();
  await expect(page.getByText("7 classes are moved.")).toBeVisible();
  expect(sent.filter((s) => s.method === "PATCH")).toHaveLength(7);
  await expect(bar).toHaveCount(0);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => sent.filter((s) => s.method === "PATCH").length).toBe(14);
});

test("a copy whose answer is lost goes again as the same one, and each class has its own key", async ({ page }) => {
  await start(page, "/schedule");
  const keys: string[] = [];
  await page.route("**/v1/schedule/sessions", async (route) => {
    keys.push(route.request().headers()["idempotency-key"]!);
    if (keys.length === 2) return route.abort();
    return route.fulfill({ status: 201, json: {} });
  });
  for (const n of [1, 3, 5]) await page.locator(".cal-entry.published:not(.past)").nth(n).click({ modifiers: ["ControlOrMeta"] });
  await page.getByRole("region", { name: "Chosen classes" }).getByRole("button", { name: "Copy" }).click();
  const look = page.getByRole("dialog", { name: "Copy 3 classes" });
  await look.getByRole("button", { name: "Copy 3 classes" }).click();
  await expect(look).toContainText("2 classes were not changed. See the reason next to each one.");
  await expect(look).toContainText("Not sent.");
  await look.getByRole("button", { name: "Copy 2 classes" }).click();
  await expect(look).toHaveCount(0);
  expect(keys).toHaveLength(4);
  // The first, the lost one, the lost one again, and the last.
  expect(keys[2]).toBe(keys[1]);
  expect(new Set(keys).size).toBe(3);
});

test("everything is done with the keys alone", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  const ride = block(page, /^Ride 45, 5:00/);
  await ride.focus();
  await page.keyboard.press("m");
  await expect(page.getByRole("status").filter({ hasText: "Ride 45 picked up" })).toBeAttached();
  for (let n = 0; n < 6; n++) await page.keyboard.press("ArrowUp");
  await expect(page.locator(".cal-ghost")).toContainText("4:30 PM to 5:15 PM");
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Change class" }).press("Enter");
  await expect(block(page, /^Ride 45, 4:30/)).toBeVisible();
  expect(sent[0]!.body).toMatchObject({ starts_local: "2027-01-13T16:30" });
  await block(page, /^Ride 45, 4:30/).focus();
  await page.keyboard.press("ArrowDown");
  await expect(block(page, /^Ride 30, 6:15.*Ride Studio 1/)).toBeFocused();
  await page.keyboard.press("x");
  await expect(page.getByRole("region", { name: "Chosen classes" })).toContainText("1 class chosen");
});

test("a class that needs cover is given to a coach who is qualified and free", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await page.getByRole("button", { name: "4 need cover, 1 no coach" }).click();
  const list = page.getByRole("complementary").or(page.locator(".panel")).filter({ hasText: "Classes without a coach" }).first();
  await expect(list).toContainText("Yara Oakes cannot teach.");
  await list.getByRole("button", { name: /^Give Conditioning to/ }).click();
  await expect(page.getByRole("button", { name: "3 need cover, 1 no coach" })).toBeVisible();
  expect(sent[0]!.path).toBe("/v1/schedule/uncovered");
  expect(sent[0]!.body.classes).toEqual([expect.objectContaining({ action: "assign", tell_members: true, tell_coaches: true })]);
  // Coaches who were told hear that it is taken back.
  await list.getByRole("listitem").filter({ hasText: "No coach." }).getByRole("button", { name: /^Give / }).click();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => sent[2]?.body.tell_coaches).toBe(true);
});

test("coaches are not told of a class they get when the tick is off", async ({ page }) => {
  const sent = await start(page, "/schedule?cover=yes");
  await page.getByLabel(/^Tell the coaches/).uncheck();
  await page.getByRole("button", { name: /^Give Conditioning to/ }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]!.body.classes).toEqual([expect.objectContaining({ action: "assign", tell_members: true, tell_coaches: false })]);
  // The choice holds for all of them too.
  await page.getByRole("button", { name: /^Give all \d+ to the first suggestion$/ }).click();
  await expect(page.getByRole("dialog").getByLabel(/^Tell the coach/)).not.toBeChecked();
});

for (const tell of [true, false]) test(`those who are asked for cover are ${tell ? "told, without a word about it" : "not told when the tick is off"}`, async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last().click();
  await page.getByRole("button", { name: "Ask for cover" }).click();
  const look = page.getByRole("dialog", { name: "Ask for cover" }), tick = look.getByLabel(/^Tell the coaches/);
  await expect(tick).toBeChecked();
  if (!tell) await tick.uncheck();
  await look.getByRole("button", { name: "Ask for cover" }).click();
  await expect(look).toBeHidden();
  expect(sent).toEqual([expect.objectContaining({ path: expect.stringMatching(/\/cover$/), body: expect.objectContaining({ tell_coaches: tell }) })]);
});

for (const tell of [true, false]) test(`a new coach on one class ${tell ? "is told, and so is the one before" : "is not told when the tick is off"}`, async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last().click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  const look = page.getByRole("dialog", { name: /^Change / }), tick = look.getByLabel(/^Tell the coach/);
  // How many places there are is nothing to tell a coach.
  await look.getByLabel("Places").fill("12");
  await expect(tick).toHaveCount(0);
  await look.getByLabel("Coach", { exact: true }).click();
  await page.getByRole("option").first().click();
  await expect(tick).toBeChecked();
  if (!tell) await tick.uncheck();
  await look.getByRole("button", { name: "Save changes" }).click();
  await expect(look).toBeHidden();
  expect(sent.map((x) => x.body.tell_coaches)).toEqual([tell]);
});

test("whoever teaches a class hears of its new time or room, wherever it is changed", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  const tick = page.getByRole("dialog").getByLabel(/^Tell the coach/);
  await pull(page, block(page, /^Ride 45, 5:00/), 0, -48);
  await page.mouse.up();
  await expect(tick).toBeChecked();
  await page.getByRole("button", { name: "Change class" }).click();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => sent.map((x) => x.body.tell_coaches)).toEqual([true, true]);
  await pull(page, block(page, /^Ride 45, 5:00/), 0, -48);
  await page.mouse.up();
  await tick.uncheck();
  await page.getByRole("button", { name: "Change class" }).click();
  await expect.poll(() => sent.map((x) => x.body.tell_coaches)).toEqual([true, true, false]);

  await page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last().click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  await expect(tick).toHaveCount(0);
  await page.getByRole("dialog").getByLabel("Minutes", { exact: true }).fill("20");
  await expect(tick).toBeChecked();
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect.poll(() => sent.map((x) => x.body.tell_coaches)).toEqual([true, true, false, true]);
});

test("a class that goes to another room in Room bookings tells whoever teaches it", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await page.goto("/rooms?day=2027-01-14");
  const its = page.locator("[data-session]").filter({ hasText: "Conditioning" }).last();
  await its.scrollIntoViewIfNeeded();
  // The middle of a room that has nothing around that time.
  const free = await its.evaluate((el) => {
    const its = el.getBoundingClientRect(), near = (x: Element) => { const r = x.getBoundingClientRect(); return r.top < its.bottom + 60 && r.bottom > its.top - 60; };
    const box = [...document.querySelectorAll("[data-column]")].find((c) => !c.contains(el) && ![...c.querySelectorAll("[data-session], .tt-hold")].some(near))!.getBoundingClientRect();
    return box.left + box.width / 2;
  });
  const box = (await its.boundingBox())!, y = box.y + 8;
  await page.mouse.move(box.x + box.width / 2, y);
  await page.mouse.down();
  await page.mouse.move((box.x + free) / 2, y, { steps: 4 });
  await page.mouse.move(free, y, { steps: 6 });
  await page.mouse.up();
  const look = page.getByRole("dialog", { name: /^Move / });
  await expect(look.getByLabel(/^Tell the coach/)).toBeChecked();
  await look.getByRole("button", { name: "Move class" }).click();
  await expect(look).toBeHidden();
  expect(sent.map((x) => x.body.tell_coaches)).toEqual([true]);
});

test("whoever teaches a class hears that it is cancelled", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  await page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last().click();
  await page.getByRole("button", { name: "Cancel class" }).click();
  const look = page.getByRole("dialog", { name: /^Cancel / });
  await expect(look.getByLabel(/^Tell the coach/)).toBeChecked();
  await look.getByLabel("Reason").fill("A pipe broke");
  await look.getByRole("button", { name: "Cancel class" }).click();
  await expect(look).toBeHidden();
  expect(sent.map((x) => x.body)).toEqual([{ reason: "A pipe broke", tell_coaches: true }]);
});

for (const what of ["Move", "Cancel"]) test(`many classes at once are one message to each coach: ${what}`, async ({ page }) => {
  const sent = await start(page, "/schedule");
  for (const n of [1, 3, 5]) await page.locator(".cal-entry.published:not(.past)").nth(n).click({ modifiers: ["ControlOrMeta"] });
  await page.getByRole("region", { name: "Chosen classes" }).getByRole("button", { name: what }).click();
  const look = page.getByRole("dialog", { name: `${what} 3 classes` });
  if (what === "Move") await look.getByLabel("Time", { exact: true }).selectOption("15"); else await look.getByLabel("Reason").fill("Repairs");
  await expect(look.getByLabel(/^Tell the coach/)).toBeChecked();
  await look.getByRole("button", { name: new RegExp(`^${what} \\d class`) }).click();
  await expect(look).toBeHidden();
  const sets = sent.map((x) => x.body.set as { id: string; more: boolean });
  expect(sent.every((x) => x.body.tell_coaches === true)).toBe(true);
  expect(new Set(sets.map((x) => x.id)).size).toBe(1);
  expect(sets.map((x) => x.more)).toEqual(sets.map((_, n) => n < sets.length - 1));
  if (what === "Cancel") return;
  // Putting them back is a set of its own.
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => sent.length).toBe(sets.length * 2);
  const back = sent.slice(sets.length).map((x) => x.body.set as { id: string; more: boolean });
  expect(new Set([...sets, ...back].map((x) => x.id)).size).toBe(2);
  expect(back.at(-1)!.more).toBe(false);
});

test("a coach who covers is replaced by the new one, and not kept beside them", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  const its = page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last(), id = await its.getAttribute("data-id");
  const now = await page.evaluate(async (at) => (await (await fetch(at)).json()) as { staff: object[] }, `/v1/schedule/sessions/${id}`);
  await page.route(`**/v1/schedule/sessions/${id}`, (route) => (route.request().method() === "GET" ? route.fulfill({ json: { ...now, staff: now.staff.map((x) => ({ ...x, role: "cover" })) } }) : route.fallback()));
  await its.click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  const look = page.getByRole("dialog", { name: /^Change / });
  await look.getByLabel("Coach", { exact: true }).click();
  await page.getByRole("option").first().click();
  await expect(look.getByLabel(/^Tell the coaches/)).toHaveAccessibleName(/ and .+ see it under My day/);
  await look.getByRole("button", { name: "Save changes" }).click();
  await expect(look).toBeHidden();
  expect(sent[0]!.body.staff).toEqual([expect.objectContaining({ role: "lead" })]);
});

for (const tell of [true, false]) test(`a new coach for a class and all that follow, coaches ${tell ? "told" : "not told"}`, async ({ page }) => {
  const sent = await start(page, "/schedule?view=day");
  const its = page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last(), id = await its.getAttribute("data-id");
  const s = await page.evaluate(async (at) => (await (await fetch(at)).json()) as { pattern_id: string }, `/v1/schedule/sessions/${id}`);
  // The week that is open is covered by someone else. The weeks that follow are taken from the coach of the weekly class.
  const theirs = { id: s.pattern_id, version: 3, weekdays: [3], staff: [{ instructor_id: "00000000-0000-4000-8006-000000000001", name: "Robin Weekly", role: "lead", away: false }] };
  await page.route("**/v1/schedule/patterns?**", (route) => route.fulfill({ json: [theirs] }));
  const bodies: Record<string, unknown>[] = [];
  await page.route("**/v1/schedule/patterns/*", (route) => {
    bodies.push(route.request().postDataJSON() as Record<string, unknown>);
    return route.fulfill({ json: { pattern: null, made: [], changed: 8, booked: 41, cancelled: 0, gaps: [] } });
  });
  await its.click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  const look = page.getByRole("dialog", { name: /^Change / }), tick = look.getByLabel(/^Tell the coach/);
  await look.getByLabel("This one and all that follow").check();
  await expect(tick).toHaveCount(0);
  await look.getByLabel("Coach", { exact: true }).click();
  await page.getByRole("option").first().click();
  await expect(look.getByText("8 classes change")).toBeVisible();
  await expect(tick).toBeChecked();
  await expect(look.getByText(/Robin Weekly/)).toBeVisible();
  if (!tell) await tick.uncheck();
  await look.getByRole("button", { name: "Save changes" }).click();
  await expect(look).toBeHidden();
  expect(bodies.filter((b) => b.dry_run).map((b) => "tell_coaches" in b)).not.toContain(true);
  expect(bodies.filter((b) => !b.dry_run)).toEqual([expect.objectContaining({ dry_run: false, tell_coaches: tell, staff: [expect.objectContaining({ role: "lead" })] })]);
  expect(sent).toEqual([]);
});

test("taking back many classes is one set, and what got no answer can be sent again, also on a phone", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day", phone);
  const day = await page.evaluate(async () => (await (await fetch("/v1/schedule/uncovered?club_id=00000000-0000-4000-8000-000000000001&from=2027-01-13&to=2027-01-13")).json()) as { classes: Record<string, unknown>[]; total: number });
  const classes = day.classes.map((c) => ({ ...c, cover_id: null }));
  await page.route("**/v1/schedule/uncovered?**", (route) => route.fulfill({ json: { ...day, classes } }));
  const tries: { key: string; id: string; set: { id: string; more: boolean }; tell: boolean }[] = [];
  await page.route("**/v1/schedule/sessions/*", (route) => {
    if (route.request().method() !== "PATCH") return route.fallback();
    const body = route.request().postDataJSON() as { set: { id: string; more: boolean }; tell_coaches: boolean };
    tries.push({ key: route.request().headers()["idempotency-key"]!, id: route.request().url().split("/").at(-1)!, set: body.set, tell: body.tell_coaches });
    if (tries.length === 2) return route.fulfill({ status: 412, json: { detail: "Someone changed this." } });
    return tries.length === 3 ? route.abort() : route.fallback();
  });
  await page.goto("/schedule?view=day&cover=yes");
  await page.getByRole("button", { name: "Give all 5 to the first suggestion" }).click();
  await page.getByRole("button", { name: "Give 5 classes" }).click();
  await page.getByRole("button", { name: "Undo", exact: true }).click();
  const said = page.getByRole("status").filter({ hasText: "undone" });
  await expect(said).toContainText("1 of 5 classes are undone. Harbor could not be reached.");
  await page.getByRole("button", { name: "Undo the rest" }).click();
  await expect(said).toContainText("4 of 5 classes are undone. Something has changed since for ");
  await expect(page.getByRole("button", { name: "Undo the rest" })).toHaveCount(0);
  expect(sent.filter((x) => x.method === "PATCH")).toHaveLength(4);
  expect(tries[3]).toEqual(tries[2]);
  expect(new Set(tries.map((x) => x.id)).size).toBe(5);
  expect(new Set(tries.map((x) => x.set.id)).size).toBe(1);
  expect(tries.map((x) => x.set.more)).toEqual([true, true, true, true, true, false]);
  expect(tries.every((x) => x.tell)).toBe(true);
});

test("no tick stands where no coach can be told", async ({ page }) => {
  await start(page, "/schedule?view=day");
  const coaches = await page.evaluate(async () => (await (await fetch("/v1/instructors")).json()) as object[]);
  await page.route("**/v1/instructors", (route) => route.fulfill({ json: coaches.map((c) => ({ ...c, staff_user_id: null })) }));
  await page.reload();
  await page.locator(".cal-block:not(.cancelled)", { hasText: "Conditioning" }).last().click();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  const look = page.getByRole("dialog", { name: /^Change / });
  await look.getByLabel("Coach", { exact: true }).click();
  await page.getByRole("option").first().click();
  await expect(look.getByText(/^Harbor doesn't tell .+ and .+\. Tell them yourself\.$/)).toBeVisible();
  await expect(look.getByLabel(/^Tell the coach/)).toHaveCount(0);
});

test("a coach who came off a class when a time zone changed is named, with what they teach instead", async ({ page }) => {
  await page.setViewportSize(wide);
  await openClub(page);
  const day = page.waitForResponse("**/v1/schedule?**");
  await page.goto("/schedule?view=day");
  const its = ((await (await day).json()) as { sessions: Schemas["ClassSession"][] }).sessions.find((s) => s.on_date === "2027-01-13" && s.starts_local > "2027-01-13T17:00" && s.state !== "cancelled")!;
  const row: Schemas["Uncovered"] = {
    session_id: its.id, version: its.version, name: its.name, kind: its.kind, activity_id: its.activity_id, group_id: its.group_id, club: "Tidewater Harbour", club_id: its.club_id, space: its.space, starts_at: its.starts_at, starts_local: its.starts_local, minutes: its.minutes,
    state: its.state, booked: its.taken, capacity: its.capacity, waiting: its.waiting, absent: [], present: [], uncovered: true, can: true, only_ask: false, asked: [], people: 0, coaches: [], more: 0, came_off: { coach: "Yara Oakes", other: { name: "Deep Water", club: "Tidewater Bay", starts_local: its.starts_local } },
  };
  await page.route("**/v1/schedule/uncovered?**", (route) => route.fulfill({ json: { classes: [row], total: 1 } satisfies Schemas["UncoveredClasses"] }));
  await page.getByRole("button", { name: "4 need cover, 1 no coach" }).click();
  await expect(page.getByText("Yara Oakes teaches Deep Water at Tidewater Bay then, and came off it after a time zone changed.")).toBeVisible();
});

test("the calendar says which classes still wait for their hour after a time zone changed", async ({ page }) => {
  clocks.waiting = 214;
  try {
    await start(page, "/schedule");
    await expect(page.getByText("214 classes show another hour than planned, because the time zone changed. Harbor is putting them right.")).toBeVisible();
  } finally {
    clocks.waiting = 0;
  }
});

test("every class without a coach is given to the first suggestion in one step", async ({ page }) => {
  const sent = await start(page, "/schedule?cover=yes");
  await page.getByRole("button", { name: /^Give all \d+ to the first suggestion$/ }).click();
  const look = page.getByRole("dialog", { name: /^A coach for \d+ classes$/ });
  await expect(look.getByLabel(/^Tell the \d+ members booked or waiting who teaches$/)).toBeChecked();
  await expect(look.getByLabel(/^Tell the coaches/)).toBeChecked();
  expect(sent).toHaveLength(0);
  const give = look.getByRole("button", { name: /^Give \d+ classes$/ }), n = Number((await give.textContent())!.match(/\d+/)![0]);
  await give.click();
  await expect(page.getByText(`${n} classes have a coach.`)).toBeVisible();
  expect(sent).toHaveLength(1);
  const classes = sent[0]!.body.classes as { instructor_id: string; tell_coaches: boolean }[];
  expect(classes).toHaveLength(n);
  expect(classes.every((c) => c.instructor_id && c.tell_coaches)).toBe(true);
});

test("the day of the coaches shows who is free at five", async ({ page }) => {
  await start(page, "/schedule?view=day&by=coach");
  await page.getByRole("button", { name: "Who is free at 5 PM" }).click();
  await expect(page.getByRole("button", { name: "Remove Free at 5 PM" })).toBeVisible();
  await expect(page.getByRole("rowheader").first()).toContainText("Free until 9:00 PM");
  await expect(page.getByRole("rowheader").filter({ hasText: "Ada Abara" })).toHaveCount(0);
});

test("by time is shown only where the names can be read", async ({ page }) => {
  await start(page, "/schedule");
  await page.getByRole("radio", { name: "By time" }).click();
  await expect(page.getByText("24 classes at the same time")).toBeVisible();
  await page.getByRole("button", { name: "Show by room" }).click();
  await expect(page).not.toHaveURL(/by=time/);
});

test("on a phone the day opens at now, and a swipe goes to the next", async ({ page }) => {
  await start(page, "/schedule", { width: 390, height: 844 });
  const first = await page.locator(".cal-list .cal-item").evaluateAll((all) => { const top = document.querySelector(".cal-list")!.getBoundingClientRect().top; return all.find((e) => e.getBoundingClientRect().bottom > top + 40)?.textContent; });
  expect(first).toContain("9:15");
  // A finger to the left brings the next day.
  await page.locator(".cal-list").evaluate((el) => { for (const [type, x] of [["touchstart", 300], ["touchend", 120]] as const) { const at = new Touch({ identifier: 1, target: el, clientX: x, clientY: 400 }); el.dispatchEvent(new TouchEvent(type, { bubbles: true, touches: type === "touchend" ? [] : [at], changedTouches: [at] })); } });
  await expect(page.getByRole("heading", { name: "Thu, Jan 14" })).toBeVisible();
  await page.getByRole("button", { name: "Today" }).click();
  await expect(page.getByRole("heading", { name: "Wed, Jan 13" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await page.getByRole("button", { name: "Filters" }).click();
  await page.getByLabel("Class type").selectOption({ label: "Pool" });
  await page.getByRole("button", { name: /^Show \d+ classes$/ }).click();
  await expect(page.getByText("Ballet for Adults")).toHaveCount(0);
  await expect(page.getByText("Stroke Clinic").first()).toBeVisible();
});

/** Counts how often each class is drawn. React tells this to its developer tools after every change of the page, and a class was drawn again when its element got new properties. */
const countDraws = (page: Page) => page.addInitScript(() => {
  type Part = { child: Part | null; sibling: Part | null; stateNode: unknown; memoizedProps: Record<string, unknown> | null };
  const known = new WeakMap<object, unknown>(), draws = new Map<string, number>();
  const look = (first: Part | null) => {
    for (let part = first; part; part = part.sibling) {
      const { stateNode: el, memoizedProps: its } = part;
      if (el instanceof HTMLElement && its?.["data-id"] && known.get(el) !== its) {
        known.set(el, its);
        const one = `${String(its["data-id"])} ${String(its["data-of"])}`;
        draws.set(one, (draws.get(one) ?? 0) + 1);
      }
      look(part.child);
    }
  };
  const nothing = () => undefined;
  Object.assign(window, { draws, __REACT_DEVTOOLS_GLOBAL_HOOK__: { supportsFiber: true, renderers: new Map(), inject: () => 1, checkDCE: nothing, onCommitFiberUnmount: nothing, onPostCommitFiberRoot: nothing, onCommitFiberRoot: (_: number, root: { current: Part }) => look(root.current) } });
});

// Counted and not timed, so that it says the same on a slow machine and on a fast one.
test("a week of nine hundred classes draws only what comes into sight, and draws it once", async ({ page }) => {
  await countDraws(page);
  await start(page, "/schedule");
  await page.waitForLoadState("networkidle");
  const drawn = () => page.evaluate(() => { const all = [...(window as unknown as { draws: Map<string, number> }).draws.values()]; return { classes: all.length, most: Math.max(...all) }; });
  const inPage = await page.locator(".cal-week [data-id]").count();
  expect(inPage).toBeGreaterThan(100);
  expect(inPage).toBeLessThan(450);
  expect(await drawn(), "opened").toEqual({ classes: inPage, most: 1 });

  const held = await page.locator(".cal-week").evaluate((el) => new Promise<number>((done) => {
    let most = 0;
    const next = () => {
      most = Math.max(most, el.querySelectorAll("[data-id]").length);
      if (el.scrollTop + el.clientHeight >= el.scrollHeight - 1) return done(most);
      el.scrollTop += 60;
      requestAnimationFrame(next);
    };
    next();
  }));
  expect(held, "in the page at once").toBeLessThan(450);
  await expect.poll(async () => (await drawn()).classes, "all of them came by").toBe(900);
  // Once when it comes near, and once more when it is the first that Tab goes to.
  expect((await drawn()).most, "scrolled").toBeLessThanOrEqual(2);
});

test("the name of a class is whole in the week, however wide the screen is", async ({ page }) => {
  await start(page, "/schedule");
  for (const width of [1024, 1280, 1440, 1728, 2560]) {
    await page.setViewportSize({ width, height: 1050 });
    const cut = () => page.locator(".cal-entry:not(.cancelled) b").evaluateAll((all) => [...new Set(all.filter((b) => b.scrollWidth > b.clientWidth && b.textContent!.length < 13).map((b) => b.textContent))]);
    await expect.poll(cut, `${width} wide`).toEqual([]);
  }
  // A small laptop has all seven days too.
  await page.setViewportSize({ width: 1024, height: 900 });
  await expect.poll(() => page.locator(".cal-week").evaluate((e) => e.scrollWidth - e.clientWidth), "days out of sight").toBe(0);
  const over = await page.locator(".cal-entry small > em").evaluateAll((all) => all.map((e) => e.getBoundingClientRect().left - e.closest(".cal-entry")!.querySelector(".cal-at")!.getBoundingClientRect().right));
  expect(over.length).toBeGreaterThan(0);
  expect(Math.min(...over)).toBeGreaterThanOrEqual(0);
});

test("a day of coaches starts with those who teach, and grey hours have a name", async ({ page }) => {
  await start(page, "/schedule?view=day&by=coach");
  const subs = page.locator(".cal-coach > :first-child > span:last-child");
  await expect(subs.nth(0)).toHaveText("1 class");
  await expect(subs.nth(8)).toHaveText(/^\d+ class/);
  await expect(page.getByText("Not working", { exact: true })).toBeVisible();
  const crew = page.getByRole("radiogroup", { name: "Coaches" }).or(page.getByRole("group", { name: "Coaches" }));
  await crew.getByRole("radio", { name: /^Free \d+/ }).click();
  await expect(subs.first()).toHaveText("No classes");
  await expect(page).toHaveURL(/who=free/);
  await crew.getByRole("radio", { name: /^Away \d+/ }).click();
  await expect(page.locator(".cal-hold").first()).toHaveText("Away");
});

test("a class in a closed room says so and is counted", async ({ page }) => {
  await start(page, "/schedule?view=day");
  await expect(block(page, /^Barbell Club, 12:15.*Turf.*Room closed/)).toContainText("Room closed");
  await page.getByRole("button", { name: "2 in a closed room" }).click();
  await expect(page.locator(".cal-block")).toHaveCount(2);
});

test("a coach is marked as away, and each class is settled in the same step", async ({ page }) => {
  const sent = await start(page, "/schedule?view=day&by=coach");
  // With the mouse itself, as a click of the test scrolls to what it presses.
  const along = () => page.locator(".cal-coaches").evaluate((e) => e.scrollLeft), was = await along(), at = await middle(page.getByRole("button", { name: "Mira Birch", exact: true }));
  expect(was).toBeGreaterThan(0);
  await page.mouse.click(at.box.x + 8, at.box.y + 6);
  await page.keyboard.press("Enter");
  const panel = page.locator(".panel").filter({ hasText: "Mira Birch is away" });
  await expect(panel).toBeVisible();
  expect(await along()).toBe(was);
  await expect(panel.getByRole("heading", { name: "3 classes need someone else" })).toBeVisible();
  expect(sent).toHaveLength(0);
  const choices = panel.getByRole("button", { name: /^What happens with/ });
  // Somebody who is not among the suggested ones is found by name.
  const before = await choices.first().textContent();
  await choices.first().click();
  await page.getByRole("menuitem", { name: "Another coach" }).click();
  await page.getByRole("dialog").getByLabel("Coach").click();
  await page.getByRole("option").last().click();
  await expect(page.getByRole("dialog", { name: /^A coach for/ })).toBeHidden();
  await expect(choices.first()).not.toHaveText(before!);
  await choices.nth(1).click();
  await page.getByRole("menuitemradio", { name: "Cancel the class" }).click();
  await expect(panel.getByRole("button", { name: /^Mark as away and settle/ })).toBeDisabled();
  await panel.getByLabel("Why classes are cancelled").fill("The coach is ill");
  await choices.nth(2).click();
  await page.getByRole("menuitemradio", { name: "Leave it open" }).click();
  // A class that is left open tells nobody.
  await expect(panel.getByLabel("Tell the 17 members booked or waiting")).toBeChecked();
  await panel.getByRole("button", { name: "Mark as away and settle 2" }).click();
  await expect(page.getByText("Mira Birch is marked as away. 2 classes are settled.")).toBeVisible();
  expect(sent.map((s) => s.path.replace(/instructors\/[^/]+/, "instructors/x"))).toEqual(["/v1/instructors/x/away", "/v1/schedule/uncovered"]);
  expect(sent[1]!.body.classes).toEqual([expect.objectContaining({ action: "assign", tell_coaches: true }), expect.objectContaining({ action: "cancel", tell_coaches: true, reason: "The coach is ill" })]);
  // The one that was left stands in the calendar as open.
  await expect(page.locator(".cal-coach").filter({ hasText: "Mira Birch" })).toContainText("Needs cover");
});

test("many classes go in parts, and a part without an answer goes again as the same one", async ({ page }) => {
  await start(page, "/schedule?view=day&by=coach");
  const first = page.waitForResponse(/away\/preview/);
  await page.getByRole("button", { name: "Mira Birch", exact: true }).click();
  await page.getByRole("menuitem", { name: "Mark as away" }).click();
  const seen = await (await first).json() as { classes: Record<string, unknown>[] };
  const classes = Array.from({ length: 120 }, (_, n) => ({ ...seen.classes[0]!, session_id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`, starts_local: `${new Date(Date.UTC(2027, 1, 1 + n)).toISOString().slice(0, 10)}T09:00` }));
  await page.route("**/away/preview?**", (route) => route.fulfill({ json: { ...seen, classes } }));
  const parts: { key: string; ids: string[]; set?: { id: string; more: boolean } }[] = [];
  await page.route("**/v1/schedule/uncovered", (route) => {
    const { classes: its, set } = route.request().postDataJSON() as { classes: { session_id: string; action: string }[]; set?: { id: string; more: boolean } };
    parts.push({ key: route.request().headers()["idempotency-key"]!, ids: its.map((c) => c.session_id), set });
    if (parts.length === 2) return route.abort();
    const made = its.map((c, n) => ({ session_id: c.session_id, action: c.action, done: n > 0, why: n ? null : "Ada Abara teaches it now.", version: 2, told_members: 0, told_coaches: 0 }));
    return route.fulfill({ json: { classes: made, done: made.length - 1, refused: 1 } });
  });
  const panel = page.locator(".panel");
  await panel.getByLabel("Only part of the time").check();
  await panel.getByRole("button", { name: "Mark as away and settle 120" }).click();
  await panel.getByRole("button", { name: "Send again" }).click();
  // Those that were refused stay, each with its reason.
  await expect(panel.getByRole("button", { name: "Settle 3 classes" })).toBeVisible();
  await expect(panel.getByText("Ada Abara teaches it now.")).toHaveCount(3);
  expect(parts.map((p) => p.ids.length)).toEqual([50, 50, 50, 20]);
  expect(parts[2]).toEqual(parts[1]);
  // The parts are one set, so that each coach hears once.
  expect(new Set(parts.map((p) => p.set!.id)).size).toBe(1);
  expect(parts.map((p) => p.set!.more)).toEqual([true, true, true, false]);
  expect(new Set(parts.map((p) => p.key)).size).toBe(3);
  expect(new Set(parts.flatMap((p) => p.ids)).size).toBe(120);
});

test("a month says of each day how much is on and what needs somebody", async ({ page }) => {
  await page.setViewportSize(wide);
  await openClub(page);
  await page.goto("/schedule?view=month");
  const day = page.locator(".cal-month [role=cell] > button[aria-description^='Wednesday, January 13,']");
  await expect(day).toHaveAccessibleDescription("Wednesday, January 13, 138 classes, 4 need cover, 1 no coach, 2 in a closed room, 3 not published");
  // Each day names the kinds in the same order.
  const kinds = await page.locator(".cal-month [role=cell]:not(.other)").evaluateAll((all) => all.map((c) => [...c.querySelectorAll(".cal-month-line")].map((l) => l.children[1]!.textContent).join()));
  expect(new Set(kinds).size).toBe(1);
  // Of the days of another month only how many classes there are.
  await expect(page.locator(".cal-month .other")).toHaveCount(4);
  await expect(page.locator(".cal-month .other .cal-month-line")).toHaveCount(0);
  await expect(page.locator(".cal-month .other").first()).toContainText("128 classes");
  await page.getByRole("button", { name: "Next month" }).click();
  await expect(page.getByRole("heading", { name: "February 2027" })).toBeVisible();
  await page.getByRole("button", { name: "Month before" }).click();
  await day.click();
  await expect(page.getByRole("heading", { name: "Wednesday, January 13" })).toBeVisible();
});

test("the list sorts, and what is chosen in it can be published and nothing else", async ({ page }) => {
  await page.setViewportSize(wide);
  const { sent } = (await openClub(page)) as unknown as { sent: Sent };
  await page.goto("/schedule?view=list&show=planned");
  await page.getByRole("button", { name: /^Class$/ }).click();
  await expect(page).toHaveURL(/sort=name/);
  const names = await page.locator("[data-row] .lead").allTextContents();
  expect(names).toEqual(names.toSorted((a, b) => a.localeCompare(b)));
  const rows = page.locator("[data-row]"), ids: string[] = [];
  for (const n of [0, 3, 6]) { ids.push((await rows.nth(n).getAttribute("data-row"))!); await rows.nth(n).locator(".pick").click(); }
  await page.getByRole("region", { name: "Chosen classes" }).getByRole("button", { name: "Publish" }).click();
  const look = page.getByRole("dialog", { name: "Publish 3 classes" });
  await look.getByRole("button", { name: "Publish 3 classes" }).click();
  await expect(page.getByText("3 classes are public.")).toBeVisible();
  // The parts that were sent hold the three and no other.
  const left = await page.evaluate(() => fetch("/v1/schedule?club_id=00000000-0000-4000-8000-000000000001&from=2027-01-11&to=2027-01-17").then((r) => r.json()) as Promise<{ sessions: { id: string; state: string }[] }>);
  expect(ids.every((id) => left.sessions.find((s) => s.id === id)?.state === "published")).toBe(true);
  expect(left.sessions.filter((s) => s.state === "planned").length).toBe(49 - 3);
  expect(sent.filter((s) => !s.body.dry_run).every((s) => s.body.seen)).toBe(true);
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`every view works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
    test.setTimeout(150_000);
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await openClub(page, 30);
    for (const where of ["view=day&by=room", "view=day&by=coach", "view=day&by=time", "view=day&by=club", "view=week&by=room", "view=week&by=coach", "view=month", "view=list"]) {
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto(`/schedule?${where}`);
        await expect(page.locator(".cal-shape")).toHaveCount(0);
        await expect(page.locator("main .bone")).toHaveCount(0);
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${where}, sideways at ${width}`).toBeLessThanOrEqual(0);
        const { violations } = await new AxeBuilder({ page }).analyze();
        expect.soft(violations.map((v) => `${where} ${width}: ${v.id}, ${v.nodes.length} times, ${v.nodes[0]?.failureSummary?.slice(0, 220)} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      }
    }
  });
}

test("a day of 250 clubs asks only for the clubs in sight", async ({ page }) => {
  await page.setViewportSize(wide);
  await openClub(page, 250);
  let asked = 0;
  page.on("request", (r) => { if (/\/v1\/schedule\?.*from=2027-01-13&to=2027-01-13/.test(r.url())) asked++; });
  await page.goto("/schedule?view=day&by=club");
  await expect(page.locator(".cal-club").filter({ hasText: "Tidewater Bay" }).first()).toContainText("3 need cover");
  expect(asked).toBeLessThan(40);
  await expect(page.getByText("EmptyFull")).toBeVisible();
  // The switch says what the list covers, and the chosen club is kept for the other views.
  const at = page.getByRole("button", { name: /^Shown: / });
  await expect(at).toHaveAccessibleName(/All 250 clubs/);
  await page.getByRole("button", { name: "Tidewater Pier", exact: true }).click();
  await expect(at).toHaveAccessibleName(/Tidewater Pier/);
  await page.getByRole("radio", { name: "By club" }).click();
  await expect(at).toHaveAccessibleName(/All 250 clubs/);
  await expect(page.locator(".cal-club").filter({ hasText: "Tidewater Harbour" })).toBeVisible();
  await page.getByRole("radio", { name: "By coach" }).click();
  await expect(at).toHaveAccessibleName(/Tidewater Pier/);
  await page.getByRole("radio", { name: "By club" }).click();
  // One chosen in the switch is opened as well.
  await at.click();
  await page.keyboard.type("Tidewater Quay");
  await page.getByRole("option", { name: /^Tidewater Quay(?! \d)/ }).first().click();
  await expect(at).toHaveAccessibleName(/Tidewater Quay/);
  await expect(page).toHaveURL(/by=room/);
  await page.getByRole("radio", { name: "By club" }).click();
  await page.getByLabel("Find a club").fill("grove 12");
  await expect(page.locator(".cal-club:not(.heads)")).toHaveCount(1);
  await page.getByRole("button", { name: "Tidewater Grove 12" }).click();
  await expect(page).toHaveURL(/by=room/);
});

test("on a phone the filters lead to classes in a closed room", async ({ page }) => {
  await start(page, "/schedule", { width: 390, height: 844 });
  await page.getByRole("button", { name: "Filters" }).click();
  await page.getByRole("button", { name: "2 classes in a closed room" }).click();
  await expect(page).toHaveURL(/show=closed/);
  await expect(page.locator(".cal-item")).toHaveCount(2);
});

test("the days of another week are never shown with these classes", async ({ page }) => {
  await start(page, "/schedule");
  let go = () => {};
  const held = new Promise<void>((done) => { go = done; });
  await page.route("**/v1/schedule?**from=2027-01-18**", async (route) => { await held; await route.fallback(); });
  await page.getByRole("button", { name: "Next week" }).click();
  await expect(page.getByRole("status", { name: "Loading" })).toBeVisible();
  await expect(page.locator(".cal-shape")).toContainText("Mon 18");
  await expect(page.locator(".cal-shape")).toContainText("Ride Studio 1");
  await expect(page.locator("[data-id]")).toHaveCount(0);
  go();
  await expect(page.locator("[data-id]").first()).toBeVisible();
});

const chloe = "00000000-0000-7000-8000-0000000c4c0e";
/** The invented clubs, and somebody at Tidewater Pier who wants to come to a class. */
async function forChloe(page: Page, path: string, refusals: { code: string; text: string; staff_may: boolean }[], size = wide) {
  await page.setViewportSize(size);
  await openClub(page, 4);
  const booked: unknown[] = [];
  const home = page.waitForResponse("**/v1/clubs").then(async (r) => ((await r.json()) as { id: string; name: string }[]).find((c) => c.name === "Tidewater Pier")!.id);
  await page.route(`**/v1/people/${chloe}`, async (route) => route.fulfill({ json: { id: chloe, first_name: "Chloe", last_name: "Abara", home_club_id: await home, status: "member", version: 1, flags: [], contacts: [], household: [], relationships: [], memberships: [], accounts: [], notes: [], old_ids: [] } }));
  await page.route("**/v1/bookings/check?**", (route) => route.fulfill({ json: { refusals, places_left: 3, waitlist_left: 5 } }));
  await page.route("**/v1/bookings", (route) => { booked.push(route.request().postDataJSON()); return route.fulfill({ json: { id: chloe, first_name: "Chloe", state: "booked", spot: null } }); });
  await page.goto(path);
  await expect(page.locator("[data-id]").first()).toBeVisible();
  return booked;
}
const theirs = (page: Page) => page.getByRole("status").filter({ hasText: "Booking for Chloe Abara" });

test("the calendar opened for a member books that member and leads back", async ({ page }) => {
  const booked = await forChloe(page, `/schedule?for=${chloe}`, [{ code: "no_cover", text: "Nothing covers this class.", staff_may: true }]);
  const at = page.getByRole("button", { name: /^Shown: / });
  await expect(theirs(page)).toBeVisible();
  await expect(at).toHaveAccessibleName(/Tidewater Pier/);
  // Whoever books moves nothing by accident.
  for (const name of ["Add a class", "Publish", "Choose several"]) await expect(page.getByRole("button", { name, exact: true })).toHaveCount(0);
  await page.getByRole("radio", { name: "Day" }).click();
  await page.getByRole("button", { name: "Next day" }).click();
  await page.reload();
  await expect(theirs(page)).toBeVisible();
  const free = page.locator(".cal-block.published:not(.past)").first(), id = await free.getAttribute("data-id");
  const from = await middle(free);
  await page.mouse.move(from.x, from.y); await page.mouse.down(); await page.mouse.move(from.x, from.y + 60, { steps: 4 });
  await expect(page.locator(".cal-ghost")).toBeHidden();
  await page.mouse.up();
  await page.locator(`.cal-block[data-id="${id}"]`).click();
  const panel = page.getByRole("complementary");
  await expect(panel.getByRole("button", { name: /Cancel class|^Change$|Book someone|Ask for cover/ })).toHaveCount(0);
  await panel.getByRole("button", { name: "Book Chloe" }).click();
  const form = page.getByRole("dialog"), book = form.getByRole("button", { name: "Book", exact: true });
  await expect(form).toContainText("Nothing covers this class.");
  await expect(book).toBeDisabled();
  await form.getByLabel("Let them in anyway because").fill("Trying the class once");
  await book.click();
  await expect(page).toHaveURL(`/members/${chloe}/bookings`);
  await expect(page.getByText("Chloe is booked.")).toBeVisible();
  expect(booked).toEqual([{ session_id: id, person_id: chloe, spot_id: null, or_wait: false, reason: "Trying the class once" }]);
});

test("a class the member may not book says why, and the way out keeps the day and the club", async ({ page }) => {
  await forChloe(page, `/schedule?view=day&day=2027-01-14&for=${chloe}`, [{ code: "age", text: "Only from 16 years on.", staff_may: false }]);
  await page.locator(".cal-block.published:not(.past)").first().click();
  await page.getByRole("button", { name: "Book Chloe" }).click();
  const form = page.getByRole("dialog");
  await expect(form).toContainText("Only from 16 years on.");
  await expect(form.getByRole("button", { name: "Book", exact: true })).toBeDisabled();
  await form.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Stop booking for Chloe" }).click();
  await expect(theirs(page)).toHaveCount(0);
  await expect(page).toHaveURL(/day=2027-01-14/);
  await expect(page).not.toHaveURL(/for=|at=/);
  await expect(page.getByRole("button", { name: /^Shown: / })).toHaveAccessibleName(/Tidewater Pier/);
  await expect(page.getByRole("button", { name: "Add a class" })).toBeVisible();
});

test("another club chosen while booking stays, and without the right to book nobody is booked", async ({ page }) => {
  await forChloe(page, `/schedule?for=${chloe}`, []);
  const at = page.getByRole("button", { name: /^Shown: / });
  await expect(at).toHaveAccessibleName(/Tidewater Pier/);
  await at.click();
  await page.keyboard.type("Tidewater Bay");
  await page.getByRole("option", { name: /^Tidewater Bay/ }).first().click();
  await page.reload();
  await expect(at).toHaveAccessibleName(/Tidewater Bay/);
  await expect(theirs(page)).toBeVisible();
  await page.route("**/v1/session", (route) => route.fulfill({ json: { id: chloe, name: "Grace Lin", email: "grace@example.com", kind: "staff", permissions: { "schedule.read": null, "people.read": null } } }));
  await page.reload();
  await expect(page.locator("[data-id]").first()).toBeVisible();
  await expect(theirs(page)).toHaveCount(0);
});

test("booking for a member works for everyone on a phone", async ({ page }) => {
  await forChloe(page, `/schedule?for=${chloe}`, [], { width: 390, height: 844 });
  await expect(theirs(page)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  await page.locator(".cal-item").last().click();
  await expect(page.getByRole("button", { name: "Book Chloe" })).toBeVisible();
});

/** The coaches come from the server, and what is typed is answered when `answer` is called. */
async function slowCoaches(page: Page, size = wide) {
  const names = ["Avery Lane", "Mira Birch", "Theo Marsh", "Mira Cole", ...Array.from({ length: 26 }, (_, n) => `Coach ${n + 1}`)], rows = names.map((name, n) => ({ id: `00000000-0000-7000-8000-00000000f0${n + 10}`, name }));
  const waiting: (() => void)[] = [];
  await start(page, "/schedule", size);
  await page.route("**/v1/find/coaches?**", async (route) => {
    const search = new URL(route.request().url()).searchParams.get("search") ?? "";
    if (search) await new Promise<void>((done) => { waiting.push(done); });
    await route.fulfill({ json: { rows: rows.filter((r) => r.name.toLowerCase().includes(search.toLowerCase())) } }).catch(() => undefined);
  });
  await page.getByRole("button", { name: "Add a class" }).click();
  const coach = page.getByRole("dialog").getByRole("button", { name: "Coach", exact: true }), list = page.getByRole("listbox", { name: "Coach" });
  return {
    coach, list,
    type: async (text: string) => { await coach.click(); await expect(list.getByRole("option")).toHaveCount(30); await page.keyboard.type(text); },
    asked: () => expect.poll(() => waiting.length).toBe(1),
    answer: () => { for (const go of waiting.splice(0)) go(); },
  };
}

test("a press on a name counts while the search is under way", async ({ page }) => {
  const { coach, list, type, asked, answer } = await slowCoaches(page);
  await type("mira");
  await asked();
  await expect(list).toHaveClass("old");
  await list.getByRole("option", { name: "Theo Marsh" }).click();
  await expect(coach).toHaveText("Theo Marsh");
  answer();
});

test("a press on a name counts when the answer comes in the middle of it", async ({ page }) => {
  const { coach, list, type, asked, answer } = await slowCoaches(page);
  await type("mira c");
  await asked();
  const at = await middle(list.getByRole("option", { name: "Mira Cole" }));
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  answer();
  await expect(list).toHaveAttribute("aria-busy", "false");
  await page.mouse.up();
  await expect(coach).toHaveText("Mira Cole");
});

test("the answer is shown once a press is let go beside the list", async ({ page }) => {
  const { coach, list, type, asked, answer } = await slowCoaches(page);
  await type("mira");
  await asked();
  const at = await middle(list.getByRole("option", { name: "Theo Marsh" }));
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  answer();
  await expect(list).toHaveAttribute("aria-busy", "false");
  await expect(list.getByRole("option")).toHaveCount(30);
  await page.mouse.move(4, 4);
  await page.mouse.up();
  await expect(list.getByRole("option")).toHaveText([/Mira Birch/, /Mira Cole/]);
  await expect(coach).toHaveText("Nobody yet");
});

test.describe("with a finger", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: phone });
  test("the list scrolls and shows the answer after it, and a tap chooses", async ({ page }) => {
    const { coach, list, type, asked, answer } = await slowCoaches(page, phone);
    await type("mira");
    await asked();
    const at = await middle(list.getByRole("option", { name: "Coach 4", exact: true }));
    const cdp = await page.context().newCDPSession(page);
    const touch = (what: "touchStart" | "touchMove" | "touchEnd", y?: number) => cdp.send("Input.dispatchTouchEvent", { type: what, touchPoints: y === undefined ? [] : [{ x: at.x, y }] });
    await touch("touchStart", at.y);
    for (const by of [10, 30, 60, 100, 140]) await touch("touchMove", at.y - by);
    await expect.poll(() => list.evaluate((l) => l.scrollTop)).toBeGreaterThan(40);
    answer();
    await expect(list.getByRole("option")).toHaveText([/Mira Birch/, /Mira Cole/]);
    await touch("touchEnd");
    await expect(coach).toHaveText("Nobody yet");
    await list.getByRole("option", { name: "Mira Cole" }).tap();
    await expect(coach).toHaveText("Mira Cole");
  });
});

test("Enter right after the last letter takes what was typed, not what stood there before", async ({ page }) => {
  const { coach, list, type, asked, answer } = await slowCoaches(page);
  await type("theo");
  await page.keyboard.press("Enter");
  await asked();
  await expect(list).toBeVisible();
  answer();
  await expect(coach).toHaveText("Theo Marsh");
  await expect(list).toBeHidden();
});

test("forty floors in six parts each are drawn within 300 milliseconds", async ({ page }) => {
  await page.setViewportSize(wide);
  await openClub(page);
  const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`, days = ["11", "12", "13", "14", "15", "16", "17"];
  let made = 0;
  await page.route("**/v1/schedule/setup", async (route) => {
    const floors = Array.from({ length: 40 }, (_, f) => Array.from({ length: 7 }, (_, p) => ({
      ...known.spaces[0]!, id: id(900_000 + f * 10 + p), name: p ? `Field ${f + 1}, sixth ${p}` : `Field ${f + 1}`, kind: "hall", setup_minutes: 10, clearing_minutes: 15, cells: p ? [p] : [1, 2, 3, 4, 5, 6],
      rows: 2, across: 3, part_of: p ? id(900_000 + f * 10) : null, touches: p ? [id(900_000 + f * 10)] : Array.from({ length: 6 }, (_, k) => id(900_001 + f * 10 + k)),
    }))).flat();
    await route.fulfill({ json: { ...known, spaces: floors } });
  });
  await page.route((url) => url.pathname === "/v1/schedule", async (route) => {
    const q = new URL(route.request().url()).searchParams, t = timetable(q.get("from")!, q.get("to")!), one = t.sessions[0] ?? timetable("2027-01-12", "2027-01-12").sessions[0]!;
    const sessions = days.map((d) => `2027-01-${d}`).filter((d) => d >= q.get("from")! && d <= q.get("to")!).flatMap((day) => Array.from({ length: 40 }, (_, f) => [0, 1, 2, 3].map((p) => {
      const clock = ["09:00", "11:00", "11:00", "13:00"][p]!, space = p ? p * 2 - 1 : 0;
      return { ...one, id: id(800_000 + Number(day.slice(-2)) * 1000 + f * 4 + p), on_date: day, space_id: id(900_000 + f * 10 + space), space: "", starts_local: `${day}T${clock}`, starts_at: `${day}T${clock}:00-05:00`, minutes: 60, setup_minutes: 10, turnover_minutes: 15, staff: [], needs_coach: false, uncovered: false, state: "published" as const };
    })).flat());
    made = Math.max(made, sessions.length);
    await route.fulfill({ json: { ...t, sessions, holds: [], busy: [] } });
  });
  await page.goto("/schedule?by=room&day=2027-01-12");
  await expect(page.locator("[data-id]").first()).toBeVisible();
  expect(made).toBe(1120);
  await page.getByRole("radio", { name: "Day" }).click();
  await expect(page.locator(".cal-block").first()).toBeVisible();
  await page.screenshot({ path: "shots/forty-floors-day.png" });
  // Both are known by now, so this is what the page itself takes, until the picture stands.
  const takes = (to: "Day" | "Week") => page.evaluate((name) => new Promise<number>((done) => {
    const from = performance.now(), there = name === "Day" ? ".cal-block[data-id]" : ".cal-entry[data-id]";
    [...document.querySelectorAll<HTMLElement>(".segments label")].find((e) => e.textContent?.trim() === name)!.click();
    const look = () => (document.querySelector(there) ? requestAnimationFrame(() => done(performance.now() - from)) : requestAnimationFrame(look));
    requestAnimationFrame(look);
  }), to);
  const week: number[] = [], day: number[] = [];
  for (let n = 0; n < 5; n++) { week.push(await takes("Week")); day.push(await takes("Day")); }
  await takes("Week");
  await page.screenshot({ path: "shots/forty-floors-week.png" });
  const middleOf = (all: number[]) => Math.round(all.toSorted((a, b) => a - b)[2]!);
  console.log(`forty floors in six parts: week ${middleOf(week)} ms, day ${middleOf(day)} ms, each of ${week.map(Math.round)} and ${day.map(Math.round)}`);
  expect.soft(middleOf(week), "the week").toBeLessThan(300);
  expect.soft(middleOf(day), "the day").toBeLessThan(300);
});
