import { expect, type Page, type Response } from "@playwright/test";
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

/** What a page reads from the server when it opens, and everything it asked for that was refused. */
async function reads(page: Page, to: string) {
  const gets = new Set<string>(), refused: string[] = [];
  const hear = (r: Response) => {
    const at = new URL(r.url()), path = at.pathname + at.search, method = r.request().method();
    if (!at.pathname.startsWith("/v1/")) return;
    if (method === "GET") gets.add(path);
    if (r.status() === 403) refused.push(`${method} ${path}`);
  };
  page.on("response", hear);
  await page.goto(to);
  await expect(page.getByRole("heading", { level: 1 }), to).toBeVisible();
  await expect(page.locator(".loading"), to).toHaveCount(0);
  await page.waitForLoadState("networkidle");
  page.off("response", hear);
  return { gets, refused };
}

const barred = (page: Page) => page.getByRole("heading", { name: "You cannot see this page" });

/** Somebody who pays for a membership of their own and owes for it, so every page about a member has something to show. */
async function payer(page: Page) {
  const { people } = await (await page.request.get("/v1/people?standing=owes&limit=50")).json() as { people: { id: string }[] };
  for (const { id } of people) {
    const p = await (await page.request.get(`/v1/people/${id}`)).json() as { memberships: { id: string; state: string; payer_id: string }[] };
    const held = p.memberships.find((m) => m.state === "active" && m.payer_id === id);
    if (held) return { id, membership: held.id };
  }
  throw new Error("Nobody owes for a membership of their own");
}

test("the menu shows a role what the server lets it read, and nothing else", async ({ browser, page }) => {
  test.setTimeout(900_000);
  await signIn(page);
  const every = await entries(page), frame = (await reads(page, "/account")).gets, member = await payer(page);
  const asks = new Map<string, string[]>();
  for (const to of every) asks.set(to, [...(await reads(page, to)).gets].filter((path) => !frame.has(path)));

  const known = (await (await page.request.get("/v1/roles")).json()).roles as { id: string; name: string }[];
  for (const role of roles) {
    const email = `${role.toLowerCase().replaceAll(" ", ".")}.${Date.now().toString(36)}@tidewater.example.com`;
    const invited = await page.request.post("/v1/staff", {
      headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() },
      data: { name: role, email, way: "link", roles: [{ role_id: known.find((r) => r.name === role)!.id, clubs: null }] },
    });
    expect(invited.status(), await invited.text()).toBe(201);
    const theirs = await (await browser.newContext({ storageState: { cookies: [], origins: [] }, viewport: { width: 1440, height: 900 } })).newPage();
    await signIn(theirs, email, role);
    const shown = await entries(theirs);
    for (const to of shown) {
      expect.soft((await reads(theirs, to)).refused, `${role}: ${to} is in the menu`).toEqual([]);
      expect.soft(await barred(theirs).count(), `${role}: ${to} is in the menu, and does not open`).toBe(0);
    }
    for (const to of Object.keys(open).filter((to) => !shown.includes(to))) expect.soft((await reads(theirs, to)).refused, `${role}: ${to} by its address`).toEqual([]);

    // One link of each kind on the pages of a member opens, and no page asks for what the role may not see.
    const links = new Map<string, string>();
    for (const view of ["", "/household", "/bookings", "/payments", "/history"]) {
      const to = `/members/${member.id}${view}`;
      expect.soft((await reads(theirs, to)).refused, `${role}: ${to}`).toEqual([]);
      if (await barred(theirs).count()) continue;
      for (const at of await theirs.locator('main a[href^="/"]').evaluateAll((all) => all.map((a) => a.getAttribute("href")!))) links.set(at.replace(/[0-9a-f-]{36}/g, "id"), at);
    }
    for (const to of links.values()) {
      expect.soft((await reads(theirs, to)).refused, `${role}: ${to} is a link on a member`).toEqual([]);
      expect.soft(await barred(theirs).count(), `${role}: ${to} is a link on a member, and does not open`).toBe(0);
    }
    const share = `/billing/share/${member.membership}`, money = ["Club manager", "Front desk", "Member services", "Finance", "Read only"].includes(role);
    expect.soft((await reads(theirs, share)).refused, `${role}: ${share}`).toEqual([]);
    await expect.soft(money ? theirs.getByRole("heading", { level: 1, name: "Who pays" }) : barred(theirs), `${role}: ${share}`).toBeVisible();
    await expect.soft(theirs.getByRole("button", { name: "Add a payer" }), `${role}: ${share}`).toHaveCount(["Club manager", "Member services", "Finance"].includes(role) ? 1 : 0);
    for (const to of every.filter((to) => !shown.includes(to) && !open[to])) {
      const answers = await Promise.all(asks.get(to)!.map(async (path) => (await theirs.request.get(path)).status()));
      expect.soft(answers, `${role}: ${to} is not in the menu, and the server would show it`).toContain(403);
    }
    await theirs.context().close();
  }
});
