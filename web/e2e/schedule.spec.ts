import { expect, type Locator, type Page } from "@playwright/test";
import { test } from "./sign-in";

type Session = { id: string; name: string; starts_local: string; minutes: number; turnover_minutes: number; space_id: string | null; state: string; taken: number; capacity: number; staff: { instructor_id: string }[] };
type Week = { sessions: Session[]; now_local: string };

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

test("the heading of a day in the week opens that day", async ({ page }) => {
  const from = mondayIn(1), day = shift(from, 3), space = (await weekOf(page, from)).sessions.find((s) => s.space_id)!.space_id;
  for (const more of ["", `&room=${space}`]) {
    await page.goto(`/schedule?view=week&day=${from}${more}`);
    await page.getByRole("main").getByRole("link", { name: `Thu ${Number(day.slice(8))}`, exact: true }).click();
    await expect(page.getByRole("navigation", { name: "Days" }).locator("[aria-current=date]")).toContainText(String(Number(day.slice(8))));
    expect(new URL(page.url()).searchParams.get("room")).toBe(more ? space : null);
  }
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
  await form.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("Mat Pilates");
  await page.getByRole("option", { name: /Mat Pilates/ }).first().click();
  await form.getByLabel("Starts at").fill("14:00");
  await form.getByRole("button", { name: /^Add/ }).last().click();
  await expect(form).toHaveCount(0);
  const row = page.locator(".agenda tr", { hasText: "Mat Pilates" }).filter({ hasText: "2:00 PM" });
  await expect(row).toContainText("Planned");
  await expect(row).toContainText("No coach");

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

type Going = { person_id: string; enrolment_id: string | null };
type Booked = { id: string; session_id: string };
const said = (s: Pick<Session, "starts_local">) => new Date(`${s.starts_local}:00Z`).toLocaleDateString("en-US", { weekday: "long", month: "long", day: "numeric", timeZone: "UTC" });
const starts = (s: Pick<Session, "starts_local">) => new Date(`${s.starts_local}:00Z`).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit", timeZone: "UTC" });
const mine = async (page: Page, person: string) => (await get<{ upcoming: Booked[] }>(page, `/v1/people/${person}/bookings`)).upcoming;

/** Someone who is booked into a class, booked into it again on a later day. */
async function twice(page: Page) {
  const all = (await Promise.all([1, 2].map((n) => weekOf(page, mondayIn(n))))).flatMap((w) => w.sessions).filter((s) => s.state === "published").sort((a, b) => minute(a) - minute(b));
  for (const first of all.filter((s) => s.taken > 0)) {
    const later = all.filter((s) => s.name === first.name && s.taken < s.capacity && s.starts_local.slice(0, 10) > first.starts_local.slice(0, 10));
    if (!later.length) continue;
    const { roster } = await get<{ roster: Going[] }>(page, `/v1/schedule/sessions/${first.id}`);
    for (const { person_id } of roster.filter((r) => !r.enrolment_id)) {
      for (const second of later) {
        const c = await get<{ already: string | null; places_left: number; refusals: { staff_may: boolean }[] }>(page, `/v1/bookings/check?session_id=${second.id}&person_id=${person_id}`);
        if (c.already || c.places_left <= 0 || c.refusals.some((r) => !r.staff_may)) continue;
        const made = await page.request.post("/v1/bookings", { headers: { "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID() }, data: { session_id: second.id, person_id, reason: c.refusals.length ? "Asked at the desk" : null } });
        expect(made.ok(), await made.text()).toBe(true);
        return { person: person_id, first, second };
      }
    }
  }
  throw new Error("Nobody can be booked into one class on two days.");
}

test("on a phone, two bookings of one class are told apart, and the right one is cancelled", async ({ page }) => {
  const { person, first, second } = await twice(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/members/${person}/bookings`);
  const row = (s: Session) => page.getByRole("table", { name: "Coming up" }).getByRole("row").filter({ has: page.locator(`a[href*="class=${s.id}"]`) });
  // Only what can be seen counts, not the columns a phone leaves out.
  for (const s of [first, second]) for (const words of [said(s), starts(s)]) await expect(row(s)).toContainText(words, { useInnerText: true });
  await expect(row(second)).toContainText(/Spot|Booked/, { useInnerText: true });

  await row(second).getByRole("button", { name: /^Cancel/ }).click();
  const sure = page.getByRole("dialog");
  await expect(sure).toContainText(said(second));
  await expect(sure).toContainText(starts(second));
  await expect(sure).not.toContainText(said(first));
  await sure.getByRole("button", { name: "Cancel booking" }).click();
  await expect(row(second)).toHaveCount(0);
  await expect(row(first)).toHaveCount(1);
  const left = (await mine(page, person)).map((b) => b.session_id);
  expect(left).toContain(first.id);
  expect(left).not.toContain(second.id);
});

test("on a phone, a request to rent says which room and when", async ({ page }) => {
  const asked = await get<{ space: string; starts_local: string }[]>(page, `/v1/rentals?club_id=${await harbour(page)}`);
  expect(asked.length).toBeGreaterThan(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/closures/requests");
  const rows = page.getByRole("table", { name: "Requests to rent" }).locator("tbody tr");
  await expect(rows).toHaveCount(asked.length);
  for (const [n, r] of asked.entries()) for (const words of [said(r), starts(r), r.space]) await expect(rows.nth(n)).toContainText(words, { useInnerText: true });
});

test("a game says who plays, and never that it has no coach", async ({ page }) => {
  const club = await harbour(page);
  const programs = (await get<{ offerings: { id: string; team_size: number | null }[] }[]>(page, `/v1/seasons?club_id=${club}`)).flatMap((s) => s.offerings);
  const { games } = await get<{ games: Session[] }>(page, `/v1/programs/${programs.find((o) => o.team_size)!.id}`);
  const game = games.filter((g) => g.state === "published" && !g.staff.length).sort((a, b) => minute(a) - minute(b)).at(-1)!;
  const day = game.starts_local.slice(0, 10);
  const row = page.locator(".agenda tr", { hasText: game.name }), block = page.locator(`[data-session="${game.id}"]`);
  const fine = async (its: Locator) => {
    await expect(its).toContainText(game.name);
    await expect(its).not.toContainText(/No coach|Find cover|Needs cover/);
  };
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.goto(`/schedule?day=${day}`);
    await fine(row);
    await page.goto(`/schedule?view=week&day=${day}`);
    await fine(width === 390 ? row : block);
    await page.goto(`/schedule?day=${day}&class=${game.id}`);
    await expect(page.locator(".drawer")).toContainText("booked");
    await fine(page.locator(".drawer"));
  }
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(`/schedule?view=week&day=${day}&room=${game.space_id}`);
  await fine(block);
  await page.goto(`/rooms?day=${day}`);
  await fine(block);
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
