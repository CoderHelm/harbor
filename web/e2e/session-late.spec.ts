import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { atOneClub, follows, lasts, shown } from "./ended";
import { goTo, link } from "./sign-in";

/** One list, or who waits at the desk, is slow: the server hears of it only after the session was deleted, or after three seconds when nobody deletes it before. */
async function slow(page: Page, context: BrowserContext) {
  const which = /\/v1\/([a-z-]+\/page|desk\/floor)(\?|$)/;
  let gone = () => {};
  const deleted = new Promise<void>((go) => { gone = go; }), send = context.request.delete.bind(context.request);
  const heard = page.waitForResponse((r) => which.test(r.url()), { timeout: 20_000 }).then((r) => { console.log(`the slow answer was ${r.status()}`); });
  // The refusal has arrived before anybody goes on.
  context.request.delete = async (...asked: Parameters<typeof send>) => { const answer = await send(...asked); gone(); await heard; await page.waitForTimeout(300); return answer; };
  // The route stays. With the last one gone the browser would also let go of the answer that the test itself keeps back.
  let first = true;
  await page.route(which, async (route) => { if (first) { first = false; await Promise.race([deleted, new Promise((go) => setTimeout(go, 3000))]); } await route.continue(); });
}

for (const last of lasts) {
  test(`old order: a session ends, and whoever ${last.name} comes to the sign in and back`, async ({ page, context }) => {
    await page.goto(link());
    await expect(page).not.toHaveURL("/sign-in");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await atOneClub(page);
    await slow(page, context);
    await page.goto(last.open);
    await last.ready(page);
    // The server forgets the session, and this page has not heard of it.
    expect((await context.request.delete("/v1/session", { headers: { "x-harbor-request": "1" } })).ok()).toBe(true);
    expect(new URL(page.url()).pathname).toBe(last.open);
    await shown(page, () => last.act(page), "Sign in");
    await page.goto("about:blank");
    await page.goto(link());
    await expect(page).toHaveURL((url) => url.pathname === last.back);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  });
}

test("old order: a session ends while its last good answer is still on the way, and the page does not believe it", async ({ page, context }) => {
  await page.goto(link());
  await expect(page).not.toHaveURL("/sign-in");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  let arrives = () => {};
  const late = new Promise<void>((go) => { arrives = go; }), answered = new Promise<void>((done) => {
    void page.route("**/v1/session", async (route) => {
      const response = await route.fetch();
      done();
      await late;
      await route.fulfill({ response });
    }, { times: 1 });
  });
  await slow(page, context);
  await page.goto("/members");
  await answered;
  await expect(page.getByRole("heading", { level: 1, name: "Members" })).toBeVisible();
  expect((await context.request.delete("/v1/session", { headers: { "x-harbor-request": "1" } })).ok()).toBe(true);
  await shown(page, async () => {
    const refused = page.waitForResponse((r) => r.status() === 401);
    await goTo(page, "Members", "Companies");
    await refused;
    arrives();
  }, "Sign in");
});

for (const last of lasts) {
  test(`new order: a session ends, and whoever ${last.name} comes to the sign in and back`, async ({ page, context }) => {
    const answered = follows(page);
    await page.goto(link());
    await expect(page).not.toHaveURL("/sign-in");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await atOneClub(page);
    await slow(page, context);
    await page.goto(last.open);
    await last.ready(page);
    await answered();
    // The server forgets the session, and this page has not heard of it.
    expect((await context.request.delete("/v1/session", { headers: { "x-harbor-request": "1" } })).ok()).toBe(true);
    expect(new URL(page.url()).pathname).toBe(last.open);
    await shown(page, () => last.act(page), "Sign in");
    await page.goto("about:blank");
    await page.goto(link());
    await expect(page).toHaveURL((url) => url.pathname === last.back);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  });
}

test("new order: a session ends while its last good answer is still on the way, and the page does not believe it", async ({ page, context }) => {
  const others = follows(page);
  await page.goto(link());
  await expect(page).not.toHaveURL("/sign-in");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  let arrives = () => {};
  const late = new Promise<void>((go) => { arrives = go; }), answered = new Promise<void>((done) => {
    void page.route("**/v1/session", async (route) => {
      const response = await route.fetch();
      done();
      await late;
      await route.fulfill({ response });
    }, { times: 1 });
  });
  await slow(page, context);
  await page.goto("/members");
  await answered;
  await expect(page.getByRole("heading", { level: 1, name: "Members" })).toBeVisible();
  await others("/v1/session");
  expect((await context.request.delete("/v1/session", { headers: { "x-harbor-request": "1" } })).ok()).toBe(true);
  await shown(page, async () => {
    const refused = page.waitForResponse((r) => r.status() === 401);
    await goTo(page, "Members", "Companies");
    await refused;
    arrives();
  }, "Sign in");
});
