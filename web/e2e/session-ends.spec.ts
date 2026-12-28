import { expect, test } from "@playwright/test";
import { atOneClub, lasts, shown } from "./ended";
import { goTo, link } from "./sign-in";

for (const last of lasts) {
  test(`a session ends, and whoever ${last.name} comes to the sign in and back`, async ({ page, context }) => {
    await page.goto(link());
    await expect(page).not.toHaveURL("/sign-in");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await atOneClub(page);
    await page.goto(last.open);
    await last.ready(page);
    // The server forgets the session, and this page has not heard of it.
    expect((await context.request.delete("/v1/session", { headers: { "x-harbor-request": "1" } })).ok()).toBe(true);
    await shown(page, () => last.act(page), "Sign in");
    await page.goto("about:blank");
    await page.goto(link());
    await expect(page).toHaveURL((url) => url.pathname === last.back);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  });
}

test("a session ends while its last good answer is still on the way, and the page does not believe it", async ({ page, context }) => {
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
