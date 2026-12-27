import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { world } from "./open";
import { answer, NOW, person } from "./world";

const id = "0190a000-0000-7000-8000-000000000001", at = `${NOW}T15:00:00Z`;
const told = (page: Page, path: string, json: object) => page.route((url) => url.pathname === `/v1/${path}`, (r) => r.fulfill({ json }));
const fair = async (page: Page) => expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`)).toEqual([]);

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page, { role: "administrator" });
});

test("a phone says what a key can do and when it ends", async ({ page }) => {
  const key = (n: number, name: string, permissions: string[], more = {}) => ({ id: `key-${n}`, name, key_prefix: "hk_4f7a", permissions, clubs: null, made_by: { name: "Grace Lin" }, created_at: at, last_used_at: at, expires_at: null, revoked_at: null, ...more });
  await told(page, "keys/permissions", ["people.read", "memberships.read", "schedule.read", "content.read", "billing.read"].map((name) => ({ name, sensitive: name === "billing.read", needs_last_day: false })));
  await told(page, "keys", [key(1, "Website sign-up", ["people.read", "memberships.read"], { expires_at: "2099-06-30T12:00:00Z" }), key(2, "Accounting export", ["people.read", "memberships.read", "schedule.read", "content.read", "billing.read"])]);
  await page.goto("/settings/keys");
  const row = (name: string) => page.getByRole("row", { name });
  await expect(row("Website sign-up")).toContainText("See members and contact details, See memberships");
  await expect(row("Website sign-up").getByText("All clubs. Expires Jun 30, 2099")).toBeVisible();
  const many = row("Accounting export");
  await expect(many.getByText("All clubs. No end date")).toBeVisible();
  await fair(page);
  // What is sensitive stands first, and the rest is one press away.
  const can = many.locator(".only-small .own-line").first();
  await expect(can).toHaveText("See billing for the whole club, See members and contact details and 3 more");
  await many.getByRole("button", { name: "and 3 more permissions of Accounting export" }).click();
  await expect(can).toContainText("See the schedule");
  await expect(can).not.toContainText("more");
});

test("a phone tells the role in a household from the membership", async ({ page }) => {
  const family = (n: number) => answer("GET", `http://x/v1/people/p${n}/family`, null, "administrator").body as { homes: unknown[] };
  const n = Array.from({ length: 4000 }, (_, i) => i).find((i) => person(i).status === "active" && family(i).homes.length)!;
  await page.goto(`/members/p${n}/household`);
  const child = page.getByRole("row").filter({ has: page.getByText("11 years old") });
  await expect(child).toBeVisible();
  const before = (name: string) => child.locator(`[data-name="${name}"]`).evaluate((e) => getComputedStyle(e, "::before").content);
  expect(await before("Role")).toContain("Role");
  expect(await before("Membership")).toContain("Membership");
  await fair(page);
  // A wide page has a head over the columns instead.
  await page.setViewportSize({ width: 1440, height: 900 });
  expect(await before("Role")).toBe("none");
});

test("a list on a phone says the status of whatever is not simply live", async ({ page }) => {
  await page.goto("/rules");
  const rows = page.getByRole("row");
  await expect(rows.filter({ hasText: "Starts later" }).first()).toBeVisible();
  await expect(rows.filter({ hasText: "change waits for review" }).first()).toBeVisible();
  await expect(rows.getByText("Live", { exact: true })).toHaveCount(0);
  await fair(page);
});

for (const [state, step] of [["mapping", "2. Match"], ["checking", "3. Check"], ["ready", "4. Load"], ["done", "5. Prove"]] as const) test(`an import that is ${state} shows at which step it is`, async ({ page }) => {
  await told(page, `imports/${id}`, { id, name: "Autumn copy", state, mapped: true, whole: true, overwrite: false, source: "old", started_by: "Grace Lin", created_at: at, counts: [], preview: [], charged_there: [], held_why: [], needs_person: [], rows_done: 0, rows_total: 1200, warnings: 0 });
  await page.goto(`/move/${id}`);
  await expect(page.getByRole("list", { name: "Progress" }).locator("[aria-current=step]")).toHaveText(step);
});
