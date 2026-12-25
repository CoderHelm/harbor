import { expect, type Page, test } from "@playwright/test";
import { world } from "./open";
import { answer, staff } from "./world";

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

test("the sign in page opens while the server is still the one of before", async ({ page }) => {
  await page.route("**/v1/**", (route) => route.fulfill({ status: 401, json: {} }));
  await before(page, "**/v1/session/options", () => options);
  await page.goto("/sign-in");
  await expect(page.getByRole("button", { name: "Continue with Microsoft" })).toBeVisible();
});
