import { expect, type Page } from "@playwright/test";
import { problems } from "./readable";
import { test } from "./sign-in";

test.describe.configure({ mode: "parallel" });

type Get = <T>(path: string) => Promise<T>;
type Row = { id: string; name: string };
type Session = Row & { taken: number; starts_local: string };
type Offering = Row & { team_size: number | null; waiting: number };
const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const program = async (get: Get, club: string, its: (o: Offering) => boolean) => `/programs/${(await get<{ offerings: Offering[] }[]>(`/v1/seasons?club_id=${club}`)).flatMap((s) => s.offerings).find(its)!.id}`;
const coach = async (get: Get) => `/coaches/${(await get<Row[]>("/v1/instructors")).find((c) => c.name === "Priya Santoro")!.id}`;
const room = async (get: Get, club: string) => (await get<{ spaces: (Row & { club_id: string })[] }>("/v1/schedule/setup")).spaces.find((r) => r.club_id === club && r.name === "Studio 2")!.id;
const ride = async (get: Get, club: string) => (await get<{ sessions: Session[] }>(`/v1/schedule?club_id=${club}&from=${day(1)}&to=${day(7)}`)).sessions.find((s) => s.name === "Ride 45" && s.taken > 3)!;
const member = async (get: Get, club: string) => `/members/${(await get<{ roster: { person_id: string }[] }>(`/v1/schedule/sessions/${(await ride(get, club)).id}`)).roster[0]!.person_id}/bookings`;
const press = (name: string | RegExp) => (page: Page) => page.getByRole("button", { name }).first().click();
const follow = (name: string) => (page: Page) => page.getByRole("link", { name, exact: true }).click();

/** The page is about whoever teaches, so the one who is signed in becomes a coach first. */
const teaching = async (get: Get, _: string, page: Page) => {
  const c = (await get<(Row & { version: number; club_ids: string[]; bio: string | null })[]>("/v1/instructors")).find((x) => x.name === "Theo Marchetti")!;
  await page.request.put(`/v1/instructors/${c.id}`, { headers: { "X-Harbor-Request": "1", "If-Match": `"${c.version}"`, "Idempotency-Key": crypto.randomUUID() }, data: { name: c.name, bio: c.bio, club_ids: c.club_ids, staff_email: "grace@example.com" } });
  await expect.poll(async () => (await get<{ instructor: Row | null }>("/v1/my-day")).instructor?.name).toBe("Theo Marchetti");
  return "/my-day";
};

type Where = string | ((get: Get, club: string, page: Page) => Promise<string>);
/** Where it is, and what is opened there. */
const places: Record<string, [Where, ((page: Page) => Promise<void>)?]> = {
  "schedule day": [`/schedule?view=day&by=room&day=${day(1)}`],
  "schedule day of the coaches": [`/schedule?view=day&by=coach&day=${day(1)}`],
  "schedule day of every club": [`/schedule?view=day&by=club&day=${day(1)}`],
  "schedule month": [`/schedule?view=month&day=${day(1)}`],
  "schedule list": [`/schedule?view=list&day=${day(1)}`],
  "schedule week": [`/schedule?view=week&day=${day(7)}`],
  "schedule week of a room": [async (get, club) => `/schedule?view=week&day=${day(7)}&room=${await room(get, club)}`],
  "schedule class": [async (get, club) => { const s = await ride(get, club); return `/schedule?day=${s.starts_local.slice(0, 10)}&class=${s.id}`; }],
  "schedule adding a class": ["/schedule", press("Add a class")],
  "schedule publishing": ["/schedule?view=week", press(/^Publish$/)],
  "schedule weekly plan": ["/weekly"],
  "schedule programs": ["/programs"],
  "schedule program": [(get, club) => program(get, club, (o) => !o.team_size)],
  "schedule enrolling": [(get, club) => program(get, club, (o) => !o.team_size), press("Enroll someone")],
  "schedule cancelling a program": [(get, club) => program(get, club, (o) => !o.team_size), async (page) => { await press(/^More for/)(page); await page.getByRole("menuitem", { name: "Cancel program" }).click(); }],
  "schedule league": [(get, club) => program(get, club, (o) => Boolean(o.team_size))],
  "schedule rooms": [`/rooms?day=${day(1)}`],
  "schedule coaches": ["/coaches"],
  "schedule coach": [coach],
  "schedule coach hours": [coach, press("Change hours")],
  "schedule cover": ["/coaches/cover"],
  "schedule pay": ["/coaches/pay"],
  "schedule closures": ["/closures"],
  "schedule rentals": ["/rentals"],
  "schedule requests to rent": ["/rentals/requests"],
  "schedule a new rental": ["/rentals/new"],
  "schedule what is taught": ["/schedule-setup"],
  "schedule editing what is taught": ["/schedule-setup", follow("Ride 45")],
  "schedule rooms of a club": ["/schedule-setup/rooms"],
  "schedule booking rules": ["/schedule-setup/rules"],
  "schedule editing a rule": ["/schedule-setup/rules", follow("Popular classes")],
  "schedule levels": ["/schedule-setup/levels"],
  "schedule my day": [teaching],
  "schedule bookings of a member": [member],
  "schedule time with a coach": [member, press("Book time with a coach")],
};

