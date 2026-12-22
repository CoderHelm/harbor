import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test as plain } from "@playwright/test";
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
const places: Record<string, string | ((get: (path: string) => Promise<unknown>) => Promise<string>)> = {
  today: "/", members: "/members", plans: "/plans", "move data": "/move", activity: "/activity", updates: "/updates", "a wrong address": "/nowhere",
  "a member who owes": async (get) => `/members/${((await get("/v1/people?standing=owes&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "a frozen member": async (get) => `/members/${((await get("/v1/people?standing=frozen&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "the history of a member": async (get) => `/members/${((await get("/v1/people?limit=1")) as { people: Row[] }).people[0]!.id}/history`,
  "signing in": "/sign-in",
  users: "/settings/staff", "inviting someone": "/settings/staff/invite", roles: "/settings/roles", "adding a role": "/settings/roles/new", "sign-in": "/settings/sign-in",
  "connecting microsoft": "/settings/sign-in/new/microsoft", "api keys": "/settings/keys", "adding a key": "/settings/keys/new", "your account": "/account",
  "a user": async (get) => `/settings/staff/${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "a role": async (get) => `/settings/roles/${((await get("/v1/roles")) as { roles: Row[] }).roles[2]!.id}`,
  "what someone can do": async (get) => `/settings/roles/check?person=${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "an import": async (get) => `/move/${((await get("/v1/imports")) as Row[]).at(-1)!.id}`,
};

/** What opens on top of a page. */
const opened: Record<string, [on: string, open: (page: Page) => Promise<void>]> = {
  "adding a member": ["/members", (page) => page.getByRole("button", { name: "Add a member" }).click()],
  "choosing a day": ["/members", async (page) => {
    await page.getByRole("button", { name: "Add a member" }).click();
    await page.locator(".date-field .icon-button").click();
    await expect(page.locator(".calendar")).toBeVisible();
  }],
  "choosing a club": ["/members", async (page) => {
    await page.getByRole("button", { name: /^Club: / }).click();
    await expect(page.getByRole("listbox", { name: "Club" })).toBeVisible();
  }],
  searching: ["/members", async (page) => {
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await page.keyboard.type("Almeida");
    await expect(page.getByRole("option").first()).toContainText("Almeida");
  }],
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, place] of [...Object.entries(places), ...Object.entries(opened).map(([name, [on]]) => [name, on] as const)]) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      const path = typeof place === "string" ? place : await place(async (p) => (await page.request.get(p)).json());
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading")).toHaveCount(0);
      await opened[name]?.[1](page);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
        // Soft, so every width is looked at. The test still fails.
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        if (width === 1024) continue;
        const { violations } = await new AxeBuilder({ page }).analyze();
        expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      }
    });
  }
}
