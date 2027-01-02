import { expect, type Page, test } from "@playwright/test";
import { openClub, setup, timetable } from "../full-club";
import { world } from "./open";
import { answer, person, staff } from "./world";

/** During an update a new page can still meet the server of before, which leaves out what is new. */
const before = async (page: Page, path: string, json: (address: string) => unknown) => page.route(path, (route) => route.fulfill({ json: json(route.request().url()) }));
const options = { links: false, ways: [{ id: "microsoft", kind: "microsoft", name: "Microsoft" }, { id: "password", kind: "password", name: "Email and password" }] };

test("the staff list, a person and the ways to sign in open while the server is still the one of before", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await world(page, { role: "administrator" });
  await before(page, "**/v1/session/options", () => options);
  await before(page, "**/v1/staff/page?*", (address) => {
    const said = answer("GET", address, null, "administrator").body as { rows: typeof staff };
    return { ...said, rows: said.rows.map(({ ways: _, ...s }) => ({ ...s, roles: (s.roles as { waits: boolean }[]).map(({ waits: _, ...r }) => r) })) };
  });
  // Two servers can answer at the same time. What only one of them knows is not said of anybody.
  const roles = ["Front desk", "Coach"].map((name, n) => ({ id: ["role-desk", "role-coach"][n], name, about: "", permissions: ["desk.use"], needs_directory: n === 0 ? true : undefined, everything: false, people: 2, groups: 0, offered: [], offered_away: [], version: 1 }));
  await before(page, "**/v1/roles", () => ({ permissions: ["desk.use"], roles }));
  await before(page, "**/v1/staff", () => [{ id: "staff-1", name: "Mira Lund", email: "mira@example.com", state: "active", roles: [{ role_id: "role-desk", club_ids: null }], group_roles: [], ways: [{ name: "Microsoft", provider_id: "microsoft", email: "mira@example.com" }], added_at: "2026-01-04T10:00:00Z", open_sessions: 1, version: 1 }]);
  await page.route(/\/v1\/staff\/staff-1$/, (route) => route.fulfill({ status: 405, body: "" }));
  await before(page, "**/v1/sign-in/providers", () => []);
  await before(page, "**/v1/sign-in/settings", () => ({ idle_minutes: 60, session_hours: 12, version: 1 }));

  await page.goto("/settings/staff");
  const first = page.locator('[aria-rowindex="2"]');
  await expect(first.locator(".lead a")).toBeVisible();
  // The role stays in sight, and nobody is said to have never signed in.
  await expect(first).toContainText((staff[0]!.roles as { name: string }[])[0]!.name);
  await expect(first).not.toContainText("Not yet");
  await first.locator(".lead a").click();
  await expect(page.getByText("Not known")).toBeVisible();

  for (const [path, title] of [["/settings/staff/staff-1", "Mira Lund"], ["/settings/roles", "Roles"], ["/settings/roles/role-desk", "Front desk"], ["/settings/sign-in", "Sign in"]] as const) {
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1, name: title }), path).toBeVisible();
    await expect(page.locator(".loading"), path).toHaveCount(0);
    await expect(page.getByText("has not signed in with it"), path).toHaveCount(0);
  }
  expect(errors).toEqual([]);
});

/** What the server of before says to the address of a list it does not have: some it takes for an id, others it does not know. */
const lists = [
  ["/companies", "companies", 400, "Invalid URL: Cannot parse `id`"], ["/invoices", "invoices", 400, "Invalid URL: Cannot parse `id`"],
  ["/settings/clubs", "clubs", 404, { type: "not_found", status: 404, detail: "There is no page with that id." }], ["/billing", "billing/clubs", 404, { type: "not_found", status: 404, detail: "There is no page with that id." }],
] as const;
for (const [path, name, status, says] of lists) test(`the list ${name} opens by itself once the new server answers`, async ({ page }) => {
  await world(page, { role: "administrator" });
  let asked = 0;
  await page.route((url) => url.pathname === `/v1/${name}/page`, (route) => (asked++ < 2 ? route.fulfill({ status, ...(typeof says === "string" ? { body: says } : { json: says }) }) : route.fallback()));
  await page.goto(path);
  await expect.poll(() => asked).toBe(1);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.locator('[aria-rowindex="2"]').first()).toBeVisible({ timeout: 20_000 });
  expect(asked).toBeGreaterThan(2);
});

test("the overview opens while the server does not say how people are found", async ({ page }) => {
  await world(page, { role: "administrator" });
  await before(page, "**/v1/overview*", (address) => {
    const said = answer("GET", address, null, "administrator").body as { attention: { filter: string; filters: string[]; list: string }[] };
    return { ...said, attention: said.attention.map(({ filter: _, filters: _f, list: _l, ...a }) => a) };
  });
  await page.goto("/");
  const needs = page.getByRole("list", { name: "Needs attention" });
  await expect(needs.getByRole("listitem").first()).toBeVisible();
  await expect(needs.locator('a[href^="/members"]')).toHaveCount(0);
});

