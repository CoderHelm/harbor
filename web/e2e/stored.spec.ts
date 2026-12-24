import { type BrowserContext, expect, test } from "@playwright/test";
import { base, link } from "./sign-in";

/** All a browser keeps after a page, and every other host the page asked. */
async function left(context: BrowserContext, path: string) {
  const page = await context.newPage(), hosts = new Set<string>();
  page.on("request", (r) => { const { protocol, host } = new URL(r.url()); if (protocol.startsWith("http") && host !== new URL(base).host) hosts.add(host); });
  await page.goto(path);
  await expect(page.locator("main")).toBeVisible();
  await page.waitForLoadState("networkidle");
  const kept = await page.evaluate(async () => ({ local: Object.keys(localStorage), tab: Object.keys(sessionStorage), databases: (await indexedDB.databases()).length, caches: (await caches.keys()).length, workers: (await navigator.serviceWorker.getRegistrations()).length }));
  await page.close();
  return { ...kept, hosts: [...hosts], cookies: (await context.cookies()).map((c) => c.name) };
}
const nothing = { local: [], tab: [], databases: 0, caches: 0, workers: 0, hosts: [], cookies: [] };

// Whoever adds something here has to say why a visitor cannot do without it, or ask them first: docs/spec/19-privacy.md.
for (const [path, tab] of Object.entries({
  "/sign-in": [],
  "/stop": [], "/stop#not-a-code": [],
  // What came with the link, so that a reload and the way back from the payment provider still work. It ends with the tab.
  "/sign": [], "/sign#not-a-code": ["harbor-sign"],
  "/pay": [], "/pay#not-a-code": ["harbor-pay-link"],
})) {
  test(`a visitor of ${path} is given nothing they did not ask for`, async ({ browser }) => {
    const context = await browser.newContext();
    expect(await left(context, path)).toEqual({ ...nothing, tab });
    await context.close();
  });
}

test("signing in keeps one cookie, and nothing comes from elsewhere", async ({ browser }) => {
  const context = await browser.newContext(), page = await context.newPage();
  await page.goto(link());
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page).not.toHaveURL(/sign-in/);
  const now = await left(context, "/members");
  expect(now.hosts).toEqual([]);
  expect(now.cookies).toHaveLength(1);
  const cookie = (await context.cookies())[0]!;
  expect([cookie.httpOnly, cookie.sameSite]).toEqual([true, "Strict"]);
  // The club last chosen, how they like to sign in, and when the page was last used. No more.
  for (const key of now.local) expect(["harbor-club", "harbor-club-last", "harbor-way", "harbor-used", "harbor-theme"]).toContain(key);
  expect([now.databases, now.caches, now.workers]).toEqual([0, 0, 0]);
  await context.close();
});
