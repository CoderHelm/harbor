import { expect, type Locator, type Page, test as plain } from "@playwright/test";
import { link } from "./sign-in";

type Session = { id: string; name: string; starts_local: string; minutes: number; turnover_minutes: number; space_id: string | null; state: string; taken: number; capacity: number; staff: { instructor_id: string }[] };
type Week = { sessions: Session[]; now_local: string };

/** Each worker signs in once and keeps the session for its tests. */
const test = plain.extend<object, { session: Awaited<ReturnType<import("@playwright/test").BrowserContext["storageState"]>> }>({
  session: [async ({ browser }, use) => {
    const page = await browser.newPage();
    await page.goto(link());
    await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
    await use(await page.context().storageState());
    await page.close();
  }, { scope: "worker" }],
  storageState: ({ session }, use) => use(session),
});
// These change the same club, so they run one after another.
test.describe.configure({ mode: "default" });

const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const harbour = async (page: Page) => (await get<{ id: string; name: string }[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
const shift = (day: string, n: number) => new Date(Date.parse(`${day}T00:00:00Z`) + n * 86_400_000).toISOString().slice(0, 10);
/** The Monday of a week from now on, so that every day of it is still to come. */
const mondayIn = (weeks: number) => { const now = new Date(); return shift(now.toISOString().slice(0, 10), 1 - (now.getUTCDay() || 7) + 7 * weeks); };
const weekOf = async (page: Page, from: string) => get<Week>(page, `/v1/schedule?club_id=${await harbour(page)}&from=${from}&to=${shift(from, 6)}`);

const minute = (s: Session) => Date.parse(`${s.starts_local}:00Z`) / 60_000;
/** Whether a class can start so many minutes later with its room and its coaches free. */
const fits = (all: Session[], s: Session, by: number) => all.every((o) => {
  if (o.id === s.id || o.state === "cancelled") return true;
  const from = minute(s) + by, apart = from >= minute(o) + o.minutes + o.turnover_minutes || minute(o) >= from + s.minutes + s.turnover_minutes;
  return apart || (o.space_id !== s.space_id && !o.staff.some((x) => s.staff.some((y) => y.instructor_id === x.instructor_id)));
});
/** Two classes of one room on one day, the first free to start as much later as asked. */
async function pair(page: Page, by: number) {
  for (const from of [mondayIn(1), mondayIn(2)]) {
    const all = (await weekOf(page, from)).sessions.filter((s) => s.state !== "cancelled").sort((a, b) => minute(a) - minute(b));
    for (const first of all) {
      const second = all.find((s) => s.id !== first.id && s.space_id && s.space_id === first.space_id && s.starts_local.slice(0, 10) === first.starts_local.slice(0, 10) && minute(s) > minute(first));
      if (second && first.minutes >= 45 && fits(all, first, by)) return { from, first, second };
    }
  }
  throw new Error("No room has two classes on one day in the next two weeks.");
}

test.beforeEach(async ({ page }) => {
  const club = await harbour(page);
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
});

const drag = async (page: Page, from: Locator, x: number, y: number) => {
  const box = (await from.boundingBox())!;
  await page.mouse.move(box.x + 20, box.y + 10);
  await page.mouse.down();
  await page.mouse.move(box.x + 30, box.y + 20, { steps: 3 });
  await page.mouse.move(x, y, { steps: 8 });
};

test("the day leads to a class, and the panel to its people", async ({ page }) => {
  const day = mondayIn(1);
  await page.goto(`/schedule?day=${day}`);
  await expect(page.getByRole("navigation", { name: "Days" }).locator("[aria-current=date]")).toContainText(String(Number(day.slice(8))));
  await page.getByRole("button", { name: "Ride 45" }).first().click();
  const panel = page.getByRole("dialog", { name: "Ride 45" }).or(page.locator(".drawer"));
  await expect(panel.first()).toContainText("booked");
  await page.keyboard.press("Escape");
  await expect(page.locator(".drawer")).toHaveCount(0);
});

test("a class moves with the pointer, a clash is named, and undo puts it back", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 2200 });
  const { from, first, second } = await pair(page, 60);
  await page.goto(`/schedule?view=week&day=${from}&room=${first.space_id}`);
  const block = page.locator(`[data-session="${first.id}"]`), other = page.locator(`[data-session="${second.id}"]`);
  await block.scrollIntoViewIfNeeded();
  const target = (await other.boundingBox())!;
  await drag(page, block, target.x + 30, target.y + 20);
  await expect(page.locator(".tt-says")).toContainText(second.name);
  await page.mouse.up();
  expect((await weekOf(page, from)).sessions.find((s) => s.id === first.id)!.starts_local).toBe(first.starts_local);

  const at = (await block.boundingBox())!;
  await drag(page, block, at.x + 20, at.y + 10 + 96);
  await expect(page.locator(".tt-says")).not.toHaveClass(/no/);
  await page.mouse.up();
  const ask = page.getByRole("button", { name: "Move class" });
  await ask.click({ timeout: 2000 }).catch(() => undefined);
  await expect(page.getByText(/is now/)).toBeVisible();
  expect((await weekOf(page, from)).sessions.find((s) => s.id === first.id)!.starts_local).not.toBe(first.starts_local);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(async () => (await weekOf(page, from)).sessions.find((s) => s.id === first.id)!.starts_local).toBe(first.starts_local);
});

