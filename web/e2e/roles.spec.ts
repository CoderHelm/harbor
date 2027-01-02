import { expect, type Page, type Response } from "@playwright/test";
import { claim } from "./own";
import { signIn, test } from "./sign-in";

const roles = ["Club manager", "Front desk", "Member services", "Finance", "Schedule manager", "Coach", "Content editor", "Content approver", "Read only"];
/** Pages somebody does not find in the menu although all they read is open to them, and why. */
const open: Record<string, string> = {
  "/": "It is about how the clubs stand, and who looks after members starts with them instead. Without billing.read the server leaves out what the memberships of a club are worth, which clubs nobody charges, and how many people owe or have no way to pay.",
  "/programs": "Whoever plans classes looks after them, and everybody else books from the calendar. Nothing is left out: the only amounts are the prices of a place, which members are told too.",
  "/coaches": "Whoever plans classes looks after them. For everybody else the server leaves out what a coach is paid.",
  "/rooms": "Whoever plans classes looks after them, and everybody else sees the room of a class in the calendar. Nothing is left out: it has no money in it.",
  "/images": "Whoever writes plans adds pictures there. Everybody else who reads plans sees the pictures with them. Nothing is left out: it has no money in it.",
  "/settings/clubs": "It lists the names of the clubs, which everybody who works at one reads for the choice at the top. The page is for adding clubs, and that is refused. Nothing is left out: a club has a name, a time zone and a currency there, and nothing about its billing.",
  "/weekly": "Everything on it is for changing the usual week. What comes of it is in the calendar. Nothing is left out: it has no money in it.",
  "/schedule-setup": "Everything on it is for changing how classes are booked. Nothing is left out: the only amounts are the fees for cancelling late and not coming, which members are told too.",
};

/** The whole menu of the front desk. */
const desk = ["/desk", "/entries", "/sales", "/stock", "/schedule", "/members", "/documents"];
/** Roles that see no money of a whole club. */
const without = ["Front desk", "Member services", "Schedule manager", "Coach"];

/** What a place in a program costs, and not what was paid for it. */
const placePrice = /(^|\.)offerings\.\d+\.price\.amount_minor$/;

