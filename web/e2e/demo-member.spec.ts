import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { problems } from "./readable";

/** `harbor serve --demo`, as in demo.spec.ts. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext, page: Page;
const trouble: string[] = [];

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial", timeout: 180_000 });

const bar = () => page.getByRole("region", { name: "About this demo" });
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

test("a bill is paid with an invented card", async () => {
  await go("/my/bills", "Bills");
  await page.getByRole("button", { name: /^Pay / }).click();
  await works("pay");
  await page.getByRole("radio", { name: "Mastercard ending 4444" }).check();
  await page.getByRole("dialog").getByRole("button", { name: /^Pay / }).click();
  await expect(page.getByText("Everything is paid.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Change Mastercard ending 4444" })).toBeVisible();
});

test("a freeze says what it does before it is saved", async () => {
  await go("/my/membership", "Membership");
  await page.getByRole("button", { name: /^Freeze/ }).click();
  const dialog = page.getByRole("dialog"), save = dialog.getByRole("button", { name: /^Freeze from/ });
  await expect(save).toBeEnabled();
  await works("freeze");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await page.getByRole("button", { name: /^Call off the freeze/ }).click();
  await dialog.getByRole("button", { name: "Call off the freeze" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Freeze/ })).toBeVisible();
});

test("another plan and leaving say what they cost, and can be taken back", async () => {
  await go("/my/membership", "Membership");
  const dialog = page.getByRole("dialog");
  await page.getByRole("button", { name: /^Change plan/ }).click();
  await dialog.getByRole("radio").first().check();
  await expect(dialog.getByText(/^You are on .+ from /)).toBeVisible();
  await works("plan");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: /^End membership/ }).click();
  const end = dialog.getByRole("button", { name: /^End on/ });
  await expect(end).toBeEnabled();
  await works("end");
  await end.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Keep my membership/ })).toBeVisible();

  // Staff see it with the member's name.
  const me = await page.evaluate(async () => {
    const visit = await (await fetch("/v1/demo/member", { method: "POST", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: "{}" })).json() as { access_token: string };
    return await (await fetch("/v1/demo/me", { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } })).json() as { id: string; first_name: string; last_name: string };
  });
  await side("Run the club").click();
  await expect(bar().getByRole("button", { name: /^Viewing as Administrator/ })).toBeVisible();
  await page.goto(`/members/${me.id}/history`);
  await expect(page.getByRole("heading", { level: 1 })).toContainText(me.last_name);
  await expect(page.getByRole("row").filter({ hasText: "Asked for by the member" }).filter({ hasText: `${me.first_name} ${me.last_name}` }).first()).toBeVisible();
  await side("Member").click();
  await expect(page).toHaveURL("/my");
  await go("/my/membership", "Membership");

  await page.getByRole("button", { name: /^Keep my membership/ }).click();
  await works("keep");
  await dialog.getByRole("button", { name: "Keep my membership" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^End membership/ })).toBeVisible();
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
