import { expect, type Locator, type Page } from "@playwright/test";
import { across } from "./across";
import { test } from "./sign-in";

type Session = { id: string; name: string; starts_local: string; minutes: number; turnover_minutes: number; space_id: string | null; state: string; taken: number; capacity: number; staff: { instructor_id: string }[] };
type Week = { sessions: Session[]; now_local: string };

// These change the same club, so they run one after another.
test.describe.configure({ mode: "default" });

const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const harbour = async (page: Page) => (await get<{ id: string; name: string }[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
const shift = (day: string, n: number) => new Date(Date.parse(`${day}T00:00:00Z`) + n * 86_400_000).toISOString().slice(0, 10);
/** The Monday of a week from now on, so that every day of it is still to come. */
const mondayIn = (weeks: number) => {
  // The day at the club, which on an evening is the day before the one in UTC.
  const today = new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: "America/New_York" }).format(new Date());
  return shift(today, 1 - (new Date(`${today}T00:00:00Z`).getUTCDay() || 7) + 7 * weeks);
};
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

/** One class in the calendar, wherever it is drawn. */
const its = (page: Page, id: string) => page.locator(`[data-id="${id}"], [data-row="${id}"]`).first();
/** Opens a day by room with nothing but one room in it, tall enough for all its hours. */
const roomOn = async (page: Page, s: Session) => {
  await page.setViewportSize({ width: 1728, height: 2200 });
  await page.goto(`/schedule?view=day&by=room&day=${s.starts_local.slice(0, 10)}&room=${s.space_id}`);
  await expect(its(page, s.id)).toBeVisible();
};
/** Takes a class with the mouse and holds it so far from where it was. */
const pull = async (page: Page, from: Locator, x: number, y: number) => {
  const box = (await from.boundingBox())!;
  await page.mouse.move(box.x + 20, box.y + 10);
  await page.mouse.down();
  await page.mouse.move(box.x + 20 + x / 2, box.y + 10 + y / 2, { steps: 4 });
  await page.mouse.move(box.x + 20 + x, box.y + 10 + y, { steps: 6 });
};
const startOf = async (page: Page, from: string, id: string) => (await weekOf(page, from)).sessions.find((s) => s.id === id)!.starts_local;

test("the list leads to a class, and its panel closes with Escape", async ({ page }) => {
  await page.goto(`/schedule?view=list&day=${mondayIn(1)}&q=Ride`);
  await page.locator("[data-row]").filter({ hasText: "Ride 45" }).first().click();
  const panel = page.getByRole("complementary", { name: "Ride 45" });
  await expect(panel).toContainText("booked");
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
});

test("the heading of a day in the week opens that day", async ({ page }) => {
  const from = mondayIn(1), day = shift(from, 3), space = (await weekOf(page, from)).sessions.find((s) => s.space_id)!.space_id;
  for (const more of ["", `&room=${space}`]) {
    await page.goto(`/schedule?view=week&by=room&day=${from}${more}`);
    await page.getByRole("button", { name: new RegExp(`^Thu ${Number(day.slice(8))}`) }).click();
    await expect(page).toHaveURL(new RegExp(`day=${day}`));
    await expect(page).toHaveURL(/view=day/);
    expect(new URL(page.url()).searchParams.get("room")).toBe(more ? space : null);
  }
});

test("a class moves with the pointer, a clash is named, and undo puts it back", async ({ page }) => {
  const { from, first, second } = await pair(page, 60);
  await roomOn(page, first);
  const at = (await its(page, first.id).boundingBox())!, other = (await its(page, second.id).boundingBox())!, ghost = page.locator(".cal-ghost");
  await pull(page, its(page, first.id), 0, other.y - at.y);
  await expect(ghost).toContainText(second.name);
  await page.mouse.up();
  await expect(page.getByText(new RegExp(`${first.name} was not moved`))).toBeVisible();
  expect(await startOf(page, from, first.id)).toBe(first.starts_local);

  // Two classes of one room stand as far apart as they start, which gives the height of an hour.
  const hour = (other.y - at.y) / (minute(second) - minute(first)) * 60;
  await pull(page, its(page, first.id), 0, hour);
  await expect(ghost).not.toHaveClass(/wrong/);
  await page.mouse.up();
  const sure = page.getByRole("button", { name: "Change class" });
  await sure.or(page.getByText(/is now/)).first().waitFor();
  if (await sure.isVisible()) await sure.click();
  await expect(page.getByText(/is now/)).toBeVisible();
  expect(minute({ ...first, starts_local: await startOf(page, from, first.id) }) - minute(first)).toBe(60);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => startOf(page, from, first.id)).toBe(first.starts_local);
});