test("the sign in page opens while the server is still the one of before", async ({ page }) => {
  await page.route("**/v1/**", (route) => route.fulfill({ status: 401, json: {} }));
  await before(page, "**/v1/session/options", () => options);
  await page.goto("/sign-in");
  await expect(page.getByRole("button", { name: "Continue with Microsoft" })).toBeVisible();
});

test("the calendar and the rooms open while the server does not say how rooms are divided", async ({ page }) => {
  const errors: string[] = [], old = <T extends object>(spaces: T[]) => spaces.map((s) => Object.fromEntries(Object.entries(s).filter(([name]) => !["cells", "touches", "floor_id", "rows", "across", "setup_minutes", "clearing_minutes"].includes(name))));
  page.on("pageerror", (e) => errors.push(e.message));
  await page.setViewportSize({ width: 1440, height: 900 });
  await openClub(page);
  await before(page, "**/v1/schedule/setup*", () => ({ ...setup, spaces: old(setup.spaces) }));
  await page.route((url) => url.pathname === "/v1/schedule", (route) => {
    const q = new URL(route.request().url()).searchParams, said = timetable(q.get("from")!, q.get("to")!);
    return route.fulfill({ json: { ...said, sessions: said.sessions.map(({ setup_minutes: _, ...s }) => s), holds: said.holds.map(({ setup_minutes: _, turnover_minutes: _t, ...h }) => h) } });
  });
  for (const query of ["view=day&by=room", "view=day&by=time&q=Ride", "view=day&by=coach", "view=week&by=room", "view=week&by=time&q=Ride", "view=list"]) {
    await page.goto(`/schedule?${query}`);
    await expect(page.locator("[data-id], [data-row]").first(), query).toBeVisible();
  }
  await page.goto("/schedule?view=month");
  await expect(page.getByRole("heading", { level: 1, name: "January 2027" })).toBeVisible();
  // A room that is taken still says so.
  await page.setViewportSize({ width: 1728, height: 1050 });
  await page.goto("/schedule?view=day");
  const one = page.locator(".cal-block").and(page.getByRole("button", { description: /^Ride 45, 5:00/ }));
  await one.evaluate((e) => e.scrollIntoView({ block: "center" }));
  const at = (await one.boundingBox())!;
  await page.mouse.move(at.x + at.width / 2, at.y + 12);
  await page.mouse.down();
  await page.mouse.move(at.x + at.width / 2 + 132, at.y + 12, { steps: 4 });
  await page.mouse.move(at.x + at.width / 2 + 264, at.y + 12, { steps: 4 });
  await expect(page.locator(".cal-ghost.wrong")).toContainText("Ride Studio 3 is taken by Endurance Ride");
  await page.mouse.up();
  // A room says nothing about parts.
  await page.goto("/schedule-setup/rooms");
  await page.getByRole("link", { name: setup.spaces[0]!.name, exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByRole("button", { name: "Divide it into parts" })).toHaveCount(0);

  // What is closed is listed as before, and closing says that the server is not there yet.
  await page.route("**/v1/schedule/closures*", (route) => route.fulfill({ status: 404, json: { type: "not_found", status: 404, detail: "There is no page with that id." } }));
  await page.clock.setFixedTime(new Date("2027-01-13T10:20:00-05:00"));
  await page.goto("/closures");
  await expect(page.getByRole("row").filter({ hasText: "New floor" })).toContainText("Turf");
  await page.getByRole("button", { name: "Close a room" }).first().click();
  await page.getByRole("dialog").getByRole("button", { name: /^Choose all/ }).click();
  await expect(page.getByRole("dialog")).toContainText("Harbor is being updated. Try again in a few minutes.");

  await page.unrouteAll();
  await world(page);
  await before(page, "**/v1/schedule/setup*", (address) => { const said = answer("GET", address, null, "regional-manager").body as typeof setup; return { ...said, spaces: old(said.spaces) }; });
  for (const path of ["/schedule", "/weekly", "/rooms"]) {
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1 }).first(), path).toBeVisible();
    await expect(page.getByText("This page could not be shown"), path).toHaveCount(0);
    await expect(page.locator(".loading"), path).toHaveCount(0);
  }
  expect(errors).toEqual([]);
});

test("the bookings of a member open while the server says nothing about courts and fields", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await world(page, { role: "administrator" });
  await before(page, "**/v1/people/*/bookings", (address) => { const { spaces: _, ...said } = answer("GET", address, null, "administrator").body as Record<string, unknown>; return said; });
  const somebody = Array.from({ length: 200 }, (_, n) => person(n + 100)).find((p) => p.age > 30 && p.status === "active")!;
  await page.goto(`/members/${somebody.id}`);
  await expect(page.locator(".section", { has: page.getByRole("heading", { name: "Next bookings" }) }).locator("tbody tr")).toHaveCount(3);
  await page.getByRole("link", { name: "All bookings" }).click();
  await expect(page.getByRole("table", { name: "Coming up" }).locator("tbody tr")).toHaveCount(4);
  expect(errors).toEqual([]);
});