/** Every amount in an answer but the fee of a booking and the price of a place, by where it stands. */
function amounts(value: unknown, at = ""): string[] {
  if (!value || typeof value !== "object") return [];
  return Object.entries(value).flatMap(([key, its]) => {
    if (!key.endsWith("_minor") || its === null) return amounts(its, `${at}${key}.`);
    return key === "fee_minor" || placePrice.test(at + key) ? [] : [`${at}${key}: ${JSON.stringify(its)}`];
  });
}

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
async function reads(page: Page, to: string): Promise<{ gets: Set<string>; refused: string[] }> {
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

/** The same, once with all clubs chosen at the top and once with one, since many pages ask for more about one club. */
async function readsBoth(page: Page, to: string, club: string) {
  const all = await reads(page, to);
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  const one = await reads(page, to);
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
  return { gets: new Set([...all.gets, ...one.gets]), refused: [...all.refused, ...one.refused] };
}

const change = (data: object) => ({ headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data });
const barred = (page: Page) => page.getByRole("heading", { name: "You cannot see this page" });

/** Somebody who pays for a membership of their own and owes for it, so every page about a member has something to show. */
async function payer(page: Page) {
  const { people } = await (await page.request.get("/v1/people?standing=owes&limit=50")).json() as { people: { id: string }[] };
  for (const { id } of people) {
    const p = await (await page.request.get(`/v1/people/${id}`)).json() as { memberships: { id: string; state: string; payer_id: string }[] };
    const held = p.memberships.find((m) => m.state === "active" && m.payer_id === id);
    if (held && claim(id)) return { id, membership: held.id };
  }
  throw new Error("Nobody owes for a membership of their own");
}

// Signing in ends the session a browser had. This one starts without the one that the other files share.
test.use({ storageState: { cookies: [], origins: [] } });

test("the menu shows a role what the server lets it read, and nothing else", async ({ browser, page }) => {
  test.setTimeout(900_000);
  await signIn(page);
  const club = (await (await page.request.get("/v1/clubs")).json())[0].id as string;
  const every = await entries(page), frame = (await reads(page, "/account")).gets, member = await payer(page);
  const asks = new Map<string, string[]>();
  for (const to of every) asks.set(to, [...(await readsBoth(page, to, club)).gets].filter((path) => !frame.has(path)));

  const known = (await (await page.request.get("/v1/roles")).json()).roles as { id: string; name: string }[];
  for (const role of roles) {
    const email = `${role.toLowerCase().replaceAll(" ", ".")}.${Date.now().toString(36)}@tidewater.example.com`;
    const invited = await page.request.post("/v1/staff", change({ name: role, email, way: "link", roles: [{ role_id: known.find((r) => r.name === role)!.id, clubs: null }] }));
    expect(invited.status(), await invited.text()).toBe(201);
    if (role === "Coach") {
      const linked = await page.request.post("/v1/instructors", change({ name: "Theo Marsh", club_ids: [club], staff_email: email }));
      expect(linked.status(), await linked.text()).toBe(201);
    }
    const theirs = await (await browser.newContext({ storageState: { cookies: [], origins: [] }, viewport: { width: 1440, height: 900 } })).newPage();
    await signIn(theirs, email, role);
    const shown = await entries(theirs);
    const mine = await theirs.getByRole("button", { name: /^Account of/ }).boundingBox();
    expect.soft(mine!.x, `${role}: the account stands at the right`).toBeGreaterThan(1300);
    if (role === "Front desk") expect.soft(shown, role).toEqual(desk);
    expect.soft(shown, `${role}: moves data in or takes all of it out`).not.toContain("/move");
    for (const to of shown) {
      expect.soft((await readsBoth(theirs, to, club)).refused, `${role}: ${to} is in the menu`).toEqual([]);
      expect.soft(await barred(theirs).count(), `${role}: ${to} is in the menu, and does not open`).toBe(0);
    }
    for (const to of Object.keys(open).filter((to) => !shown.includes(to))) expect.soft((await reads(theirs, to)).refused, `${role}: ${to} by its address`).toEqual([]);

    if (without.includes(role)) for (const path of new Set(["/v1/clubs", ...Object.keys(open).flatMap((to) => asks.get(to) ?? [])])) {
      const answer = await theirs.request.get(path);
      if (answer.ok()) expect.soft(amounts(await answer.json()), `${role}: ${path}`).toEqual([]);
    }
    if (without.includes(role) && shown.includes("/members")) {
      const rows = await theirs.request.get("/v1/people/page?limit=200");
      expect.soft(amounts(await rows.json()), `${role}: the list of members`).toEqual([]);
      expect.soft((await theirs.request.get("/v1/people/page?sort=-owes")).status(), `${role}: members by what they owe`).toBe(403);
      const refused: string[] = [], hear = (r: Response) => { if (r.status() === 403) refused.push(r.url()); };
      theirs.on("response", hear);
      await theirs.goto("/members");
      await theirs.getByRole("grid", { name: "Members" }).locator(".row .lead a").first().click();
      await expect.soft(theirs.getByRole("link", { name: "Open the full page" }), `${role}: a member beside the list`).toBeVisible();
      await theirs.waitForLoadState("networkidle");
      await expect.soft(theirs.getByRole("link", { name: "Owing", exact: true }), role).toHaveCount(0);
      expect.soft(refused, `${role}: a member beside the list`).toEqual([]);
      theirs.off("response", hear);
    }
    if (shown.includes("/members")) {
      await theirs.goto("/members");
      await expect(theirs.getByRole("grid", { name: "Members" }).locator(".row .lead a").first()).toBeVisible();
      await theirs.getByRole("button", { name: "More", exact: true }).click();
      await expect(theirs.getByRole("menuitem", { name: "Print these rows" })).toBeVisible();
      await expect.soft(theirs.getByRole("menuitem", { name: "Export these rows" }), `${role}: exports the list of members`).toHaveCount(role === "Club manager" ? 1 : 0);
    }
    if (role.startsWith("Content")) for (const to of ["/plans", "/prices"]) {
      await theirs.goto(to);
      await expect.soft(theirs.getByRole("grid").getByText(/\$[\d,.]+ a month/).first(), `${role}: ${to}`).toBeVisible();
    }
    for (const to of ["/settings/clubs", "/settings/clubs/new"]) {
      await reads(theirs, to);
      await expect.soft(barred(theirs), `${role}: ${to}`).toBeVisible();
    }
    const added = await theirs.request.post("/v1/clubs", change({ name: "Tidewater East", time_zone: "America/New_York", currency: "USD", country: "US" }));
    expect.soft(added.status(), `${role} adds a club`).toBe(403);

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
