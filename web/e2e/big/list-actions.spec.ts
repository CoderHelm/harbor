import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";

// Views, files and the work that goes on by itself. The answers are invented, so only the pages are tried here.
test.setTimeout(300_000);
const expect = soon.configure({ timeout: 90_000 });
const said = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
const more = async (page: Page, name: string) => { await page.getByRole("button", { name: "More", exact: true }).click(); await page.getByRole("menuitem", { name }).click(); };
const line = (page: Page, n: number) => page.locator(`[aria-rowindex="${n + 1}"]`);
const view = { id: "v1", list: "people", name: "Frozen in the north", shared: false, mine: true, query: "where=status%3Aany%3Afrozen&sort=name", left_out: [] as string[], version: 4 };

test("an export says what the file will hold before it is written, and asks for what is seen", async ({ page }) => {
  await world(page);
  const sent: { body: Record<string, unknown>; key?: string }[] = [];
  await page.route("**/v1/list-exports", async (r) => {
    const body = r.request().postDataJSON() as Record<string, unknown>;
    sent.push({ body, key: r.request().headers()["idempotency-key"] });
    await r.fulfill(said({ job_id: body.dry_run ? null : "j9", rows: { count: 123_456, exact: false }, clubs_left_out: 2 }, body.dry_run ? 200 : 202));
  });
  await page.goto("/members?own=1&where=status:any:frozen&sort=-joined");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await more(page, "Export these rows");
  const box = page.getByRole("dialog", { name: "Export members" });
  await expect(box).toContainText("About 123,000 people");
  await expect(box).toContainText("2 clubs");
  expect(sent.map((s) => [s.body.dry_run, s.key])).toEqual([[true, undefined]]);
  await box.getByRole("button", { name: "Export", exact: true }).click();
  await expect(box).toHaveCount(0);
  const { body, key } = sent.at(-1)!;
  expect(key).toBeTruthy();
  expect(body).toMatchObject({ list: "people", where: ["status:any:frozen"], sort: "-joined", format: "csv" });
  // The column one sorts by is seen, so it is in the file too.
  expect(body.columns).toEqual(["name", "status", "plan", "club", "phone", "email", "joined"]);
  expect(body.dry_run).toBe(false);
});

test("an export of nothing cannot be started", async ({ page }) => {
  await world(page);
  await page.route("**/v1/list-exports", (r) => r.fulfill(said({ job_id: null, rows: { count: 0, exact: true }, clubs_left_out: 0 })));
  await page.goto("/members");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await more(page, "Export these rows");
  await expect(page.getByRole("dialog")).toContainText("0 people");
  await expect(page.getByRole("dialog").getByRole("button", { name: "Export", exact: true })).toBeDisabled();
});

test("the copy of everything is offered only to whom it opens", async ({ page }) => {
  await world(page);
  let held: Record<string, string[] | null> = {};
  await page.route("**/v1/session", (r) => r.fulfill(said({ id: "staff-1", kind: "staff", name: "Nora Whitfield", email: "nora@example.com", expires_at: null, idle_minutes: null, proved_until: null, team: null, way: null, permissions: { "people.read": null, ...held } })));
  await page.route("**/v1/imports", (r) => r.fulfill(said([])));
  await page.route("**/v1/moves", (r) => r.fulfill(said([])));
  const everywhere = null, one = ["club-0-3"], copy = page.getByRole("button", { name: "Make a copy" });
  const open = async (rights: typeof held) => { held = rights; await page.goto("/move"); await expect(page.getByRole("heading", { level: 1 })).toBeVisible(); };
  await open({ "export.read": everywhere, "settings.manage": everywhere });
  await expect(copy).toBeVisible();
  // Whoever moves data in finds the page, and no copy on it.
  await open({ "imports.run": everywhere, "export.read": everywhere });
  await expect(page.getByRole("heading", { name: "Bring data in" })).toBeVisible();
  await expect(copy).toHaveCount(0);
  const tooLittle: (typeof held)[] = [{ "export.read": everywhere }, { "export.read": one, "settings.manage": everywhere }, { "export.read": everywhere, "settings.manage": one }];
  for (const rights of tooLittle) {
    await open(rights);
    await expect(page.getByRole("heading", { level: 1, name: "Move data" })).toHaveCount(0);
    await expect(copy).toHaveCount(0);
  }
});