test("the keys do what the pointer does, and say it", async ({ page }) => {
  const { from, first } = await pair(page, -10);
  await roomOn(page, first);
  await its(page, first.id).focus();
  await page.keyboard.press("m");
  await expect(page.getByRole("status").filter({ hasText: "picked up" })).toHaveCount(1);
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(page.getByRole("status").filter({ hasText: "Free." })).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.locator(".cal-ghost")).toBeHidden();
  expect(await startOf(page, from, first.id)).toBe(first.starts_local);
});

test("a class is added, stays planned, is published, takes a booking, and is cancelled with a reason", async ({ page }) => {
  const day = shift(mondayIn(3), 6);
  await page.goto(`/schedule?view=list&day=${day}&q=Mat Pilates`);
  await page.getByRole("button", { name: "Add a class" }).click();
  const form = page.getByRole("dialog", { name: "Add a class" });
  await form.getByLabel("Class", { exact: true }).click();
  await page.keyboard.type("Mat Pilates");
  await page.getByRole("option", { name: /Mat Pilates/ }).first().click();
  await form.getByLabel("Starts at").fill("14:00");
  await form.getByRole("button", { name: /^Add/ }).last().click();
  await expect(form).toHaveCount(0);
  const row = page.locator("[data-row]").filter({ hasText: "Mat Pilates" }).filter({ hasText: "2:00 PM" });
  await expect(row).toContainText("No coach, not published");

  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByRole("region", { name: /What becomes/ })).toContainText("Mat Pilates");
  await page.getByRole("dialog").getByRole("button", { name: /^Publish/ }).click();
  await expect(row).not.toContainText("not published");

  await row.click();
  const panel = page.getByRole("complementary", { name: "Mat Pilates" });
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
  const block = its(page, game.id), panel = page.getByRole("complementary", { name: game.name }), named = `q=${encodeURIComponent(game.name)}`;
  const fine = async (where: Locator) => {
    await expect(where).toContainText(game.name);
    await expect(where).not.toContainText(/No coach|Needs cover|Cover/);
  };
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    for (const view of ["list", "week"]) {
      await page.goto(`/schedule?view=${view}&by=room&day=${day}&${named}`);
      await fine(block);
    }
    await page.goto(`/schedule?view=list&day=${day}&class=${game.id}`);
    await expect(panel).toContainText("booked");
    await fine(panel);
  }
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(`/rooms?day=${day}`);
  await fine(page.locator(`[data-session="${game.id}"]`));
});

test("a season is copied after a look at what is made", async ({ page }) => {
  await page.goto("/programs");
  await page.getByRole("button", { name: /^Change / }).first().click();
  await page.getByRole("menuitem", { name: "Copy to a new season" }).click();
  const name = `Copied term ${Date.now()}`;
  await page.getByLabel("Name of the new season").fill(name);
  await expect(page.getByRole("dialog")).toContainText("What will be created");
  await page.getByRole("button", { name: "Create season" }).click();
  await expect(page.getByRole("heading", { name })).toBeVisible();
});

test("a member is booked from the calendar that was opened for them", async ({ page }) => {
  const found = await get<{ people: { id: string; first_name: string; last_name: string }[] }>(page, "/v1/people?search=Calloway&limit=8"), who = found.people[0]!, from = mondayIn(1);
  const open = (await weekOf(page, from)).sessions.filter((s) => s.state === "published" && s.taken < s.capacity);
  let chosen: Session | undefined;
  for (const s of open) {
    const c = await get<{ already?: string; refusals: { staff_may: boolean }[] }>(page, `/v1/bookings/check?session_id=${s.id}&person_id=${who.id}`);
    if (!c.already && c.refusals.every((r) => r.staff_may)) { chosen = s; break; }
  }
  await page.goto(`/schedule?view=day&by=room&day=${chosen!.starts_local.slice(0, 10)}&for=${who.id}`);
  await expect(page.getByRole("status").filter({ hasText: `Booking for ${who.first_name} ${who.last_name}` })).toBeVisible();
  // However many rooms the club has, the class is in the column of its own.
  await expect(page.locator(".cal-column").first()).toBeVisible();
  await across(page, chosen!.id);
  await its(page, chosen!.id).click();
  await page.getByRole("button", { name: `Book ${who.first_name}` }).click();
  const form = page.getByRole("dialog"), why = form.getByLabel("Let them in anyway because");
  await expect(form.locator(".standing")).toBeVisible();
  if (await why.count()) await why.fill("Trying the class once");
  await form.getByRole("button", { name: "Book", exact: true }).click();
  await expect(page).toHaveURL(`/members/${who.id}/bookings`);
  await expect(page.getByText(`${who.first_name} is booked`).first()).toBeVisible();
  await expect(page.getByRole("link", { name: chosen!.name }).first()).toBeVisible();
  const now = await get<{ upcoming: { session_id: string }[] }>(page, `/v1/people/${who.id}/bookings`);
  expect(now.upcoming.filter((b) => b.session_id === chosen!.id)).toHaveLength(1);
});
