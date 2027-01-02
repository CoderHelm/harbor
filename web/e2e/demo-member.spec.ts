import { readFile } from "node:fs/promises";
import { type BrowserContext, expect, type Locator, type Page, test } from "@playwright/test";
import { problems } from "./readable";

/** `harbor serve --demo`, as in demo.spec.ts. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext, page: Page, phone: Locator;
const trouble: string[] = [];

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } });
  // What is not there is said in seconds, and not when the whole story has run out of time.
  context.setDefaultTimeout(30_000);
  page = await context.newPage();
  phone = page.getByRole("complementary", { name: "The member's phone" });
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial", timeout: 180_000 });

const bar = () => page.getByRole("region", { name: "About this demo" });
const tab = (name: string) => phone.getByRole("navigation", { name: "Pages" }).getByRole("link", { name, exact: true });
const side = (name: string) => bar().getByRole("button", { name, exact: true });
const go = async (path: string, name: string | RegExp) => { await page.goto(path); await expect(page.getByRole("heading", { level: 1, name })).toBeVisible(); };
const loaded = async () => { await expect(page.locator(".loading, .m-waits, .m-wait")).toHaveCount(0); await page.waitForLoadState("networkidle"); };

/** Looks at what is there on every screen, light and dark, and keeps a picture of it. */
async function works(name: string) {
  await loaded();
  await expect.soft(page.locator(".failed, .problem"), `something failed on ${name}`).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const [width, height] of [[2560, 1300], [1728, 1000], [1440, 900], [1024, 768], [390, 844]] as const) {
      await page.setViewportSize({ width, height });
      if (width !== 1728 || colorScheme === "light") await page.screenshot({ path: `shots/member-${name}-${width}-${colorScheme}.png` });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      expect.soft((await problems(page)).map((v) => `${width} ${colorScheme}: ${v}`)).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1440, height: 900 });
}
/** The staff's side and the phone on every screen that has room for both. */
async function together(name: string) {
  await loaded();
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const [width, height] of [[2560, 1300], [1728, 1000], [1280, 800], [1440, 900]] as const) {
      await page.setViewportSize({ width, height });
      await page.screenshot({ path: `shots/side-${name}-${width}-${colorScheme}.png` });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      expect.soft((await problems(page)).map((v) => `${width} ${colorScheme}: ${v}`)).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
}
/** A page of the back office from its menu, which is folded beside the phone. Nothing is loaded again. */
async function open(name: string) {
  await page.getByRole("navigation", { name: "Menu" }).getByRole("button", { name, exact: true }).click();
  await page.getByRole("link", { name, exact: true }).or(page.getByRole("menuitem", { name, exact: true })).first().click();
}
/** The front desk of the club. It asks once which one it stands at. */
async function atDesk() {
  const main = page.locator("#main"), which = main.getByRole("heading", { name: "Which club is this desk at?" }), desk = main.getByRole("heading", { name: "Front desk", exact: true });
  await expect(which.or(desk)).toBeVisible();
  if (await which.isVisible()) await main.getByRole("option", { name: "Tidewater Harbour" }).click();
  await expect(desk).toBeVisible();
}
/** Once somebody stands at the desk, the sample card is under More. */
async function scan() {
  const main = page.locator("#main"), card = main.getByRole("button", { name: "Scan a sample card" });
  if (await card.isVisible()) return await card.click();
  await main.locator(".desk-bar").getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Scan a sample card" }).click();
}
/** What the member's own pages would be answered. */
const ask = <T>(path: string) => page.evaluate(async (path) => {
  const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string };
  return await (await fetch(`/v1/demo/me${path}`, { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } })).json();
}, path) as Promise<T>;
type Its = { id: string; name: string; class_id: string; person_id: string; state: string; can_cancel: boolean; cancelled_by_club: boolean; moved_from?: string | null };
type Class = { id: string; date: string; name: string; state: string; starts_at: string; ends_at: string; places_left: number };
/** Whom the visitor is on the member's side. */
const member = () => ask<{ id: string; first_name: string; last_name: string }>("");
/** What is ahead for the member and the children, in the order the page shows it. */
const theirs = async () => (await ask<{ bookings: Its[] }>("/bookings?limit=100")).bookings;
/** The same as the page lists it: everybody of the family who goes to a class stands in one line, and each place on a waitlist in its own. */
async function lines() {
  const all = new Map<string, Its[]>();
  for (const b of await theirs()) { const key = b.class_id && b.state === "booked" ? `${b.class_id} ${b.cancelled_by_club} ${b.moved_from}` : b.id; all.set(key, [...(all.get(key) ?? []), b]); }
  return [...all.values()];
}
/** Everyone, and then each of the family by name. Nobody without a family sees it. */
const whom = () => page.getByRole("group", { name: "For whom" }).getByRole("button");
/** The lines of a list of bookings, and the day buttons above the classes of a phone. */
const booked = (on: Page | Locator = page) => on.locator("button.m-row").filter({ has: page.locator(".m-who") });
const days = (on: Page | Locator = page) => on.getByRole("group", { name: "Day" }).locator("button[aria-pressed]");
/** The line of a class, in a day as well as in a week. */
const line = (c: { id: string }, on: Page | Locator = page) => on.locator(`.m-main a[href^="/my/classes/${c.id}"]`).first();
/** A class of a later day that nobody of the family has, that has room for them and is covered for so many of them. */
async function free(people = 1) {
  const clubs = await ask<{ id: string; time_zone: string }[]>("/clubs"), club = await page.evaluate(async () => (await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { club: { id: string } }).club.id);
  const zone = clubs.find((c) => c.id === club)!.time_zone, day = (at: number) => new Date(at).toLocaleDateString("en-CA", { timeZone: zone }), today = day(Date.now());
  const all = (await ask<{ classes: Class[] }>(`/classes?club_id=${club}`)).classes, has = await theirs(), me = await member();
  for (const c of all.filter((c) => c.state === "open" && c.places_left >= people && Date.parse(c.starts_at) > Date.now() + 26 * 3_600_000 && !has.some((b) => b.class_id === c.id))) {
    const can = (await ask<{ person_id: string; covered: boolean }[]>(`/classes/${c.id}/cover`)).filter((p) => p.covered).map((p) => p.person_id);
    if (can.length < people || !can.includes(me.id)) continue;
    const at = (when: string) => new Date(when).toLocaleTimeString("en-US", { timeZone: zone, hour: "numeric", minute: "2-digit" }).replace(/\s/g, "\\s"), time = at(c.starts_at);
    return { ...c, can, time, n: Math.round((Date.parse(c.date) - Date.parse(today)) / 86_400_000), line: new RegExp(`^${time.replace(/[^\d:].*$/, "")}\\b.*\\bto ${at(c.ends_at).replace(/[^\d:].*$/, "")}\\s*, ${c.name}\\s*,`) };
  }
  throw new Error(`no class this week is free for ${people}`);
}
const PRESS = /^(Cancel booking|Cancel for .+|Leave waitlist)$/;

/** Nothing of the member is left in the browser: not in its stores, and in no cookie a page can read. */
async function keepsNothing() {
  const kept = await page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, document.cookie]));
  expect(kept).not.toMatch(/[0-9a-f]{40,}/);
  expect(kept).not.toMatch(/token|harbor-sign/i);
}

