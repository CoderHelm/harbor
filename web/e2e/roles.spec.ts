import { expect, type Page } from "@playwright/test";
import { signIn, test } from "./sign-in";

const roles = ["Club manager", "Front desk", "Member services", "Finance", "Schedule manager", "Coach", "Content editor", "Content approver", "Read only"];
/** Pages somebody does not find in the menu although all they read is open to them, and why. */
const open: Record<string, string> = {
  "/": "It is about how the clubs stand. Whoever looks after members opens Harbor with them, and what it says about money is left out by the server.",
  "/weekly": "Everything on it is for changing the usual week. What comes of it is in the calendar.",
  "/schedule-setup": "Everything on it is for changing how classes are booked.",
};

/** Every address in the menu, with the settings. */
async function entries(page: Page) {
  const menu = page.getByRole("navigation", { name: "Menu" }), all: string[] = [];
  const read = async () => {
    await expect(menu.getByRole("link").first()).toBeVisible();
    const closed = menu.getByRole("button", { expanded: false });
    for (let n = 0; n < 12 && (await closed.count()); n++) await closed.first().click();
    all.push(...(await menu.getByRole("link").evaluateAll((links) => links.map((a) => new URL((a as HTMLAnchorElement).href).pathname))));
  };
  await page.goto("/account");
  await read();
  if (all.includes("/settings")) { await page.goto("/settings"); await expect(menu.getByRole("searchbox", { name: "Find a setting" })).toBeVisible(); await read(); }
  return [...new Set(all)].filter((to) => to !== "/settings");
}

/** What a page asks the server for when it opens, and how it was answered. */
async function reads(page: Page, to: string) {
  const heard = new Map<string, number>();
  const hear = (r: { status: () => number; url: () => string; request: () => { method: () => string } }) => {
    const at = new URL(r.url());
    if (at.pathname.startsWith("/v1/") && r.request().method() === "GET") heard.set(at.pathname + at.search, r.status());
  };
  page.on("response", hear);
  await page.goto(to);
  await expect(page.getByRole("heading", { level: 1 }), to).toBeVisible();
  await expect(page.locator(".loading"), to).toHaveCount(0);
  await page.waitForLoadState("networkidle");
  page.off("response", hear);
  return heard;
}

test("the menu shows a role what the server lets it read, and nothing else", async ({ browser, page }) => {
  test.setTimeout(900_000);
  await signIn(page);
  const every = await entries(page), frame = await reads(page, "/account");
  const asks = new Map<string, string[]>();
  for (const to of every) asks.set(to, [...(await reads(page, to)).keys()].filter((path) => !frame.has(path)));

  const known = (await (await page.request.get("/v1/roles")).json()).roles as { id: string; name: string }[];
  for (const role of roles) {
    const email = `${role.toLowerCase().replaceAll(" ", ".")}.${Date.now().toString(36)}@tidewater.example.com`;
    const invited = await page.request.post("/v1/staff", {
      headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() },
      data: { name: role, email, way: "password", roles: [{ role_id: known.find((r) => r.name === role)!.id, clubs: null }] },
    });
    expect(invited.status(), await invited.text()).toBe(201);
    const theirs = await (await browser.newContext({ storageState: { cookies: [], origins: [] }, viewport: { width: 1440, height: 900 } })).newPage();
    await signIn(theirs, email, role);
    const shown = await entries(theirs);
    for (const to of shown) {
      const refused = [...(await reads(theirs, to))].filter(([, status]) => status === 403).map(([path]) => path);
      expect.soft(refused, `${role}: ${to} is in the menu`).toEqual([]);
    }
    for (const to of every.filter((to) => !shown.includes(to) && !open[to])) {
      const answers = await Promise.all(asks.get(to)!.map(async (path) => (await theirs.request.get(path)).status()));
      expect.soft(answers, `${role}: ${to} is not in the menu, and the server would show it`).toContain(403);
    }
    await theirs.context().close();
  }
});
