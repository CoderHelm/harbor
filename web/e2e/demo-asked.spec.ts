import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { problems } from "./readable";

/** `harbor serve --demo`. Its club works in Harbor, so what a club that does not would answer is put in place of the demo's answers. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext, page: Page;
const trouble: string[] = [];

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  await page.goto("/");
  await page.getByRole("button", { name: /^Be a member/ }).click();
  await expect(page).toHaveURL("/my");
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial", timeout: 120_000 });

async function works(name: string) {
  await expect(page.locator(".loading, .m-waits, .m-wait")).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const [width, height] of [[1728, 1000], [1440, 900], [390, 844]] as const) {
      await page.setViewportSize({ width, height });
      await page.screenshot({ path: `shots/member-${name}-${width}-${colorScheme}.png` });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      expect.soft((await problems(page)).map((v) => `${width} ${colorScheme}: ${v}`)).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1440, height: 900 });
}

type Request = { id: string; what: string; state: string; class_id: string; name: string; asked_at: string; detail: string } & Record<string, unknown>;
/** What the club has not answered, and how it answers in the end. */
const asked: { open: Request[]; ended: Map<string, Request>; sent: number } = { open: [], ended: new Map(), sent: 0 };
const CHECKING = "We are checking whether this went through. Please do not do it again yet.";

test("a booking the club has not answered yet is in sight on each page, and is no failure", async () => {
  let classes: { id: string; name: string; starts_at: string }[] = [];
  await page.route("**/v1/demo/me/requests", (route) => route.fulfill({ json: asked.open }));
  await page.route("**/v1/demo/me/requests/*", (route) => route.fulfill({ json: asked.ended.get(route.request().url().split("/").pop()!) }));
  await page.route("**/v1/demo/me/bookings", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    const { class_id, person_id } = route.request().postDataJSON() as { class_id: string; person_id: string };
    asked.sent++;
    const booked = classes.find((c) => c.id === class_id)!;
    const made: Request = { id: `0190a000-0000-7000-8000-00000000000${asked.sent}`, url: "", what: "book", state: "checking", person_id, class_id, name: booked.name, starts_at: booked.starts_at, time_zone: "America/New_York", result_id: "0190a000-0000-7000-8000-0000000000ff", asked_at: new Date().toISOString(), detail: CHECKING, booking: null };
    asked.open.push(made);
    return route.fulfill({ status: 202, json: made });
  });
  // A day at a time, as on a phone.
  await page.setViewportSize({ width: 390, height: 844 });
  const answer = page.waitForResponse((r) => r.url().includes("/v1/demo/me/classes?"));
  await page.goto("/my/classes");
  ({ classes } = await (await answer).json() as { classes: typeof classes });
  // The first day on which something can be booked by the member alone.
  const book = page.locator(".m-main a.m-row").filter({ has: page.getByText("Book", { exact: true }) }).first();
  for (const day of await page.getByRole("group", { name: "Day" }).locator("button[aria-pressed]").all()) { await day.click(); if (await book.isVisible()) break; }
  await book.click();
  const one = page.locator(".m-class"), name = (await one.getByRole("heading", { level: 1 }).innerText()).trim();
  await one.locator(".m-foot").getByRole("button", { name: /^Book/ }).click();
  await expect(one.getByRole("status")).toContainText("Being checked by the club");
  // It can't be asked for twice, and nothing says that it went wrong.
  await expect(one.getByText("Checking", { exact: true })).toBeVisible();
  await expect(page.locator(".failed")).toHaveCount(0);
  await works("asked-class");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Back" }).click();
  await expect(page.locator("a.m-row").filter({ hasText: name }).getByText("Checking").first()).toBeVisible();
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
  const bookings = page.waitForResponse((r) => r.url().includes("/v1/demo/me/bookings?"));
  await page.goto("/my");
  const all = (await (await bookings).json() as { bookings: (Record<string, string> & { cancelled_by_club: boolean })[] }).bookings;
  const first = all.find((b) => b.state === "booked" && !b.cancelled_by_club && Date.parse(b.ends_at!) > Date.now())!;
  asked.open.push({ id: "0190a000-0000-7000-8000-0000000000bb", url: "", what: "cancel_booking", state: "checking", person_id: first.person_id, class_id: first.class_id!, name: first.name!, starts_at: first.starts_at, time_zone: first.time_zone, result_id: first.id, asked_at: new Date(Date.now() - 180_000).toISOString(), detail: CHECKING, booking: null });
  const next = page.getByRole("region", { name: "Next" });
  await page.goto("/my");
  await expect(next).toContainText("Checking your cancellation");
  await expect(page.getByText("Please see the front desk before you come.")).toBeVisible();
  await works("asked-leaving");
  // It can't be asked for twice.
  await page.goto("/my/bookings");
  await page.locator("button.m-row").filter({ hasText: "Checking your cancellation" }).first().click();
  // Where several of the family go, the line leads to the class, which has each of them.
  if (all.filter((b) => b.class_id === first.class_id && b.state === "booked").length > 1) await page.getByRole("button", { name: /^Change the booking of/ }).first().click();
  const sheet = page.getByRole("dialog");
  await expect(sheet).toContainText("The club is checking your cancellation.");
  await expect(sheet.getByRole("button", { name: "Cancel booking" })).toHaveCount(0);
  await works("asked-leaving-sheet");
  await sheet.getByRole("button", { name: "Close" }).click();
  await page.goto("/my");
  await expect(next).toContainText("Checking your cancellation");
  const [was] = asked.open.splice(0);
  asked.ended.set(was!.id, { ...was!, state: "refused", detail: "It is too late to change this online. Please ask the club." });
  await expect(page.getByRole("heading", { name: "Not cancelled" })).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("alert").getByText("Your booking still stands.")).toBeVisible();
  await expect(next).not.toContainText("Checking your cancellation");
});

test("nothing else can be changed while the end of a membership is being checked", async () => {
  const memberships = page.waitForResponse((r) => r.url().endsWith("/v1/demo/me/memberships"));
  await page.goto("/my/membership");
  const its = (await (await memberships).json() as Record<string, string>[]).find((m) => m.pays && m.state !== "ended")!;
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