test("a visitor starts as a member as easily as at the desk", async () => {
  await page.goto("/");
  const doors = [page.getByRole("button", { name: /^Run the club/ }), page.getByRole("button", { name: /^Be a member/ })];
  await expect(doors[1]!).toBeVisible();
  const [run, be] = await Promise.all(doors.map((d) => d.boundingBox()));
  expect([be!.width, be!.height, be!.y]).toEqual([run!.width, run!.height, run!.y]);
  await works("start");
  await doors[1]!.click();
  await expect(page).toHaveURL("/my");
  await expect(side("Member")).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("link", { name: "Door code" }).first()).toBeVisible();
  await loaded();
  // What is next, what only they can do, what is ahead of everybody, what they usually take, and the club.
  await expect(page.getByRole("region", { name: "Next" }).getByRole("link", { name: "Show door code" })).toBeVisible();
  for (const name of ["To do", "Coming up", "You usually take", "The club today"]) await expect(page.getByRole("heading", { level: 2, name })).toBeVisible();
  await expect(whom()).toHaveCount((await ask<unknown[]>("/household")).length + 2);
  await works("home");
  await keepsNothing();
});

test("what is ahead says for whom in a family of six, and never to one alone", async () => {
  const mine = await theirs(), me = await member(), names = ["Milo", "Bartholomew", "Ada", "Juniper", "Sol"];
  const kids = names.map((first_name, n) => ({ id: `00000000-0000-4000-8000-00000000000${n}`, first_name, last_name: me.last_name, birth_date: `201${n}-03-04`, rights: ["view", "book_for"] }));
  for (const [name, children] of [["six", kids], ["alone", []]] as const) {
    await page.route("**/v1/demo/me/household", (route) => route.fulfill({ json: children }));
    // Everybody has something, and the classes a member has come to are none.
    await page.route("**/v1/demo/me/bookings?*", (route) => route.fulfill({ json: { bookings: mine.flatMap((b, n) => [{ ...b, person_id: me.id }, ...children.filter((_, k) => (k + n) % 2).map((c) => ({ ...b, id: `${b.id}${c.id}`, person_id: c.id }))]), next: null } }));
    await page.route("**/v1/demo/me/usual-classes", (route) => route.fulfill({ json: [] }));
    await page.goto("/my");
    await expect(page.getByRole("heading", { level: 2, name: "Coming up" })).toBeVisible();
    await loaded();
    await expect(whom()).toHaveCount(children.length ? children.length + 2 : 0);
    await expect(page.locator(".m-who")).toHaveCount(children.length ? await page.locator(".m-row .m-at").count() : 0);
    await expect(page.getByRole("heading", { name: "You usually take" })).toHaveCount(0);
    for (const width of [320, 390, 1440]) {
      await page.setViewportSize({ width, height: 844 });
      // No time and no name in a line is cut.
      expect(await page.locator(".m-row > :is(.m-at, .m-who)").evaluateAll((all) => all.filter((x) => x.scrollWidth > x.clientWidth + 1 || x.getBoundingClientRect().right > x.parentElement!.getBoundingClientRect().right + 1).map((x) => x.textContent))).toEqual([]);
    }
    await works(`home-${name}`);
    await page.goto("/my/classes");
    await expect(page.getByRole("heading", { level: 1, name: children.length ? "Classes for everyone" : "Classes", exact: true })).toBeVisible();
    await works(`classes-${name}`);
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("every page of the member can be read on every screen", async () => {
  for (const [path, name] of [["/my/classes", "Classes"], ["/my/bookings", "Bookings"], ["/my/code", "Door code"], ["/my/family", "Family"], ["/my/membership", "Membership"], ["/my/bills", "Bills"], ["/my/papers", "Papers"], ["/my/messages", "Messages"], ["/my/details", "Your details"], ["/my/account", (await member()).last_name]] as const) {
    await go(path, name);
    await works(path.slice(4));
  }
  // Everybody the membership covers is on the page of the family, also an adult nobody else can book for.
  const me = await member(), covered = (await ask<{ covers: string[]; pays: boolean; state: string }[]>("/memberships")).filter((m) => m.pays && m.state !== "ended").flatMap((m) => m.covers).filter((n) => n !== me.first_name);
  expect(covered.length).toBeGreaterThan(0);
  await go("/my/family", "Family");
  for (const name of covered) await expect(page.locator(".m-main").getByText(name).first()).toBeVisible();
  await go("/my/nowhere", "Page not found");
  await keepsNothing();
});

test("late in the day the classes that are over make room for tomorrow", async () => {
  // The club's own day, whatever the time is where this runs. Only what the page takes for now is changed, never the server.
  const { zone, classes } = await page.evaluate(async () => {
    const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string; club: { id: string; time_zone: string } };
    const read = await fetch(`/v1/demo/me/classes?club_id=${visit.club.id}`, { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } });
    return { zone: visit.club.time_zone, classes: (await read.json() as { classes: Class[] }).classes };
  });
  const day = (at: Date) => at.toLocaleDateString("en-CA", { timeZone: zone });
  const days = [...new Set(classes.map((c) => c.date))].sort(), today = days[0]!, ofToday = classes.filter((c) => c.date === today);
  // A class the member has says so, and not that it has started.
  const has = (await theirs()).map((b) => b.class_id), first = ofToday.find((c) => c.state !== "cancelled" && !has.includes(c.id))!;
  const rows = () => page.locator(".m-main a.m-row"), begun = () => rows().filter({ hasText: first.name }).first(), last = ofToday.map((c) => c.ends_at).sort().at(-1)!;
  expect(day(new Date(first.starts_at))).toBe(today);
  // A browser context of its own, with the same copy: a clock set on one page stands still on every page of its context, also in later stories.
  const shared = page, apart = await context.browser()!.newContext({ baseURL, viewport: { width: 390, height: 844 }, storageState: await context.storageState() });
  page = await apart.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  // The copy is open until after the last class, or the page would take it for ended when this runs at night.
  await page.route("**/v1/demo", async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: { ...await answer.json(), ends_at: new Date(Date.parse(last) + 3 * 3_600_000).toISOString() } });
  });
  try {
    // In the middle of a class of today: it has started, and nobody can book it any more.
    await page.clock.setFixedTime(new Date((Date.parse(first.starts_at) + Date.parse(first.ends_at)) / 2));
    await go("/my/classes", "Classes");
    await loaded();
    await expect(begun()).toContainText("Started");
    await expect(begun().getByText(/^(Book|Waitlist)$/)).toHaveCount(0);
    await expect(page.getByText("No more classes today.")).toHaveCount(0);
    // A minute after the last one ended: none of today is left, and tomorrow stands below it.
    await page.clock.setFixedTime(new Date(Date.parse(last) + 60_000));
    await go("/my/classes", "Classes");
    await loaded();
    await expect(page.getByText("No more classes today.")).toBeVisible();
    await expect(page.locator(".m-day").first()).toHaveText(/^Today, /);
    await expect(page.locator(".m-day").nth(1)).toHaveText(/^Tomorrow, /);
    await expect(rows()).toHaveCount(classes.filter((c) => c.date === days[1]).length);
    await expect(rows().getByText("Started", { exact: true })).toHaveCount(0);
    await works("classes-late");
  } finally {
    await apart.close();
    page = shared;
  }
});

test("the days wait for the club, so that none is pressed by the wrong clock", async () => {
  let answer = () => {};
  const held = new Promise<void>((done) => { answer = done; });
  await page.route("**/v1/demo/me/clubs", async (route) => { await held; await route.continue(); }, { times: 1 });
  await page.setViewportSize({ width: 390, height: 844 });
  await go("/my/classes", "Classes");
  const strip = page.getByRole("group", { name: "Day" });
  await expect(strip).toBeVisible();
  const before = (await strip.boundingBox())!;
  await expect(days()).toHaveCount(0);
  answer();
  await expect(days()).toHaveCount(14);
  expect((await strip.boundingBox())!.height).toBe(before.height);
  await loaded();
  await page.setViewportSize({ width: 1440, height: 900 });
});

