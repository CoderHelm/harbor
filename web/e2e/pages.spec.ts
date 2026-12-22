import AxeBuilder from "@axe-core/playwright";
import { expect, test as plain } from "@playwright/test";
import { link } from "./sign-in";

/** Each worker signs in once and keeps the session for its tests. */
const test = plain.extend<object, { session: Awaited<ReturnType<import("@playwright/test").BrowserContext["storageState"]>> }>({
  session: [async ({ browser }, use) => {
    const page = await browser.newPage();
    await page.goto(link());
    await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
    await use(await page.context().storageState());
    await page.close();
  }, { scope: "worker" }],
  storageState: ({ session }, use) => use(session),
});
test.describe.configure({ mode: "parallel" });

type Row = { id: string };
type Get = (path: string) => Promise<unknown>;
const record = (kind: string, page: string, view = "") => async (get: Get) => `${page}/${kind}/${((await get(`/v1/content?kind=${kind}&limit=1`)) as { items: Row[] }).items[0]!.id}${view}`;
const places: Record<string, string | ((get: Get) => Promise<string>)> = {
  today: "/", members: "/members", "move data": "/move", activity: "/activity", updates: "/updates", "a wrong address": "/nowhere",
  "a member who owes": async (get) => `/members/${((await get("/v1/people?standing=owes&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "a frozen member": async (get) => `/members/${((await get("/v1/people?standing=frozen&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "the history of a member": async (get) => `/members/${((await get("/v1/people?limit=1")) as { people: Row[] }).people[0]!.id}/history`,
  plans: "/plans", prices: "/prices", "price rules": "/prices/offer", rules: "/rules", paperwork: "/paperwork", website: "/website", images: "/images",
  "waiting for review": "/changes", releases: "/changes/releases", calendar: "/changes/calendar",
  "a release": async (get) => `/changes/releases/${((await get("/v1/content/releases")) as Row[])[0]!.id}`,
  "a plan": record("plan", "/plans"), "a price rule": record("offer", "/prices"), "a freeze rule": record("freeze_policy", "/rules"), "a document": record("document", "/paperwork"), "a form": record("form", "/paperwork"),
  "a message": record("message", "/paperwork"), "a page": record("page", "/website"), "a club": record("club_details", "/website"), "the versions of a plan": record("plan", "/plans", "/history"), "a change to look at": record("freeze_policy", "/rules", "/changes"),
  "an import": async (get) => `/move/${((await get("/v1/imports")) as Row[]).at(-1)!.id}`,
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, place] of Object.entries(places)) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      const path = typeof place === "string" ? place : await place(async (p) => (await page.request.get(p)).json());
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading")).toHaveCount(0);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        if (width === 1024) continue;
        const { violations } = await new AxeBuilder({ page }).analyze();
        expect(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      }
    });
  }
}
