import { type BrowserContext, expect, type Locator, type Page, test } from "@playwright/test";
import { problems } from "./readable";

/** `harbor serve --demo`, as in demo.spec.ts. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext, page: Page, phone: Locator;
const trouble: string[] = [];

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } });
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
const go = async (path: string, name: string) => { await page.goto(path); await expect(page.getByRole("heading", { level: 1, name })).toBeVisible(); };
const loaded = async () => { await expect(page.locator(".loading, .m-waits, .m-next.waits")).toHaveCount(0); await page.waitForLoadState("networkidle"); };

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
/** Whom the visitor is on the member's side. */
const member = () => page.evaluate(async () => {
  const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string };
  return await (await fetch("/v1/demo/me", { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } })).json() as { id: string; first_name: string; last_name: string };
});
/** What is ahead for the member and the children, in the order the page shows it. */
const theirs = () => page.evaluate(async () => {
  const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string };
  const headers = { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` };
  return (await (await fetch("/v1/demo/me/bookings?limit=100", { headers })).json() as { bookings: { name: string; class_id: string; state: string; can_cancel: boolean }[] }).bookings;
});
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
  await works("home");
  await keepsNothing();
});

test("every page of the member can be read on every screen", async () => {
  for (const [path, name] of [["/my/classes", "Classes"], ["/my/bookings", "Your bookings"], ["/my/code", "Door code"], ["/my/family", "Family"], ["/my/membership", "Membership"], ["/my/bills", "Bills"], ["/my/papers", "Papers"], ["/my/messages", "Messages"], ["/my/account", "Account"]] as const) {
    await go(path, name);
    await works(path.slice(4));
  }
  await go("/my/nowhere", "Page not found");
  await keepsNothing();
});

test("late in the day the classes that are over make room for tomorrow", async () => {
  // The club's own day, whatever the time is where this runs. Only what the page takes for now is changed, never the server.
  const { zone, classes } = await page.evaluate(async () => {
    const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string; club: { id: string; time_zone: string } };
    const read = await fetch(`/v1/demo/me/classes?club_id=${visit.club.id}`, { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } });
    return { zone: visit.club.time_zone, classes: (await read.json() as { classes: { id: string; date: string; name: string; state: string; starts_at: string; ends_at: string }[] }).classes };
  });
  const day = (at: Date) => at.toLocaleDateString("en-CA", { timeZone: zone });
  const days = [...new Set(classes.map((c) => c.date))].sort(), today = days[0]!, ofToday = classes.filter((c) => c.date === today);
  // A class the member has says so, and not that it has started.
  const has = (await theirs()).map((b) => b.class_id), first = ofToday.find((c) => c.state !== "cancelled" && !has.includes(c.id))!;
  const rows = () => page.locator(".m-classes li"), begun = () => rows().filter({ hasText: first.name }).first(), last = ofToday.map((c) => c.ends_at).sort().at(-1)!;
  expect(day(new Date(first.starts_at))).toBe(today);
  // A browser context of its own, with the same copy: a clock set on one page stands still on every page of its context, also in later stories.
  const shared = page, apart = await context.browser()!.newContext({ baseURL, viewport: { width: 1440, height: 900 }, storageState: await context.storageState() });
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
    await expect(begun().getByRole("button", { name: /^(Book|Join)/ })).toHaveCount(0);
    await expect(page.getByText("No more classes today.")).toHaveCount(0);
    // A minute after the last one ended: none of today is left, and tomorrow stands below it.
    await page.clock.setFixedTime(new Date(Date.parse(last) + 60_000));
    await go("/my/classes", "Classes");
    await loaded();
    await expect(page.getByText("No more classes today.")).toBeVisible();
    await expect(page.locator(".m-date")).toHaveText(["Today", "Tomorrow"]);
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
  await go("/my/classes", "Classes");
  const strip = page.locator(".m-week"), days = page.getByRole("group", { name: "Day" }).getByRole("button");
  await expect(strip).toBeVisible();
  const before = (await strip.boundingBox())!;
  await expect(days).toHaveCount(0);
  answer();
  await expect(days).toHaveCount(14);
  expect((await strip.boundingBox())!.height).toBe(before.height);
  await loaded();
});

test("a class booked as the member is on the staff's side, and cancelled there it is gone here", async () => {
  await go("/my/classes", "Classes");
  await loaded();
  const book = page.getByRole("button", { name: /^Book / }).first();
  // Another day, so that nothing the member has already is at the same time.
  const days = page.getByRole("group", { name: "Day" }).getByRole("button");
  let made = "";
  for (let n = 1; n < 14 && !made; n++) {
    if (((await days.nth(n).getAttribute("class")) ?? "").includes("has")) continue;
    await days.nth(n).click();
    await loaded();
    if (!(await book.isVisible())) continue;
    await book.click();
    const sheet = page.getByRole("dialog");
    if (n === 1 || !made) await works("class");
    await sheet.getByRole("button", { name: /^Book/ }).click();
    const said = page.getByText(/ is booked\.$/).first();
    await expect(said.or(sheet.getByRole("alert"))).toBeVisible();
    if (await said.isVisible()) made = (await said.textContent())!.replace(/ is booked\.$/, "");
    else await sheet.getByRole("button", { name: "Close" }).click();
  }
  expect(made).not.toBe("");

  await page.getByRole("button", { name: "Booked", exact: true }).first().click();
  const mine = await page.evaluate(async () => {
    const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string };
    const headers = { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` };
    const me = await (await fetch("/v1/demo/me", { headers })).json() as { id: string; last_name: string };
    const all = await (await fetch("/v1/demo/me/bookings?limit=100", { headers })).json() as { bookings: { id: string; name: string; class_id: string; person_id: string; state: string }[] };
    return { me, bookings: all.bookings };
  });
  const its = mine.bookings.find((b) => b.name === made && b.person_id === mine.me.id && b.state === "booked")!;
  await page.keyboard.press("Escape");

  await side("Run the club").click();
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  // The first page of a member shows the next few only.
  await page.goto(`/members/${mine.me.id}/bookings`);
  await expect(page.getByRole("heading", { level: 1 })).toContainText(mine.me.last_name);
  await expect(page.getByRole("main").getByText(made).first()).toBeVisible();
  const status = await page.evaluate(async (id) => (await fetch(`/v1/bookings/${id}/cancel`, { method: "POST", headers: { "content-type": "application/json", "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, body: "{}" })).status, its.id);
  expect(status).toBeLessThan(300);
  await side("Member").click();
  await expect(page).toHaveURL("/my");
  await go("/my/bookings", "Your bookings");
  await loaded();
  expect(await page.getByRole("listitem").filter({ hasText: made }).count()).toBe(mine.bookings.filter((b) => b.name === made).length - 1);
});

test("a booking is given up, and what it costs is said first", async () => {
  await go("/my/bookings", "Your bookings");
  await loaded();
  const lines = page.locator("button.m-row"), before = await lines.count();
  // The first may be a lesson of a program or a class that has begun, and those stay.
  await lines.nth((await theirs()).findIndex((b) => b.can_cancel)).click();
  await page.getByRole("dialog").getByRole("button", { name: /^(Cancel booking|Leave waitlist)$/ }).click();
  await works("cancel");
  await page.getByRole("dialog").getByRole("button", { name: /^(Cancel booking|Leave waitlist)$/ }).click();
  await expect(page.getByText(/^(Booking cancelled|You left the waitlist)\.$/).first()).toBeVisible();
  await expect(lines).toHaveCount(before - 1);
});

test("a class the club moves or cancels says so to the member", async () => {
  // The next one that is still ahead. Before it there may be one that has begun.
  const its = (await theirs()).find((b) => b.state === "booked" && b.can_cancel)!;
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
  await expect(page.getByText(/^New time.* it was .+$/).first()).toBeVisible();
  await works("moved");
  await staff("cancel");
  await go("/my/bookings", "Your bookings");
  await loaded();
  const row = page.getByRole("listitem").filter({ hasText: "Cancelled by the club" }).filter({ hasText: its.name }).first();
  await expect(row).toBeVisible();
  await expect(page.getByText("Water in the room")).toHaveCount(0);
  await works("called-off");
  await row.getByRole("button").click();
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

  // A place in a class on a day without one, to know which class it is.
  await tab("Classes").click();
  await loaded();
  const days = phone.getByRole("group", { name: "Day" }).getByRole("button"), sheet = phone.getByRole("dialog");
  const book = async () => {
    const [answer] = await Promise.all([
      page.waitForResponse((r) => r.request().method() === "POST" && r.url().endsWith("/v1/demo/me/bookings")),
      sheet.getByRole("button", { name: /^Book/ }).click(),
    ]);
    return answer.ok() ? await answer.json() as { class_id: string; name: string } : undefined;
  };
  let day = 0, made: { class_id: string; name: string } | undefined;
  for (let n = 1; n < 14 && !made; n++) {
    if (((await days.nth(n).getAttribute("class")) ?? "").includes("has")) continue;
    await days.nth(n).click();
    await loaded();
    const first = phone.getByRole("button", { name: /^Book / }).first();
    if (!(await first.isVisible())) continue;
    await first.click();
    made = await book();
    day = n;
    if (!made) await sheet.getByRole("button", { name: "Close" }).click();
  }
  expect(made).toBeDefined();
  const { class_id, name } = made!;

  // The class is open on the staff's side. No page is loaded again from here on.
  await page.goto(`/schedule?class=${class_id}`);
  const panel = page.getByRole("complementary", { name, exact: true }), taken = panel.getByText(/\d+ of \d+ booked/).first();
  await expect(taken).toBeVisible();
  const [had, of] = (await taken.textContent())!.match(/\d+/g)!.map(Number) as [number, number];
  await page.evaluate(() => { (window as { same?: boolean }).same = true; });
  await tab("Classes").click();
  await days.nth(day).click();
  await loaded();
  await phone.getByRole("button", { name: "Booked", exact: true }).first().click();
  await sheet.getByRole("button", { name: /^Cancel booking$/ }).click();
  await sheet.getByRole("button", { name: /^Cancel booking$/ }).click();
  await expect(panel).toContainText(`${had - 1} of ${of} booked`, { timeout: 10_000 });
  await phone.getByRole("button", { name: new RegExp(`^Book ${name}`) }).first().click();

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
  await phone.getByRole("button", { name: new RegExp(`^Book ${name}`) }).first().click();
  expect(await book()).toBeDefined();
  await expect(panel).toContainText(`${had} of ${of} booked`, { timeout: 10_000 });

  // Staff cancel the class, and the phone hears of it by itself.
  await tab("Account").click();
  await phone.getByRole("link", { name: /^Bookings/ }).click();
  await loaded();
  const lines = phone.locator("button.m-row"), before = await lines.count(), off = lines.filter({ hasText: "Cancelled by the club" }), gone = await off.count();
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
  await expect(phone.getByRole("heading", { name: "Your bookings" })).toHaveCount(1);
  await dialog.getByRole("button", { name: "Cancel class" }).click();
  await expect(panel).toContainText("The coach is ill");
  await expect(off).toHaveCount(gone + 1, { timeout: 10_000 });
  await expect(lines).toHaveCount(before);
  expect(await page.evaluate(() => (window as { same?: boolean }).same)).toBe(true);
  await together("cancelled");

  // A window without the room shows one side, and both again when it is wide.
  await page.setViewportSize({ width: 1279, height: 800 });
  await expect(phone).toHaveCount(0);
  await expect(side("Side by side")).toBeHidden();
  await expect(side("Run the club")).toHaveAttribute("aria-pressed", "true");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(phone.getByRole("heading", { name: "Your bookings" })).toBeVisible();
  await keepsNothing();
});

test("the desk scans the door code of the phone beside it", async () => {
  const me = await member();
  await page.goto("/desk");
  await atDesk();
  await tab("Door code").click();
  await expect(phone.getByRole("img", { name: /^A square code/ })).toBeVisible();
  const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
  await scan();
  const answer = await (await heard).json() as { kind: string; card?: { person_id: string } };
  expect([answer.kind, answer.card?.person_id]).toEqual(["person", me.id]);
  await expect(page.locator("#main").getByRole("heading").filter({ hasText: me.last_name }).first()).toBeVisible();
  await expect(phone.getByRole("img", { name: /^A square code/ })).toBeVisible();
  await together("scan");
});

test("five busy minutes on both sides ask for less than half of what one address may", async () => {
  test.setTimeout(400_000);
  let asked = 0;
  const counts = () => { asked++; };
  page.on("request", counts);
  const sheet = phone.getByRole("dialog");
  const days = phone.getByRole("group", { name: "Day" }).getByRole("button");
  let done = 0;
  // Something every ten seconds. The changes are read again on the other side before the next.
  const step = async (what: () => Promise<unknown>) => { const at = Date.now(); await what(); done++; await page.waitForTimeout(Math.max(0, 10_000 - (Date.now() - at))); };
  const from = Date.now();
  for (let n = 1; n <= 3; n++) {
    await step(async () => { await page.locator("#main .desk-bar").getByRole("link", { name: "Overview" }).click(); await open("Calendar"); });
    await step(() => tab("Classes").click());
    await step(() => days.nth(n + 1).click());
    await step(() => phone.getByRole("button", { name: /^(Book|Join waitlist for) / }).first().click());
    await step(() => sheet.getByRole("button", { name: /^(Book|Join)/ }).last().click());
    await step(async () => { if (await sheet.isVisible()) await sheet.getByRole("button", { name: "Close" }).click(); await tab("Home").click(); });
    await step(async () => { await open("Front desk"); await atDesk(); });
    await step(() => tab("Door code").click());
    await step(scan);
    await step(() => tab("Bills").click());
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
  const bill = page.getByRole("button", { name: /To pay/ }).first();
  await bill.click();
  await expect(page.getByRole("heading", { level: 1, name: /^Bill \S/ })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Still to pay" })).toBeVisible();
  await works("bill");
  const address = new URL(page.url()).pathname;
  await page.getByRole("link", { name: "All bills" }).click();
  await page.getByRole("button", { name: /^Pay / }).click();
  await works("pay");
  await page.keyboard.press("Escape");
  const me = await member();
  await side("Side by side").click();
  await page.goto("/payments");
  await tab("Bills").click();
  await loaded();
  const newest = page.locator("#main [data-row]").first(), name = `${me.first_name} ${me.last_name}`;
  await expect(newest).not.toContainText(name);
  let asked = 0;
  const counts = () => { asked++; };
  page.on("request", counts);
  await phone.getByRole("button", { name: /^Pay / }).click();
  await phone.getByRole("radio", { name: "Mastercard ending 4444" }).check();
  await phone.getByRole("dialog").getByRole("button", { name: /^Pay / }).click();
  await expect(phone.getByText("Everything is paid.")).toBeVisible();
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
  await expect(page.getByText(/^Paid on [A-Z][a-z]{2} \d{1,2}, \d{4}$/)).toBeVisible();
  await expect(page.getByText("Nothing to pay.")).toHaveCount(0);
  await expect(page.getByText("Mastercard ending 4444")).toBeVisible();
  await works("receipt");
});

test("a membership shows no day before its club is known", async () => {
  let answer = () => {};
  const held = new Promise<void>((done) => { answer = done; });
  await page.route("**/v1/demo/me/clubs", async (route) => { await held; await route.continue(); }, { times: 1 });
  await go("/my/membership", "Membership");
  await expect(page.locator(".m-waits").first()).toBeVisible();
  await expect(page.locator(".m-pass")).toHaveCount(0);
  answer();
  await expect(page.locator(".m-pass").first()).toBeVisible();
  await loaded();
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

/** Signs every paper of the page that is open. */
async function signsAll(pictures: boolean) {
  const agree = page.getByRole("button", { name: "Agree and continue" });
  await expect(agree.or(page.getByLabel("Your full name"))).toBeVisible();
  if (pictures) await works("sign");
  if (await agree.isVisible()) await agree.click();
  const done = page.getByRole("heading", { level: 1, name: "Signed. Thank you." }), name = page.getByLabel("Your full name");
  // Which paper it is: its title, whom it is for, and "1 of 2" when there are several.
  const at = async () => (await page.locator(".sign > :is(h1, .quiet, .sign-for)").allTextContents()).join(" ");
  for (let n = 0; n < 6; n++) {
    await expect(name.or(done)).toBeVisible();
    if (await done.isVisible()) break;
    if (pictures && n === 0) await works("sign-paper");
    const now = await at();
    for (const ways of await page.locator("fieldset.ways").all()) await ways.getByRole("radio").last().check();
    for (const field of await page.locator(".sign form :is(textarea, input:not([type=radio], [type=checkbox], [name=name]))").all()) if (!(await field.inputValue())) await field.fill("None");
    await name.fill("Ana Moss");
    for (const tick of await page.getByRole("checkbox").all()) await tick.check();
    await page.locator(".sign form").getByRole("button", { name: /^Sign/ }).click();
    await expect.poll(at).not.toBe(now);
  }
  await expect(done).toBeVisible();
}

test("a paper is signed inside the member's pages, and nothing of its link is left", async () => {
  await go("/my/papers", "Papers");
  await loaded();
  const signed = page.locator(".m-part").filter({ hasText: "Signed" }).getByRole("listitem"), before = await signed.count();
  await page.getByRole("button", { name: /^Sign: / }).first().click();
  await expect(page).toHaveURL("/my/sign");
  await signsAll(true);
  await keepsNothing();
  await page.getByRole("link", { name: "Back to papers" }).click();
  await expect(page).toHaveURL("/my/papers");
  await expect.poll(() => signed.count()).toBeGreaterThan(before);
});

test("a class asks for a paper, and it is booked once that is signed", async () => {
  // A class the member can book as it is, so that nothing but the paper stands in the way.
  const its = await page.evaluate(async () => {
    const plain = { "x-harbor-request": "1", "content-type": "application/json" };
    const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: plain, body: "{}" })).json() as { access_token: string; club: { id: string } };
    const me = { ...plain, authorization: `Bearer ${visit.access_token}` };
    const { from, classes } = await (await fetch(`/v1/demo/me/classes?club_id=${visit.club.id}`, { headers: me })).json() as { from: string; classes: { id: string; name: string; date: string; state: string; starts_at: string }[] };
    for (const c of classes.filter((c) => c.state === "open" && Date.parse(c.starts_at) > Date.now() + 26 * 3_600_000)) {
      const made = await fetch("/v1/demo/me/bookings", { method: "POST", headers: { ...me, "idempotency-key": crypto.randomUUID() }, body: JSON.stringify({ class_id: c.id }) });
      if (made.status !== 201) continue;
      await fetch(`/v1/demo/me/bookings/${(await made.json() as { id: string }).id}`, { method: "DELETE", headers: { ...me, "idempotency-key": crypto.randomUUID() } });
      const { activity_id } = await (await fetch(`/v1/schedule/sessions/${c.id}`, { headers: plain })).json() as { activity_id: string };
      return { ...c, activity_id, from };
    }
  });
  expect(its, "the member can book something this week").toBeTruthy();

  await side("Run the club").click();
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  await page.goto(`/schedule-setup?edit=${its!.activity_id}`);
  const form = page.getByRole("dialog");
  await form.getByLabel("Document to sign").selectOption("House rules");
  await works("class-document");
  await form.getByRole("button", { name: "Save changes" }).click();
  await expect(form).toHaveCount(0);

  await side("Member").click();
  await go("/my/classes", "Classes");
  await loaded();
  const opens = async () => {
    await page.getByRole("group", { name: "Day" }).getByRole("button").nth(Math.round((Date.parse(its!.date) - Date.parse(its!.from)) / 86_400_000)).click();
    await loaded();
    const at = new Date(its!.starts_at).toLocaleTimeString("en-US", { timeZone: "America/New_York", hour: "numeric", minute: "2-digit" });
    await page.getByRole("button", { name: new RegExp(`^Book ${its!.name}, ${at.replace(/\s/g, "\\s")}$`) }).first().click();
  };
  await opens();
  await form.getByRole("button", { name: /^Book/ }).click();
  await expect(form.getByText("There is a paper to sign before this class.")).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.screenshot({ path: `shots/member-class-sign-${width}-light.png` });
    expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await form.getByRole("button", { name: "Sign it now" }).click();
  await expect(page).toHaveURL("/my/sign");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await signsAll(false);
  await page.getByRole("link", { name: "Back to classes" }).click();
  await expect(page).toHaveURL("/my/classes");
  await opens();
  await form.getByRole("button", { name: /^Book/ }).click();
  await expect(page.getByText(`${its!.name} is booked.`).first()).toBeVisible();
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
