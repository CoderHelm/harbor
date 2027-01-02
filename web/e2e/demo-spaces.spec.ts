import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { problems } from "./readable";

/** `harbor serve --demo`, as in demo.spec.ts. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext, page: Page, day = "", room = "";

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL, viewport: { width: 1440, height: 900 } });
  page = await context.newPage();
});
test.afterAll(async () => { await context.close(); });
test.describe.configure({ mode: "serial", timeout: 180_000 });

const side = (name: string) => page.getByRole("region", { name: "About this demo" }).getByRole("button", { name, exact: true });
/** One court or field in the list, and what stands beside the list once it is opened. */
const row = (name: string) => page.getByRole("main").getByRole("link", { name: new RegExp(`^${name}`) });
const panel = () => page.getByRole("complementary", { name: "Court or field" });
const times = () => panel().getByRole("group", { name: /Morning|Afternoon|Evening/ }).getByRole("button");
const ahead = () => page.getByRole("complementary", { name: "Your bookings" }).getByRole("listitem");
const sheet = () => page.getByRole("dialog");
const loaded = async () => { await expect(page.locator(".loading, .m-waits")).toHaveCount(0); await page.waitForLoadState("networkidle"); };
const courts = async () => { await page.goto("/my/classes"); await page.getByRole("group", { name: "What to book" }).getByRole("button", { name: "Courts and fields" }).click(); await expect(page).toHaveURL(/\/my\/spaces/); await loaded(); };

async function works(name: string) {
  await loaded();
  await expect.soft(page.locator(".failed, .problem")).toHaveCount(0);
  for (const [width, height] of [[2560, 1300], [1728, 1000], [1440, 900], [1024, 768], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.screenshot({ path: `shots/courts-${name}-${width}.png` });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

test("a member finds a free court and books it", async () => {
  await page.goto("/");
  await page.getByRole("button", { name: /^Be a member/ }).click();
  await expect(page).toHaveURL("/my");
  await courts();
  await expect(row("Squash Court 1")).toBeVisible();
  // Neither who has the other times nor what a hall is divided into is said.
  await expect(page.getByRole("main")).not.toContainText(/Part of|Booked by|Badminton/);
  await page.getByRole("group", { name: "Day" }).getByRole("button").nth(2).click();
  await loaded();
  await works("day");
  room = "Sports Hall North";
  await row(room).click();
  await loaded();
  await expect(panel()).toContainText("Nothing to pay");
  await panel().getByRole("button", { name: "60 minutes" }).click();
  await times().first().click();
  await expect(panel()).toContainText(/Free to cancel until|too late to cancel/);
  await works("book");
  // On a narrow window the court was a page of its own for a moment, which begins anew.
  await times().first().click();
  await panel().getByRole("button", { name: /^Book / }).click();
  await expect(page.getByText(/^Booked.* to .*\.$/).first()).toBeVisible();
  await expect(panel().getByRole("button", { name: /^Cancel the booking/ })).toHaveCount(1);
  // The choice is closed until somebody asks for it again.
  await expect(times()).toHaveCount(0);
  await works("has-one");
  await panel().getByRole("button", { name: "Book another time" }).click();
  await expect(times().first()).toBeVisible();
  await panel().getByRole("link", { name: "Close" }).click();
  await expect(ahead().filter({ hasText: room })).toHaveCount(1);
  day = await page.evaluate(async () => {
    const send = { "x-harbor-request": "1", "content-type": "application/json" }, visit = await (await fetch("/v1/demo/member", { method: "POST", headers: send, body: "{}" })).json() as { access_token: string };
    const all = await (await fetch("/v1/demo/me/space-bookings", { headers: { "x-harbor-request": "1", authorization: `Bearer ${visit.access_token}` } })).json() as { starts_local: string }[];
    return all[0]!.starts_local.slice(0, 10);
  });
});

test("staff see who booked it, and cancel it with a reason the member reads", async () => {
  await side("Run the club").click();
  await page.goto(`/schedule?view=day&by=room&day=${day}`);
  await loaded();
  const its = page.getByRole("region", { name: room, exact: true }).getByRole("button", { name: /Booked by a member/ }).first();
  await its.scrollIntoViewIfNeeded();
  await works("staff-day");
  await its.click();
  await expect(sheet()).toContainText("Booked by");
  await sheet().getByRole("link").click();
  await page.goto(`${new URL(page.url()).pathname}/bookings`);
  const list = page.getByRole("table", { name: "Coming up" }).getByRole("row").filter({ hasText: "Court or field" }).filter({ hasText: room });
  await expect(list).toContainText("Booked");
  await works("staff-person");
  await list.getByRole("button", { name: /^Cancel / }).click();
  await sheet().getByRole("button", { name: "Cancel booking" }).click();
  await sheet().getByLabel("Reason").fill("The floor is being repaired");
  await works("staff-cancel");
  await sheet().getByRole("button", { name: "Cancel booking" }).click();
  await expect(page.getByText(/^Booking cancelled/).first()).toBeVisible();
  await page.goto("/closures/members");
  await loaded();
  await works("staff-list");

  await side("Member").click();
  await expect(page).toHaveURL("/my");
  await courts();
  await ahead().filter({ hasText: room }).getByRole("button").click();
  await expect(sheet()).toContainText("The floor is being repaired");
  await works("cancelled");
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
  await works("cancel");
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
  await works("settings");
  await sheet().getByRole("checkbox", { name: "Members can book it in their account" }).uncheck();
  await sheet().getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Members can no longer book Squash Court 1.").first()).toBeVisible();
  await side("Member").click();
  await expect(page).toHaveURL("/my");
  await courts();
  await expect(row("Squash Court 1")).toHaveCount(0);
});
