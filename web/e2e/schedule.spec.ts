import AxeBuilder from "@axe-core/playwright";
import { expect, type Locator, type Page, test as plain } from "@playwright/test";
import { link } from "./sign-in";

type Session = { id: string; name: string; starts_local: string; minutes: number; space_id: string | null; state: string; taken: number; capacity: number; staff: { instructor_id: string }[] };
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
test.describe.configure({ mode: "serial" });

const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const harbour = async (page: Page) => (await get<{ id: string; name: string }[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
const shift = (day: string, n: number) => new Date(Date.parse(`${day}T00:00:00Z`) + n * 86_400_000).toISOString().slice(0, 10);
/** The Monday of a week from now on, so that every day of it is still to come. */
const mondayIn = (weeks: number) => { const now = new Date(); return shift(now.toISOString().slice(0, 10), 1 - (now.getUTCDay() || 7) + 7 * weeks); };
const rooms = async (page: Page) => (await get<{ spaces: { id: string; club_id: string; name: string }[] }>(page, "/v1/schedule/setup")).spaces;
const weekOf = async (page: Page, from: string) => get<Week>(page, `/v1/schedule?club_id=${await harbour(page)}&from=${from}&to=${shift(from, 6)}`);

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
  await page.setViewportSize({ width: 1440, height: 1400 });
  const from = mondayIn(5);
  const room = (await rooms(page)).find((r) => r.name === "Studio 2")!;
  await page.goto(`/schedule?view=week&day=${from}&room=${room.id}`);
  const its = (await weekOf(page, from)).sessions.filter((s) => s.space_id === room.id && s.starts_local.startsWith(from)).sort((a, b) => a.starts_local.localeCompare(b.starts_local));
  const first = its[0]!, second = its[1]!;
  const block = page.locator(`[data-session="${first.id}"]`), other = page.locator(`[data-session="${second.id}"]`);
  await block.scrollIntoViewIfNeeded();
  const target = (await other.boundingBox())!;
  await drag(page, block, target.x + 30, target.y + 20);
  await expect(page.locator(".tt-says")).toContainText(second.name);
  await page.mouse.up();
  expect((await weekOf(page, from)).sessions.find((s) => s.id === first.id)!.starts_local).toBe(first.starts_local);

  const at = (await block.boundingBox())!;
  await drag(page, block, at.x + 20, at.y + 10 + 72);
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
  const from = mondayIn(5);
  const room = (await rooms(page)).find((r) => r.name === "Studio 2")!;
  await page.goto(`/schedule?view=week&day=${from}&room=${room.id}`);
  const s = (await weekOf(page, from)).sessions.find((x) => x.space_id === room.id && x.starts_local.startsWith(from))!;
  const block = page.locator(`[data-session="${s.id}"] button`);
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
  const row = page.locator(".agenda tr", { hasText: "Mat Pilates" }).filter({ hasText: "14:00" });
  await expect(row).toContainText("Planned");

  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByRole("region", { name: /What becomes/ })).toContainText("Mat Pilates");
  await page.getByRole("dialog").getByRole("button", { name: /^Publish/ }).click();
  await expect(row).not.toContainText("Planned");

  await row.getByRole("button", { name: "Mat Pilates" }).click();
  const panel = page.locator(".drawer");
  await panel.getByRole("button", { name: "Book someone" }).click();
  await page.getByRole("combobox", { name: "Person" }).fill("a");
  await page.getByRole("option").first().click();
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

const places: Record<string, string> = {
  "the day": "/schedule", "the week": "/schedule?view=week", "the weekly plan": "/weekly", programs: "/programs", rooms: "/rooms", coaches: "/coaches", cover: "/coaches/cover", pay: "/coaches/pay",
  closures: "/closures", "requests to rent": "/closures/requests", "what is taught": "/schedule-setup", "booking rules": "/schedule-setup/rules", levels: "/schedule-setup/levels", "my day": "/my-day",
};
for (const colorScheme of ["light", "dark"] as const) for (const [name, path] of Object.entries(places)) {
  test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      if (width === 1024) continue;
      const { violations } = await new AxeBuilder({ page }).analyze();
      expect(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    }
  });
}