/** Words that are split over two lines, and lines that a block of the timetable cuts off. */
const broken = () => {
  const seen = new Set<string>();
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT), range = document.createRange();
  const hidden = (e: Element | null) => { for (let x = e; x; x = x.parentElement) if (getComputedStyle(x).clipPath !== "none") return true; return false; };
  for (let node = walk.nextNode(); node; node = walk.nextNode()) {
    for (const { 0: word, index } of node.textContent!.matchAll(/[\p{L}\p{N}:]+/gu)) {
      range.setStart(node, index); range.setEnd(node, index + word.length);
      const lines = new Set([...range.getClientRects()].filter((r) => r.width > 0).map((r) => Math.round(r.top)));
      if (lines.size > 1 && !hidden(node.parentElement)) seen.add(word);
    }
  }
  for (const e of document.querySelectorAll<HTMLElement>(".tt-block > button")) if (e.scrollHeight > e.clientHeight + 1) seen.add(`cut: ${e.innerText.replaceAll("\n", ", ")}`);
  for (const e of document.querySelectorAll<HTMLElement>(".tt-block b + span")) if (e.scrollWidth > e.clientWidth + 1) seen.add(`cut: ${e.innerText}`);
  return [...seen];
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, [where, open]] of Object.entries(places)) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      const wrong: string[] = [];
      page.on("pageerror", (e) => wrong.push(e.message));
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      const get: Get = async (path) => (await page.request.get(path)).json();
      const club = (await get<Row[]>("/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
      await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
      await page.goto(typeof where === "string" ? where : await where(get, club, page));
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading, .cal-shape, .bone")).toHaveCount(0);
      await open?.(page);
      if (open) await expect(page.locator("dialog[open]")).toBeVisible();
      await expect(page.locator(".loading, .cal-shape, .bone")).toHaveCount(0);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        // A phone opens the page at its own width, and that is when the current page is brought into sight.
        const anew = width === 390 && !open;
        if (anew) {
          await page.reload();
          await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
          await expect(page.locator(".loading, .cal-shape, .bone")).toHaveCount(0);
        }
        await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: !open && name !== "schedule class" });
        // Soft, so every width is looked at. The test still fails.
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        expect.soft(await page.evaluate(broken), `broken text at ${width}`).toEqual([]);
        if (name === "schedule week of a room" && width > 390) expect.soft(await page.locator(".cal-week").evaluate((e) => e.scrollWidth - e.clientWidth), `days out of sight at ${width}`).toBeLessThanOrEqual(0);
        const outside = () => page.evaluate(() => [...document.querySelectorAll(".pages nav, .views")].filter((row) => {
          const link = row.querySelector('[aria-current="page"]')?.getBoundingClientRect(), box = row.getBoundingClientRect();
          return link && (link.left < box.left - 1 || link.right > box.right + 1);
        }).map((row) => row.getAttribute("aria-label")));
        if (anew) await expect.configure({ soft: true }).poll(outside, { message: `rows that hide the current page at ${width}` }).toEqual([]);
        if (width === 1024) continue;
        expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
      }
      expect(wrong).toEqual([]);
    });
  }
}