test("a class booked as the member is on the staff's side, and cancelled there it is gone here", async () => {
  const c = await free(), me = await member();
  await page.setViewportSize({ width: 390, height: 844 });
  await go("/my/classes", "Classes");
  await loaded();
  await days().nth(c.n).click();
  await expect(line(c)).toHaveAccessibleName(c.line);
  await line(c).click();
  // A class is a page of its own, and the way back leads to the same day.
  await expect(page.getByRole("heading", { level: 1, name: c.name })).toBeVisible();
  await expect(page.getByRole("heading", { level: 2, name: "Who is going?" })).toBeVisible();
  await works("class");
  await page.setViewportSize({ width: 390, height: 844 });
  // Pressed twice, it is one place.
  await page.getByRole("button", { name: `Book for ${me.first_name}`, exact: true }).dblclick();
  await expect(page.getByText(`Booked for ${me.first_name}.`)).toBeVisible();
  await works("booked");
  await page.setViewportSize({ width: 390, height: 844 });
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Add to calendar" }).click()]);
  expect(file.suggestedFilename()).toMatch(/\.ics$/);
  await page.getByRole("button", { name: "Back" }).click();
  await expect(line(c)).toContainText(me.first_name);
  await expect(days().nth(c.n)).toHaveAttribute("aria-pressed", "true");
  await page.setViewportSize({ width: 1440, height: 900 });
  const has = (await theirs()).filter((b) => b.class_id === c.id);
  expect(has.map((b) => [b.person_id, b.state])).toEqual([[me.id, "booked"]]);
  const its = has[0]!;

  await side("Run the club").click();
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  // The first page of a member shows the next few only.
  await page.goto(`/members/${me.id}/bookings`);
  await expect(page.getByRole("heading", { level: 1 })).toContainText(me.last_name);
  await expect(page.getByRole("main").getByText(c.name).first()).toBeVisible();
  const status = await page.evaluate(async (id) => (await fetch(`/v1/bookings/${id}/cancel`, { method: "POST", headers: { "content-type": "application/json", "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, body: "{}" })).status, its.id);
  expect(status).toBeLessThan(300);
  await side("Member").click();
  await expect(page).toHaveURL("/my");
  await go("/my/bookings", "Bookings");
  await loaded();
  expect((await theirs()).some((b) => b.class_id === c.id)).toBe(false);
  await expect(booked()).toHaveCount((await lines()).length);
});

test("a parent books for two, and reads who got in and who did not", async () => {
  const c = await free(2), me = await member(), child = (await ask<{ id: string; first_name: string }[]>("/household")).find((k) => c.can.includes(k.id))!;
  // The week side by side, as on a computer, with the class beside it.
  await go("/my/classes", "Classes");
  await loaded();
  if (c.n > 6) await page.getByRole("button", { name: "Next week" }).click();
  await loaded();
  await line(c).click();
  const beside = page.getByRole("complementary", { name: "Class" }), theirBox = beside.getByRole("checkbox", { name: new RegExp(child.first_name) });
  await theirBox.check();
  // The place of the child goes to somebody else a moment before.
  const gone = "This class is full.";
  await page.route("**/v1/demo/me/bookings", async (route) => {
    const sent = route.request().postData() ?? "";
    if (route.request().method() === "POST" && sent.includes(child.id)) await route.fulfill({ status: 409, json: { type: "conflict", status: 409, detail: gone } });
    else await route.continue();
  });
  await beside.getByRole("button", { name: `Book for ${me.first_name} and ${child.first_name}` }).click();
  await expect(beside.getByText(`Booked for ${me.first_name}.`)).toBeVisible();
  await expect(beside.getByText(gone)).toBeVisible();
  await page.screenshot({ path: "shots/member-one-got-in-1440-light.png" });
  await page.unroute("**/v1/demo/me/bookings");
  // Asked again, the child gets a place, and both stand in the week by name.
  await theirBox.check();
  await beside.getByRole("button", { name: `Book for ${child.first_name}`, exact: true }).click();
  await expect(beside.getByText(`Booked for ${child.first_name}.`)).toBeVisible();
  await expect(line(c)).toContainText(`${me.first_name}, ${child.first_name}`);
  await works("both-got-in");
  await beside.getByRole("link", { name: "Close" }).click();
  await expect(beside).toHaveCount(0);
  expect((await theirs()).filter((b) => b.class_id === c.id && b.state === "booked")).toHaveLength(2);
});

test("classes looked for one of the family are those they can go to", async () => {
  const child = (await ask<{ id: string; first_name: string }[]>("/household"))[0]!;
  await go("/my/classes", "Classes");
  await loaded();
  const all = page.locator(".m-item"), before = await all.count();
  await page.getByRole("button", { name: "Classes for everyone" }).click();
  const answer = page.waitForResponse((r) => r.url().includes("/v1/demo/me/classes/fits?"));
  await page.getByRole("button", { name: child.first_name, exact: true }).click();
  const fit = (await (await answer).json() as { class_ids: string[] }).class_ids, own = (await theirs()).filter((b) => b.person_id === child.id).map((b) => b.class_id);
  await expect(page.getByRole("heading", { level: 1, name: `Classes for ${child.first_name}` })).toBeVisible();
  await loaded();
  const shown = await all.evaluateAll((items) => items.map((i) => (i as HTMLElement).dataset.class!));
  expect(shown.length).toBeGreaterThan(0);
  expect(shown.length).toBeLessThan(before);
  expect(shown.filter((id) => !fit.includes(id) && !own.includes(id))).toEqual([]);
  // The choice stands in the address, so it is there again after a class.
  await expect(page).toHaveURL(new RegExp(`for=${child.id}`));
  await works("classes-child");
});

test("a booking is given up, and what it costs is said first", async () => {
  await go("/my/bookings", "Bookings");
  await loaded();
  const before = await booked().count();
  // The first may be a lesson of a program or a class that has begun, and those stay. A line of several leads to the class.
  await booked().nth((await lines()).findIndex((g) => g.length === 1 && g[0]!.can_cancel)).click();
  await page.getByRole("dialog").getByRole("button", { name: PRESS }).click();
  await works("cancel");
  await page.getByRole("dialog").getByRole("button", { name: PRESS }).click();
  const told = page.locator(".toast", { hasText: /^(Booking cancelled|You left the waitlist)\.$/ });
  await expect(told).toBeVisible();
  // On a phone it stands above the tabs, and covers none of them.
  await page.setViewportSize({ width: 390, height: 844 });
  const [said, tabs] = [(await told.boundingBox())!, (await page.locator(".m-tabs").boundingBox())!];
  await page.screenshot({ path: "shots/member-told-390-light.png" });
  await page.setViewportSize({ width: 1440, height: 900 });
  expect(said.y + said.height).toBeLessThan(tabs.y);
  await expect(booked()).toHaveCount(before - 1);
});

test("a class the club moves or cancels says so to the member", async () => {
  // The next one that is still ahead. Before it there may be one that has begun.
  const its = (await lines()).find((g) => g.length === 1 && g[0]!.state === "booked" && g[0]!.can_cancel)![0]!;
  const staff = async (what: "move" | "cancel") => {
    await side("Run the club").click();
    await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
    const said = await page.evaluate(async ([id, does]) => {
      const path = `/v1/schedule/sessions/${id}`, now = await (await fetch(path)).json() as { version: number; starts_local: string };
      const headers = { "content-type": "application/json", "x-harbor-request": "1", "idempotency-key": crypto.randomUUID(), "if-match": `"${now.version}"` };
      // Half an hour later in no room and with nobody, so nothing else is in the way.
      const later = new Date(Date.parse(`${now.starts_local}Z`) + 1_800_000).toISOString().slice(0, 16);
      const answer = does === "move"
        ? await fetch(path, { method: "PATCH", headers, body: JSON.stringify({ starts_local: later, space_id: "", staff: [] }) })
        : await fetch(`${path}/cancel`, { method: "POST", headers, body: JSON.stringify({ reason: "Water in the room" }) });
      return `${answer.status} ${answer.ok ? "" : await answer.text()}`;
    }, [its.class_id, what] as const);
    expect(said).toBe("200 ");
    await side("Member").click();
    await expect(page).toHaveURL("/my");
    await loaded();
  };
  await staff("move");
  await go("/my/bookings", "Bookings");
  await loaded();
  await expect(page.getByText(/^New time, it was .+$/).first()).toBeVisible();
  await works("moved");
  await staff("cancel");
  await go("/my/bookings", "Bookings");
  await loaded();
  const row = booked().filter({ hasText: "Cancelled by the club" }).filter({ hasText: its.name }).first();
  await expect(row).toBeVisible();
  await expect(page.getByText("Water in the room")).toHaveCount(0);
  await works("called-off");
  await row.click();
  await expect(page.getByRole("dialog").getByRole("button", { name: /Cancel booking|Leave waitlist/ })).toHaveCount(0);
  await works("called-off-open");
  await page.getByRole("dialog").getByRole("link", { name: "Find another class" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Classes" })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("both sides stand next to each other, and each shows what is done on the other", async () => {
  await go("/my", "Home");
  await side("Side by side").click();
  await expect(page).toHaveURL("/schedule");
  await expect(side("Side by side")).toHaveAttribute("aria-pressed", "true");
  await expect(phone.getByRole("link", { name: "Door code" }).first()).toBeVisible();
  await together("calendar");

  const c = await free(), { name, id: class_id } = c, sheet = phone.getByRole("dialog"), me = await member();
  const book = async () => {
    const [answer] = await Promise.all([
      page.waitForResponse((r) => r.request().method() === "POST" && r.url().endsWith("/v1/demo/me/bookings")),
      phone.getByRole("button", { name: `Book for ${me.first_name}`, exact: true }).click(),
    ]);
    expect(answer.status()).toBe(201);
    await expect(phone.getByText(`Booked for ${me.first_name}.`)).toBeVisible();
  };
  await tab("Classes").click();
  await loaded();
  await days(phone).nth(c.n).click();
  await line(c, phone).click();
  await book();
  await phone.getByRole("button", { name: "Back" }).click();

  // The class is open on the staff's side. No page is loaded again from here on.
  await page.goto(`/schedule?class=${class_id}`);
  const panel = page.getByRole("complementary", { name, exact: true }), taken = panel.getByText(/\d+ of \d+ booked/).first();
  await expect(taken).toBeVisible();
  const [had, of] = (await taken.textContent())!.match(/\d+/g)!.map(Number) as [number, number];
  await page.evaluate(() => { (window as { same?: boolean }).same = true; });
  await tab("Classes").click();
  await days(phone).nth(c.n).click();
  await loaded();
  await line(c, phone).click();
  // The page of the class has everybody who is in it, and a way to each booking.
  const change = phone.getByRole("button", { name: /^Change the booking of/ }).first();
  await change.click();
  await sheet.getByRole("button", { name: PRESS }).click();
  await sheet.getByRole("button", { name: PRESS }).click();
  await expect(panel).toContainText(`${had - 1} of ${of} booked`, { timeout: 10_000 });
  await expect(sheet).toHaveCount(0);
  await book();
  await expect(panel).toContainText(`${had} of ${of} booked`, { timeout: 10_000 });
  await change.click();

  // A press on the other side, or a key, closes nothing there. Escape closes the dialog it belongs to, and that alone.
  const [out, box] = [(await phone.boundingBox())!, (await sheet.boundingBox())!];
  expect(box.x).toBeGreaterThanOrEqual(out.x);
  expect(box.y + box.height).toBeLessThanOrEqual(out.y + out.height);
  await together("book");
  await page.mouse.click(500, 500);
  await expect(sheet).toBeVisible();
  await expect(panel).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
  await expect(panel).toBeVisible();
  await phone.getByRole("button", { name: "Back" }).click();

  // Staff cancel the class, and the phone hears of it by itself.
  await tab("Home").click();
  await phone.getByRole("link", { name: /^All \d+ bookings$/ }).click();
  const list = booked(phone);
  await expect(list.first()).toBeVisible();
  await loaded();
  const before = await list.count(), off = list.filter({ hasText: "Cancelled by the club" }), gone = await off.count();
  await panel.getByRole("button", { name: "Cancel class" }).click();
  const dialog = page.getByRole("dialog"), reason = page.getByLabel("Reason");
  await reason.fill("The coach is ill");
  await page.mouse.click(out.x + out.width / 2, out.y + out.height / 2);
  await expect(reason).toHaveValue("The coach is ill");
  await expect(page.getByText("Leave without saving?")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(page.getByText("Leave without saving?")).toBeVisible();
  await page.getByRole("button", { name: "Stay" }).click();
  await expect(reason).toHaveValue("The coach is ill");
  await expect(phone.getByRole("heading", { level: 1, name: "Bookings" })).toHaveCount(1);
  await dialog.getByRole("button", { name: "Cancel class" }).click();
  await expect(panel).toContainText("The coach is ill");
  await expect(off).toHaveCount(gone + 1, { timeout: 10_000 });
  await expect(list).toHaveCount(before);
  expect(await page.evaluate(() => (window as { same?: boolean }).same)).toBe(true);
  await together("cancelled");

  // A window without the room shows one side, and both again when it is wide.
  await page.setViewportSize({ width: 1279, height: 800 });
  await expect(phone).toHaveCount(0);
  await expect(side("Side by side")).toBeHidden();
  await expect(side("Run the club")).toHaveAttribute("aria-pressed", "true");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(phone.getByRole("heading", { level: 1, name: "Bookings" })).toBeVisible();
  await keepsNothing();
});

test("the desk scans the door code of the phone beside it", async () => {
  const me = await member();
  await page.goto("/desk");
  await atDesk();
  await tab("Door code").click();
  await expect(phone.getByRole("img", { name: /^The door code of/ })).toBeVisible();
  const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
  await scan();
  const answer = await (await heard).json() as { kind: string; card?: { person_id: string } };
  expect([answer.kind, answer.card?.person_id]).toEqual(["person", me.id]);
  await expect(page.locator("#main").getByRole("heading").filter({ hasText: me.last_name }).first()).toBeVisible();
  await expect(phone.getByRole("img", { name: /^The door code of/ })).toBeVisible();
  await together("scan");
  // A parent shows the code of a child, and the desk sees the child.
  const child = (await ask<{ id: string; first_name: string }[]>("/household"))[0]!;
  const theirs = page.waitForResponse((r) => r.url().endsWith(`/entry-code?person_id=${child.id}`));
  await phone.getByRole("button", { name: child.first_name }).click();
  expect((await theirs).status()).toBe(200);
  await expect(phone.getByRole("img", { name: `The door code of ${child.first_name}. Hold it up to the reader.` })).toBeVisible();
  const second = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
  await scan();
  const seen = await (await second).json() as { kind: string; card?: { person_id: string } };
  expect([seen.kind, seen.card?.person_id]).toEqual(["person", child.id]);
  await together("scan-child");
  // The code of the member is one press away again.
  await expect(phone.getByRole("button", { name: me.first_name })).toBeVisible();
});

test("five busy minutes on both sides ask for less than half of what one address may", async () => {
  test.setTimeout(400_000);
  let asked = 0;
  const counts = () => { asked++; };
  page.on("request", counts);
  let done = 0;
  // Something every ten seconds. The changes are read again on the other side before the next.
  const step = async (what: () => Promise<unknown>) => { const at = Date.now(); await what(); done++; await page.waitForTimeout(Math.max(0, 10_000 - (Date.now() - at))); };
  const from = Date.now();
  for (let n = 1; n <= 3; n++) {
    await step(async () => { await page.locator("#main .desk-bar").getByRole("link", { name: "Overview" }).click(); await open("Calendar"); });
    await step(() => tab("Classes").click());
    await step(() => days(phone).nth(n + 1).click());
    await step(() => phone.getByRole("link", { name: /, (Book|Waitlist)\b/ }).first().click());
    // Where nobody of the family can go, the page says why, and has nothing to press.
    await step(async () => {
      const book = phone.getByRole("button", { name: /^(Book|Join)/ }).last();
      await expect(phone.getByRole("button", { name: "Back" })).toBeVisible();
      await loaded();
      if (await book.isVisible()) await book.click();
    });
    await step(async () => { await phone.getByRole("button", { name: "Back" }).click(); await tab("Home").click(); });
    await step(async () => { await open("Front desk"); await atDesk(); });
    await step(() => tab("Door code").click());
    await step(scan);
    await step(() => tab("You").click());
  }
  page.off("request", counts);
  const took = Math.round((Date.now() - from) / 1000);
  test.info().annotations.push({ type: "requests", description: `${asked} in ${took} seconds, ${done} things done` });
  console.log(`requests: ${asked} in ${took} seconds, ${done} things done`);
  expect(took).toBeGreaterThanOrEqual(300);
  expect(asked).toBeLessThan(500);
  await side("Member").click();
  await expect(phone).toHaveCount(0);
});

test("a bill is paid with an invented card", async () => {
  await go("/my/bills", "Bills");
  // The bill itself says what it is for, before and after it is paid.
  const bill = page.getByRole("link", { name: /(Due|Overdue since) / }).first();
  await bill.click();
  await expect(page.getByRole("heading", { level: 1, name: /^Bill \S/ })).toBeVisible();
  await expect(page.getByRole("heading", { level: 2, name: / to pay$/ })).toBeVisible();
  await works("bill");
  const address = new URL(page.url()).pathname;
  await page.getByRole("link", { name: "Bills", exact: true }).last().click();
  await page.getByRole("button", { name: /^Pay / }).click();
  await works("pay");
  await page.keyboard.press("Escape");
  const me = await member();
  await side("Side by side").click();
  await page.goto("/payments");
  await tab("You").click();
  await phone.getByRole("link", { name: /^Bills/ }).click();
  await loaded();
  const newest = page.locator("#main [data-row]").first(), name = `${me.first_name} ${me.last_name}`;
  await expect(newest).not.toContainText(name);
  let asked = 0;
  const counts = () => { asked++; };
  page.on("request", counts);
  await phone.getByRole("button", { name: /^Pay / }).click();
  await phone.getByRole("radio", { name: "Mastercard ending 4444" }).check();
  await phone.getByRole("dialog").getByRole("button", { name: /^Pay / }).click();
  await expect(phone.getByRole("heading", { name: "Nothing to pay" })).toBeVisible();
  // The staff's list was open all the time, and has it now.
  await expect(newest).toContainText(name, { timeout: 10_000 });
  await expect(newest).toContainText("Mastercard ending 4444");
  await page.waitForTimeout(5_500);
  await loaded();
  test.info().annotations.push({ type: "requests", description: `${asked} for one payment on both sides, the later looks counted` });
  console.log(`requests: ${asked} for one payment on both sides`);
  page.off("request", counts);
  await newest.getByRole("link", { name }).click();
  await expect(page.getByText("Asked for by the member")).toBeVisible();
  // Nothing of the list shows through the panel that lies over it.
  expect(await page.locator("#beside > .panel").evaluate((panel) => {
    const { left, right, top, bottom } = panel.getBoundingClientRect();
    return Array.from({ length: 20 }, (_, n) => [left + ((right - left) * (n % 5 + 0.5)) / 5, top + ((bottom - top) * (n + 0.5)) / 20] as const).every(([x, y]) => panel.contains(document.elementFromPoint(x, y)));
  })).toBe(true);
  await page.screenshot({ path: "shots/side-payment-1440.png" });
  await side("Member").click();
  await expect(page).toHaveURL("/my/bills");
  await expect(page.getByRole("button", { name: "Change Mastercard ending 4444" })).toBeVisible();
  await page.goto(address);
  await expect(page.getByRole("heading", { name: /^Paid on [A-Z][a-z]{2} \d{1,2}, \d{4}$/ })).toBeVisible();
  await expect(page.getByText("Nothing to pay")).toHaveCount(0);
  await expect(page.getByText("Mastercard ending 4444")).toBeVisible();
  await works("receipt");
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save as PDF" }).click()]);
  expect(file.suggestedFilename()).toBe(`Receipt-${(await page.getByRole("heading", { level: 1 }).innerText()).replace("Bill ", "")}.pdf`);
  expect((await readFile((await file.path())!)).subarray(0, 4).toString()).toBe("%PDF");
});

test("a member changes how to reach them, and the staff's page beside it has it at once", async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await go("/my/account", (await member()).last_name);
  await side("Side by side").click();
  await page.goto(`/members/${(await member()).id}`);
  const contact = page.locator("#main .aside").filter({ has: page.getByRole("heading", { name: "Contact" }) });
  await expect(contact).toBeVisible();
  await page.evaluate(() => { (window as { same?: boolean }).same = true; });
  // The staff's page was loaded anew, and the phone beside it is where the member was.
  await expect(phone.getByRole("heading", { level: 1, name: (await member()).last_name })).toBeVisible();
  await phone.getByRole("link", { name: /Your details/ }).click();
  const field = (name: string) => phone.getByLabel(name, { exact: true }), save = phone.getByRole("button", { name: "Save" });
  await expect(phone.getByText("To change these, please see the front desk.")).toBeVisible();
  await expect(save).toBeDisabled();
  await field("Phone").fill("call me");
  await field("Street").fill("9 Mole Street");
  await field("Town").fill("Tidewater");
  await save.click();
  await expect(phone.getByText("This is not a phone number.")).toBeVisible();
  await expect(field("Street")).toHaveValue("9 Mole Street");
  await field("Phone").fill("+1 212 555 0177");
  await save.click();
  // What is said stands inside the phone, and no part of it is cut off.
  const told = phone.locator(".toast", { hasText: "Saved." });
  await expect(told).toBeVisible();
  const [said, screen] = [(await told.boundingBox())!, (await phone.locator(".m-phone-in").boundingBox())!];
  expect(said.x).toBeGreaterThan(screen.x + 7);
  expect(said.x + said.width).toBeLessThan(screen.x + screen.width - 7);
  await expect(contact).toContainText("9 Mole Street", { timeout: 10_000 });
  await expect(contact).toContainText("212 555 0177");
  await expect(save).toBeDisabled();
  expect(await page.evaluate(() => (window as { same?: boolean }).same)).toBe(true);
  await together("details");
  await keepsNothing();
});

test("staff choose a color, and the member's pages have it at once and after they open again", async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await go("/my", "Home");
  await side("Side by side").click();
  const club = (await page.evaluate(async () => { const all = await (await fetch("/v1/clubs")).json() as { id: string; name: string }[]; return all.find((c) => c.name === "Tidewater Harbour")!.id; }));
  await page.goto(`/settings/members-look?club=${club}`);
  const field = page.getByLabel("Color of buttons and links"), save = page.getByRole("button", { name: "Save" });
  const main = () => phone.locator(".m-tabs [aria-current]").evaluate((e) => getComputedStyle(e).color);
  await expect(field).toBeVisible();
  const before = await main();
  await field.fill("#ffd100");
  await expect(page.getByText(/the words of a button are dark/)).toBeVisible();
  await field.fill("#8f1d2c");
  await expect(page.getByText(/the words of a button are dark/)).toHaveCount(0);
  expect(await main()).toBe(before);
  await page.getByRole("button", { name: "Choose an image for the picture on Home" }).click();
  await page.getByRole("dialog").getByRole("button").filter({ has: page.locator("img") }).first().click();
  await save.click();
  await expect.poll(main, { timeout: 10_000 }).toBe("rgb(143, 29, 44)");
  await together("look");
  await go("/my", "Home");
  const rooms = page.locator(".m-rooms img");
  await expect(rooms).toHaveAttribute("src", /^data:image\//);
  // Nothing is written on it, and it leaves room for what comes next.
  await expect(page.locator(".m-rooms")).toHaveText("");
  await works("look-home");
  await go("/my/classes", "Classes");
  await works("look-classes");
  // The other tests see the club as it was.
  await side("Run the club").click();
  await page.goto(`/settings/members-look?club=${club}`);
  await page.getByRole("button", { name: "Use the look of all clubs" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Use it" }).click();
  await expect(field).toHaveValue("");
  await keepsNothing();
});

test("a membership shows no day before its club is known", async () => {
  let answer = () => {};
  const held = new Promise<void>((done) => { answer = done; });
  await page.route("**/v1/demo/me/clubs", async (route) => { await held; await route.continue(); }, { times: 1 });
  await go("/my/membership", "Membership");
  await expect(page.locator(".m-waits, .m-wait").first()).toBeVisible();
  const since = page.locator("dt", { hasText: "Since" });
  await expect(since).toHaveCount(0);
  answer();
  await expect(since.first()).toBeVisible();
  await loaded();
});

/** The club of the demo works in Harbor, so what a club that does not would answer is put in place of the demo's answers. That stays on a page
 * of its own, which is closed at the end. It is in the same copy, because one address can hold only a few. */
test.describe("while another system has not answered", () => {
  let shared: Page;
  test.beforeAll(async () => {
    shared = page;
    page = await context.newPage();
    page.on("pageerror", (e) => trouble.push(e.message));
    page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/my");
  });
  test.afterAll(async () => { await page.unrouteAll({ behavior: "ignoreErrors" }); await page.close(); page = shared; });

  type Request = { id: string; what: string; state: string; class_id: string; name: string; asked_at: string; detail: string } & Record<string, unknown>;
  /** What the club has not answered, and how it answers in the end. */
  const asked: { open: Request[]; ended: Map<string, Request>; sent: number } = { open: [], ended: new Map(), sent: 0 };
  const CHECKING = "We are checking whether this went through. Please do not do it again yet.";

  test("a booking the club has not answered yet is in sight on each page, and is no failure", async () => {
    const c = await free();
    await page.route("**/v1/demo/me/requests", (route) => route.fulfill({ json: asked.open }));
    await page.route("**/v1/demo/me/requests/*", (route) => route.fulfill({ json: asked.ended.get(route.request().url().split("/").pop()!) }));
    await page.route("**/v1/demo/me/bookings", async (route) => {
      if (route.request().method() !== "POST") return route.continue();
      const { class_id, person_id } = route.request().postDataJSON() as { class_id: string; person_id: string };
      asked.sent++;
      const made: Request = { id: `0190a000-0000-7000-8000-00000000000${asked.sent}`, url: "", what: "book", state: "checking", person_id, class_id, name: c.name, starts_at: c.starts_at, time_zone: "America/New_York", result_id: "0190a000-0000-7000-8000-0000000000ff", asked_at: new Date().toISOString(), detail: CHECKING, booking: null };
      asked.open.push(made);
      return route.fulfill({ status: 202, json: made });
    });
    // A day at a time, as on a phone.
    await page.setViewportSize({ width: 390, height: 844 });
    await go("/my/classes", "Classes");
    await loaded();
    await days().nth(c.n).click();
    await line(c).click();
    const one = page.locator(".m-class"), name = c.name;
    await expect(one.getByRole("heading", { level: 1, name })).toBeVisible();
    await one.locator(".m-foot").getByRole("button", { name: /^Book/ }).click();
    await expect(one.getByRole("status")).toContainText("Being checked by the club");
    // It can't be asked for twice, and nothing says that it went wrong.
    await expect(one.getByText("Checking", { exact: true })).toBeVisible();
    await expect(page.locator(".failed")).toHaveCount(0);
    await works("asked-class");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole("button", { name: "Back" }).click();
    await expect(line(c).getByText("Checking")).toBeVisible();
    await works("asked-classes");

    for (const [to, shot] of [["Home", "home"], ["Bookings", "bookings"]] as const) {
      await page.goto(to === "Home" ? "/my" : "/my/bookings");
      const part = page.locator(".m-part").filter({ has: page.getByRole("heading", { name: "Being checked by the club" }) });
      await expect(part).toContainText(name);
      await expect(part).toContainText("You do not need to ask again.");
      await expect(part).not.toContainText("has not answered yet");
      await works(`asked-${shot}`);
    }
    expect(asked.sent).toBe(1);
  });

  test("after two minutes it says to ask at the front desk, and a no stays until it was read", async () => {
    asked.open[0]!.asked_at = new Date(Date.now() - 180_000).toISOString();
    await page.goto("/my");
    await expect(page.getByText("The club has not answered yet. Please see the front desk before you come.")).toBeVisible();
    await works("asked-late");
    const [was] = asked.open.splice(0);
    asked.ended.set(was!.id, { ...was!, state: "refused", detail: "This class is full." });
    const no = page.getByRole("alert").filter({ hasText: was!.name });
    await expect(no).toContainText("This class is full.", { timeout: 15_000 });
    await expect(page.getByRole("heading", { name: "Not booked" })).toBeVisible();
    await works("asked-refused");
    // It is there on another page too, and gone once it was read.
    const menu = page.getByRole("navigation", { name: "Pages" }).filter({ visible: true });
    await menu.getByRole("link", { name: "You", exact: true }).click();
    await expect(no).toHaveCount(0);
    await menu.getByRole("link", { name: "Home", exact: true }).click();
    await no.getByRole("button", { name: /^OK/ }).click();
    await expect(no).toHaveCount(0);
  });

  test("a yes is said on whatever page the member is by then", async () => {
    const one: Request = { ...[...asked.ended.values()][0]!, id: "0190a000-0000-7000-8000-0000000000aa", state: "checking", asked_at: new Date().toISOString(), detail: CHECKING };
    asked.open.push(one);
    await page.goto("/my/bookings");
    await expect(page.getByText("Being checked by the club")).toBeVisible();
    await page.getByRole("navigation", { name: "Pages" }).filter({ visible: true }).getByRole("link", { name: "You", exact: true }).click();
    asked.open.splice(0);
    asked.ended.set(one.id, { ...one, state: "done", detail: "It is done." });
    await expect(page.getByText(`${one.name} is booked.`)).toBeVisible({ timeout: 15_000 });
  });

  test("a booking that is given up says so wherever it is shown, and still stands after a no", async () => {
    await page.goto("/my");
    const ahead = (await ask<{ bookings: (Its & { starts_at: string; ends_at: string; time_zone: string })[] }>("/bookings?limit=100")).bookings.filter((b) => b.state === "booked" && !b.cancelled_by_club && Date.parse(b.ends_at) > Date.now());
    const family = [await member(), ...await ask<{ id: string; first_name: string }[]>("/household")];
    const goes = (b: Its) => ahead.filter((x) => x.class_id === b.class_id).length, first = ahead[0]!, alone = ahead.find((b) => goes(b) === 1)!;
    expect(alone, "the stories before this one left a booking of one alone").toBeTruthy();
    const gives = (b: typeof first): Request => ({ id: "0190a000-0000-7000-8000-0000000000bb", url: "", what: "cancel_booking", state: "checking", person_id: b.person_id, class_id: b.class_id, name: b.name, starts_at: b.starts_at, time_zone: b.time_zone, result_id: b.id, asked_at: new Date(Date.now() - 180_000).toISOString(), detail: CHECKING, booking: null });
    asked.open.push(gives(first));
    const next = page.getByRole("region", { name: "Next" });
    await page.goto("/my");
    await expect(next).toContainText("Checking your cancellation");
    // The first may be a class that has begun.
    await expect(page.getByText(`Please see the front desk${Date.parse(first.starts_at) > Date.now() ? " before you come" : ""}.`)).toBeVisible();
    await works("asked-leaving");
    // It can't be asked for twice.
    const leaving = page.locator("button.m-row").filter({ hasText: "Checking your cancellation" }).first();
    await page.goto("/my/bookings");
    if (goes(first) > 1) {
      // Where several of the family go, the line leads to the class, which has each of them.
      await leaving.click();
      const who = family.find((p) => p.id === first.person_id)!.first_name;
      await expect(page.locator("li.m-person").filter({ hasText: who }).getByText("Checking", { exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: `Change the booking of ${who}`, exact: true })).toHaveCount(0);
      asked.open.splice(0, 1, gives(alone));
      await page.goto("/my/bookings");
    }
    await leaving.click();
    const sheet = page.getByRole("dialog");
    await expect(sheet).toContainText("The club is checking your cancellation.");
    await expect(sheet.getByRole("button", { name: "Cancel booking" })).toHaveCount(0);
    await works("asked-leaving-sheet");
    await sheet.getByRole("button", { name: "Close" }).click();
    asked.open.splice(0, 1, gives(first));
    await page.goto("/my");
    await expect(next).toContainText("Checking your cancellation");
    const [was] = asked.open.splice(0);
    asked.ended.set(was!.id, { ...was!, state: "refused", detail: "It is too late to change this online. Please ask the club." });
    await expect(page.getByRole("heading", { name: "Not cancelled" })).toBeVisible({ timeout: 15_000 });
    await expect(page.getByRole("alert").getByText("Your booking still stands.")).toBeVisible();
    await expect(next).not.toContainText("Checking your cancellation");
  });

  test("nothing else can be changed while the end of a membership is being checked", async () => {
    const its = (await ask<Record<string, string>[]>("/memberships")).find((m) => m.pays && m.state !== "ended")!;
    await page.goto("/my/membership");
    await expect(page.getByRole("heading", { name: "Change" })).toHaveCount(1);
    asked.open.push({ id: "0190a000-0000-7000-8000-0000000000cc", url: "", what: "cancel_membership", state: "checking", person_id: null, class_id: "", name: its.plan!, starts_at: null, time_zone: null, result_id: its.id, asked_at: new Date().toISOString(), detail: CHECKING, booking: null });
    await page.goto("/my/membership");
    await expect(page.getByText("Being checked by the club")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Change" })).toHaveCount(0);
    await works("asked-membership");
    asked.open.splice(0);
  });

  test("a member whose club has not switched yet reads what to do until then", async () => {
    let soon = true;
    await page.route("**/v1/demo/me", async (route) => { const real = await route.fetch(); await route.fulfill({ response: real, json: { ...await real.json(), not_yet: soon } }); });
    for (const path of ["/my", "/my/classes", "/my/bills", "/my/code"]) {
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1, name: "Coming soon" })).toBeVisible();
      await expect(page.getByText("Keep using the app or website you use today")).toBeVisible();
      await expect(page.getByRole("navigation", { name: "Pages" })).toHaveCount(0);
    }
    await works("not-yet");
    // The club switches, and the page is there.
    soon = false;
    await page.goto("/my/bills");
    await expect(page.getByRole("heading", { level: 1, name: "Bills" })).toBeVisible();
  });
});

/** Courts and fields, on a page of its own in the same copy. They come before the freeze, because nobody can book while the membership is frozen. */
test.describe("courts and fields", () => {
  let shared: Page, day = "", room = "";
  test.beforeAll(async () => {
    shared = page;
    page = await context.newPage();
    page.on("pageerror", (e) => trouble.push(e.message));
    page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/my");
  });
  test.afterAll(async () => { await page.close(); page = shared; });

  /** One court or field in the list, and what stands beside the list once it is opened. */
  const row = (name: string) => page.getByRole("main").getByRole("link", { name: new RegExp(`^${name}`) });
  const panel = () => page.getByRole("complementary", { name: "Court or field" });
  const times = () => panel().getByRole("group", { name: /Morning|Afternoon|Evening/ }).getByRole("button");
  const ahead = () => page.getByRole("complementary", { name: "Your bookings" }).getByRole("listitem");
  const sheet = () => page.getByRole("dialog");
  const courts = async () => { await page.goto("/my/classes"); await page.getByRole("group", { name: "What to book" }).getByRole("button", { name: "Courts and fields" }).click(); await expect(page).toHaveURL(/\/my\/spaces/); await loaded(); };

  test("a member finds a free court and books it", async () => {
    await courts();
    await expect(row("Squash Court 1")).toBeVisible();
    // Neither who has the other times nor what a hall is divided into is said.
    await expect(page.getByRole("main")).not.toContainText(/Part of|Booked by|Badminton/);
    await page.getByRole("group", { name: "Day" }).getByRole("button").nth(2).click();
    await loaded();
    await works("courts-day");
    room = "Sports Hall North";
    await row(room).click();
    await loaded();
    await expect(panel()).toContainText("Nothing to pay");
    await panel().getByRole("button", { name: "60 minutes" }).click();
    await times().first().click();
    await expect(panel()).toContainText(/Free to cancel until|too late to cancel/);
    await works("courts-book");
    // On a narrow window the court was a page of its own for a moment, which begins anew.
    await times().first().click();
    await panel().getByRole("button", { name: /^Book / }).click();
    await expect(page.getByText(/^Booked.* to .*\.$/).first()).toBeVisible();
    await expect(panel().getByRole("button", { name: /^Cancel the booking/ })).toHaveCount(1);
    // The choice is closed until somebody asks for it again.
    await expect(times()).toHaveCount(0);
    await works("courts-has-one");
    await panel().getByRole("button", { name: "Book another time" }).click();
    await expect(times().first()).toBeVisible();
    await panel().getByRole("link", { name: "Close" }).click();
    await expect(ahead().filter({ hasText: room })).toHaveCount(1);
    day = (await ask<{ starts_local: string }[]>("/space-bookings"))[0]!.starts_local.slice(0, 10);
  });

  test("staff see who booked it, and cancel it with a reason the member reads", async () => {
    await side("Run the club").click();
    await page.goto(`/schedule?view=day&by=room&day=${day}`);
    await loaded();
    const its = page.getByRole("region", { name: room, exact: true }).getByRole("button", { name: /Booked by a member/ }).first();
    await its.scrollIntoViewIfNeeded();
    await works("courts-staff-day");
    await its.click();
    await expect(sheet()).toContainText("Booked by");
    await sheet().getByRole("link").click();
    await page.goto(`${new URL(page.url()).pathname}/bookings`);
    const list = page.getByRole("table", { name: "Coming up" }).getByRole("row").filter({ hasText: "Court or field" }).filter({ hasText: room });
    await expect(list).toContainText("Booked");
    await works("courts-staff-person");
    await list.getByRole("button", { name: /^Cancel / }).click();
    await sheet().getByRole("button", { name: "Cancel booking" }).click();
    await sheet().getByLabel("Reason").fill("The floor is being repaired");
    await works("courts-staff-cancel");
    await sheet().getByRole("button", { name: "Cancel booking" }).click();
    await expect(page.getByText(/^Booking cancelled/).first()).toBeVisible();
    await page.goto("/closures/members");
    await loaded();
    await works("courts-staff-list");

    await side("Member").click();
    await expect(page).toHaveURL("/my");
    await courts();
    await ahead().filter({ hasText: room }).getByRole("button").click();
    await expect(sheet()).toContainText("The floor is being repaired");
    await works("courts-cancelled");
  });

  test("a member cancels in time", async () => {
    await courts();
    await page.getByRole("group", { name: "Day" }).getByRole("button").nth(4).click();
    await loaded();
    await row("Squash Court 1").click();
    await loaded();
    await times().last().click();
    await panel().getByRole("button", { name: /^Book / }).click();
    await panel().getByRole("button", { name: /^Cancel the booking/ }).click();
    const mine = ahead().filter({ hasText: "Squash Court 1" });
    await works("courts-cancel");
    await sheet().getByRole("button", { name: "Cancel booking" }).click();
    await expect(sheet()).toHaveCount(0);
    await panel().getByRole("link", { name: "Close" }).click();
    await expect(mine).toHaveCount(0);
  });

  test("a club says how members book, and sees how many bookings stay", async () => {
    await side("Run the club").click();
    await page.goto("/schedule-setup/rooms");
    await loaded();
    await page.getByRole("link", { name: "Squash Court 1" }).first().click();
    await expect(sheet()).toContainText("Members can book it from");
    await sheet().getByRole("button", { name: "Change how members book it" }).click();
    await expect(sheet()).toContainText(/bookings? by members (is|are) ahead/);
    await works("courts-settings");
    await sheet().getByRole("checkbox", { name: "Members can book it in their account" }).uncheck();
    await sheet().getByRole("button", { name: "Save changes" }).click();
    await expect(page.getByText("Members can no longer book Squash Court 1.").first()).toBeVisible();
    await side("Member").click();
    await expect(page).toHaveURL("/my");
    await courts();
    await expect(row("Squash Court 1")).toHaveCount(0);
  });
});

test("a freeze says what it does before it is saved", async () => {
  await go("/my/membership", "Membership");
  await page.getByRole("button", { name: /^Freeze/ }).click();
  const dialog = page.getByRole("dialog"), save = dialog.getByRole("button", { name: /^Freeze from/ });
  await expect(save).toBeEnabled();
  await works("freeze");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("To change this freeze, please see the front desk.")).toBeVisible();
  await page.getByRole("button", { name: /^End membership/ }).click();
  await expect(dialog.getByRole("button", { name: /^End on/ })).toBeEnabled();
  await works("end");
  await page.keyboard.press("Escape");
});

test("a paper is signed inside the member's pages, and nothing of its link is left", async () => {
  await go("/my/papers", "Papers");
  await loaded();
  const signed = page.locator(".m-part").filter({ hasText: "Signed" }).getByRole("listitem"), before = await signed.count();
  await page.getByRole("button", { name: /^Sign: / }).first().click();
  await expect(page).toHaveURL("/my/sign");
  const agree = page.getByRole("button", { name: "Agree and continue" });
  await expect(agree.or(page.getByLabel("Your full name"))).toBeVisible();
  await works("sign");
  if (await agree.isVisible()) await agree.click();
  const done = page.getByRole("heading", { level: 1, name: "Signed. Thank you." }), name = page.getByLabel("Your full name");
  // Which paper it is: its title, whom it is for, and "1 of 2" when there are several.
  const at = async () => (await page.locator(".sign > :is(h1, .quiet, .sign-for)").allTextContents()).join(" ");
  for (let n = 0; n < 6; n++) {
    await expect(name.or(done)).toBeVisible();
    if (await done.isVisible()) break;
    if (n === 0) await works("sign-paper");
    const now = await at();
    for (const ways of await page.locator("fieldset.ways").all()) await ways.getByRole("radio").last().check();
    for (const field of await page.locator(".sign form :is(textarea, input:not([type=radio], [type=checkbox], [name=name]))").all()) if (!(await field.inputValue())) await field.fill("None");
    await name.fill("Ana Moss");
    for (const tick of await page.getByRole("checkbox").all()) await tick.check();
    await page.locator(".sign form").getByRole("button", { name: /^Sign/ }).click();
    await expect.poll(at).not.toBe(now);
  }
  await expect(done).toBeVisible();
  await keepsNothing();
  await page.getByRole("link", { name: "Back to papers" }).click();
  await expect(page).toHaveURL("/my/papers");
  await expect.poll(() => signed.count()).toBeGreaterThan(before);
});

test("the bar shows the member's side at once to somebody who never chose it", async () => {
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto("/?as=front-desk");
    await expect(page).toHaveURL("/desk");
    await expect(page.getByRole("main")).toBeVisible();
    await expect(side("Member")).toBeInViewport();
    await expect(side("Member")).toHaveAttribute("aria-pressed", "false");
    await page.screenshot({ path: `shots/member-bar-${width}.png` });
  }
  await page.goto("/?as=administrator");
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  await expect(page).toHaveURL("/");
  await expect(page.getByRole("main")).toBeVisible();
});

test("an answer about the last role that comes late does not bring that role back", async () => {
  await page.goto("/?as=front-desk");
  // The page has kept who this is, so it opens at once the next time.
  await expect(bar().getByRole("button", { name: /^Viewing as Front desk/ })).toBeVisible();
  let asked = 0;
  const step = () => { let done = () => {}; const at = new Promise<void>((r) => { done = r; }); return { at, done }; };
  const [read, turned, shown] = [step(), step(), step()];
  // The page asks who is signed in, and the answer is on its way until the role has changed.
  await page.route("**/v1/session", async (route) => {
    const turn = ++asked;
    if (turn === 1) {
      const response = await route.fetch();
      read.done();
      await turned.at;
      await route.fulfill({ response });
      await page.waitForTimeout(300);
      return shown.done();
    }
    if (turn === 2) await shown.at;
    await route.continue();
  });
  await page.route("**/v1/demo/staff", async (route) => {
    await read.at;
    await route.fulfill({ response: await route.fetch() });
    await page.waitForTimeout(100);
    turned.done();
  });
  await page.goto("/?as=administrator");
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  await expect.poll(() => asked).toBeGreaterThan(2);
  await expect(page).toHaveURL("/");
  await page.unrouteAll({ behavior: "wait" });
});

test("without a copy the pages of the member lead to the door, and back", async () => {
  // One address can hold only a few copies, and demo.spec.ts takes some, so this visitor gets their own back.
  const cookies = await context.cookies();
  await context.clearCookies();
  await page.goto("/my/classes");
  await expect(page).toHaveURL("/sign-in");
  const door = page.getByRole("button", { name: /^Be a member/ });
  await expect(door).toBeVisible();
  await context.addCookies(cookies);
  await door.click();
  await expect(page.getByRole("heading", { level: 1, name: "Classes" })).toBeVisible();
});