test("running work shows how far it is, the file and what went wrong", async ({ page }) => {
  await world(page);
  await page.goto("/members");
  await page.getByRole("link", { name: "Running work, 1 running, 2 to review" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Running work" })).toBeVisible();
  const row = (name: string) => page.getByRole("table", { name: "Running work" }).locator("tbody tr").filter({ has: page.getByRole("rowheader", { name }) });
  await expect(row("Members")).toContainText("412,000 of about 998,000 rows");
  await expect(row("Members").getByRole("button")).toHaveCount(0);
  await expect(row("Unpaid")).toContainText("3 clubs left out, because your role doesn't include exports there");
  await page.route("**/v1/jobs/j2/link", (r) => r.fulfill(said({ url: "/v1/jobs/j2/file" })));
  await page.route("**/v1/jobs/j2/file", (r) => r.fulfill({ contentType: "text/csv", headers: { "content-disposition": 'attachment; filename="unpaid-2026-12-24.csv"' }, body: "Name\n" }));
  const file = page.waitForEvent("download");
  await row("Unpaid").getByRole("button", { name: "Get the file Unpaid" }).click();
  expect((await file).suggestedFilename()).toBe("unpaid-2026-12-24.csv");
  await expect(row("Staff")).toContainText("Your role no longer lets you export this list.");
  expect(await problems(page)).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(row("Unpaid").getByRole("button", { name: "Get the file Unpaid" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});

test("a file about people waits for a fresh sign in, and then comes by itself", async ({ page }) => {
  await world(page);
  let proved = false;
  const stop = said({ type: "prove_again", detail: "Sign in again to do this." }, 403);
  await page.route("**/v1/jobs/j2/link", (r) => r.fulfill(proved ? said({ url: "/v1/jobs/j2/file" }) : stop));
  await page.route("**/v1/jobs/j2/file", (r) => r.fulfill({ contentType: "text/csv", headers: { "content-disposition": 'attachment; filename="unpaid.csv"' }, body: "Name\n" }));
  await page.goto("/running");
  await page.getByRole("button", { name: "Get the file Unpaid" }).click();
  const box = page.getByRole("dialog");
  await expect(box).toBeVisible();
  const file = page.waitForEvent("download");
  proved = true;
  await page.evaluate(() => { const c = new BroadcastChannel("harbor-sign-in"); c.postMessage("again"); c.close(); });
  expect((await file).suggestedFilename()).toBe("unpaid.csv");
  await expect(box).toHaveCount(0);
});

test("work on many rows says which were not done, and why", async ({ page }) => {
  await world(page);
  const its = { kind: "bulk", problem: null, clubs_left_out: 0, created_at: new Date().toISOString(), finished_at: new Date().toISOString(), file: null, fetched: false };
  await page.route("**/v1/jobs", (r) => r.fulfill(said([{ ...its, id: "b1", name: "Hours on one day", state: "done", done: 229, failed: 1, total: 230 }])));
  await page.route("**/v1/jobs/b1/problems", (r) => r.fulfill(said([{ id: "c1", name: "Tidewater Foundry", why: "Has a draft" }])));
  await page.goto("/members");
  await page.getByRole("link", { name: "Running work, 1 to review" }).click();
  const row = page.getByRole("table", { name: "Running work" }).locator("tbody tr");
  await expect(row).toContainText("229 done");
  await expect(row).toContainText("1 failed");
  await row.getByRole("button", { name: "Show which" }).click();
  await expect(row.getByRole("listitem")).toHaveText("Tidewater Foundry Has a draft");
  expect(await problems(page)).toEqual([]);
});

test("when something changed since the look, it is shown again before anything is done", async ({ page }) => {
  await world(page);
  const marks: string[] = [];
  let looks = 0;
  await page.route("**/v1/bulk/unpaid.remind", async (r) => {
    const body = r.request().postDataJSON();
    if (body.dry_run) { looks++; return r.fallback(); }
    marks.push(body.mark);
    return marks.length === 1 ? r.fulfill(said({ type: "look_again", status: 409, detail: "This has changed since you looked. Look at it again, and then do it." }, 409)) : r.fulfill(said({ job_id: "b1" }, 202));
  });
  await page.goto("/owed?view=late");
  await line(page, 1).locator(".pick").click();
  await line(page, 5).locator(".pick").click({ modifiers: ["Shift"] });
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Send a reminder" }), send = dialog.getByRole("button", { name: /^Send to/ });
  await send.click();
  await expect(dialog.getByRole("alert")).toHaveText("This has changed since you looked. Look at it again, and then do it.");
  await expect.poll(() => looks).toBe(2);
  await send.click();
  await expect(dialog).toHaveCount(0);
  expect(marks).toHaveLength(2);
});

for (const [what, at, button, path, name] of [
  ["the payroll", "/coaches/pay", "Download for payroll", "/v1/payroll.csv", /^payroll-\d{4}-\d\d-\d\d-to-\d{4}-\d\d-\d\d\.csv$/],
  ["the cards on file", "/moving-payments/cards", "Download as a spreadsheet", "/proving/methods.csv", /^stored-methods\.csv$/],
  ["the list of cards to move", "/moving-payments/new-cards", "Download the list to send", "/moving/to-send.csv", /^cards-to-move\.csv$/],
] as const) test(`${what} comes as a file after a fresh sign in`, async ({ page }) => {
  await world(page, { role: "administrator", at: "club-0-3" });
  await page.route((url) => url.pathname.endsWith("/proving"), (r) => r.fulfill(said({ last: null, findings: [{ finding: "several", count: 2 }] })));
  await page.route((url) => url.pathname.endsWith("/proving/methods"), (r) => r.fulfill(said([])));
  let proved = false;
  await page.route((url) => url.pathname.endsWith(path), (r) => r.fulfill(proved ? { contentType: "text/csv", body: "id\n" } : said({ type: "prove_again", detail: "Sign in again to do this." }, 403)));
  await page.route((url) => url.pathname.endsWith("/method-links"), (r) => r.fulfill(said([])));
  await page.goto(at);
  await page.getByRole("button", { name: button }).click();
  const box = page.getByRole("dialog");
  await expect(box).toBeVisible();
  const file = page.waitForEvent("download");
  proved = true;
  await page.evaluate(() => { const c = new BroadcastChannel("harbor-sign-in"); c.postMessage("again"); c.close(); });
  expect((await file).suggestedFilename()).toMatch(name);
  await expect(box).toHaveCount(0);
});

test("the button for running work goes when nothing goes on and every file was taken", async ({ page }) => {
  await world(page);
  let work: unknown[] = [{ id: "j1", kind: "export", name: "Members", state: "running", done: 0, total: 5, problem: null, clubs_left_out: 0, created_at: "2026-12-23T22:50:00Z", finished_at: null, file: null, fetched: false }];
  await page.route("**/v1/jobs", (r) => r.fulfill(said(work)));
  await page.goto("/members");
  const button = page.getByRole("link", { name: /^Running work/ }), done = { ...(work[0] as object), state: "done", done: 5, finished_at: "2026-12-23T22:51:00Z", file: "/v1/jobs/j1/file" };
  await expect(button).toHaveAccessibleName("Running work, 1 running");
  work = [done];
  await page.clock.runFor(6000);
  await expect(button).toHaveAccessibleName("Running work, 1 to review");
  work = [{ ...done, fetched: true }];
  await page.reload();
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(button).toHaveCount(0);
});

test("a view is shared only by somebody who looks after the settings of every club", async ({ page }) => {
  for (const [role, may] of [["regional-manager", 0], ["administrator", 1]] as const) {
    await page.unrouteAll();
    await world(page, { role });
    await page.goto("/members?own=1&where=status:any:frozen,leaving");
    await page.getByRole("button", { name: "Save as a view" }).click();
    await expect(page.getByRole("dialog").getByLabel("Name")).toBeVisible();
    await expect(page.getByRole("dialog").getByRole("checkbox")).toHaveCount(may);
  }
});

test("a view of one's own is renamed, brought up to date and removed", async ({ page }) => {
  await world(page);
  const sent: [string, unknown, string | undefined][] = [];
  await page.route("**/v1/views?*", (r) => r.fulfill(said([view])));
  await page.route("**/v1/views/v1", (r) => { const q = r.request(); sent.push([q.method(), q.postDataJSON(), q.headers()["if-match"]]); return r.fulfill(said(view)); });
  await page.goto("/members?view=v1&own=1&where=status:any:frozen,leaving");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await more(page, "Rename or change Frozen in the north");
  const box = page.getByRole("dialog");
  await box.getByLabel("Name").fill("Not here");
  await box.getByLabel("Keep the search, filters and order the list has now").check();
  await box.getByRole("button", { name: "Save" }).click();
  await expect(box).toHaveCount(0);
  await expect(page).toHaveURL(/\/members\?view=v1$/);
  expect(sent).toEqual([["PATCH", { name: "Not here", shared: false, query: "where=status%3Aany%3Afrozen%2Cleaving&sort=name" }, '"4"']]);
  await more(page, "Remove Frozen in the north");
  await box.getByRole("button", { name: "Remove" }).click();
  await expect(page).toHaveURL(/\/members$/);
  expect(sent.at(-1)![0]).toBe("DELETE");
});

test("a view says what was left out of it, and one that others share cannot be changed", async ({ page }) => {
  await world(page);
  await page.route("**/v1/views?*", (r) => r.fulfill(said([{ ...view, shared: true, mine: false, left_out: ["club_id"] }])));
  await page.goto("/members?view=v1");
  await expect(page.locator(".view-note")).toContainText("This view also asks for Club.");
  await page.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Print these rows" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: /Frozen in the north/ })).toHaveCount(0);
  expect(await problems(page)).toEqual([]);
});
