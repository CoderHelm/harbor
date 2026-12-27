import { expect, test } from "@playwright/test";
import { atOneClub, lasts, shown } from "./ended";
import { link } from "./sign-in";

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