test("the keys do what the pointer does, and say it", async ({ page }) => {
  const { from, first } = await pair(page, -10);
  await page.goto(`/schedule?view=week&day=${from}&room=${first.space_id}`);
  const block = page.locator(`[data-session="${first.id}"] button`);
  await block.focus();
  await page.keyboard.press("m");
  await expect(page.getByRole("status").filter({ hasText: "picked up" })).toHaveCount(1);
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(page.getByRole("status").filter({ hasText: "Free." })).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("status").filter({ hasText: "stays where it was" })).toHaveCount(1);
  await expect(page.locator(".drawer")).toHaveCount(0);
});

test("a class is added, stays planned, is published, takes a booking, and is cancelled with a reason", async ({ page }) => {
  const day = shift(mondayIn(3), 6);
  await page.goto(`/schedule?day=${day}`);
  await page.getByRole("button", { name: "Add a class" }).first().click();
  const form = page.getByRole("dialog");
  await form.getByLabel("Class", { exact: true }).selectOption({ label: "Mat Pilates" });
  await form.getByLabel("Starts at").fill("14:00");
  await form.getByRole("button", { name: /^Add/ }).last().click();
  await expect(form).toHaveCount(0);
  const row = page.locator(".agenda tr", { hasText: "Mat Pilates" }).filter({ hasText: "2:00 PM" });
  await expect(row).toContainText("Planned");

  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByRole("region", { name: /What becomes/ })).toContainText("Mat Pilates");
  await page.getByRole("dialog").getByRole("button", { name: /^Publish/ }).click();
  await expect(row).not.toContainText("Planned");

  await row.getByRole("button", { name: "Mat Pilates" }).click();
  const panel = page.locator(".drawer");
  await panel.getByRole("button", { name: "Book someone" }).click();
  await page.getByRole("combobox", { name: "Person" }).fill("Calloway");
  await page.getByRole("listbox", { name: "People" }).getByRole("option").first().click();
  const why = page.getByLabel("Let them in anyway because");
  await expect(page.locator(".standing")).toBeVisible();
  if (await why.count()) await why.fill("Trying the class once");
  await page.getByRole("dialog").getByRole("button", { name: "Book", exact: true }).click();
  await expect(panel).toContainText("1 of 14 booked");

  await panel.getByRole("button", { name: "Cancel class" }).click();
  await page.getByLabel("Reason").fill("The coach is ill");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel class" }).click();
  await expect(panel).toContainText("The coach is ill");
});

test("a season is copied after a look at what is made", async ({ page }) => {
  await page.goto("/programs");
  await page.getByRole("button", { name: /^Change / }).first().click();
  await page.getByRole("menuitem", { name: "Copy to a new season" }).click();
  const name = `Copied term ${Date.now()}`;
  await page.getByLabel("Name of the new season").fill(name);
  await expect(page.getByRole("dialog")).toContainText("What is made");
  await page.getByRole("button", { name: "Make the season" }).click();
  await expect(page.getByRole("heading", { name })).toBeVisible();
});

test("three hundred classes in a week stay quick", async ({ page }) => {
  const from = mondayIn(1);
  const real = await weekOf(page, from);
  const seed = real.sessions[0]!;
  const sessions = Array.from({ length: 300 }, (_, n) => ({ ...seed, id: `00000000-0000-7000-8000-${String(n).padStart(12, "0")}`, state: "published", taken: 0, waiting: 0, starts_local: `${shift(from, n % 7)}T${String(6 + (Math.floor(n / 7) % 15)).padStart(2, "0")}:00` }));
  await page.route("**/v1/schedule?*", (route) => route.fulfill({ json: { ...real, holds: [], sessions } }));
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(`/schedule?view=week&day=${from}`);
  await expect(page.locator(".hours [data-session]")).toHaveCount(300);
  const block = page.locator(".hours [data-session]").first();
  await block.scrollIntoViewIfNeeded();
  await page.evaluate(() => {
    const w = window as unknown as { slow: number[] };
    w.slow = [];
    let last = performance.now();
    const tick = (now: number) => { w.slow.push(now - last); last = now; requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
  });
  const box = (await block.boundingBox())!;
  await drag(page, block, box.x + 700, box.y + 300);
  await drag(page, block, box.x + 200, box.y + 100);
  const frames = (await page.evaluate(() => (window as unknown as { slow: number[] }).slow)).sort((a, b) => a - b);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  // Half of the frames under two refreshes, on a shared machine without a graphics card.
  expect(frames[Math.floor(frames.length / 2)]!).toBeLessThan(34);
});
