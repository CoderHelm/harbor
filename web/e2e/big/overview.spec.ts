import AxeBuilder from "@axe-core/playwright";
import { expect as soon, type Page, test } from "@playwright/test";
import { world } from "./open";
import { reports } from "./reports";
import { answer, clubs, NOW, type Role, roles } from "./world";

// One day at 250 invented clubs. The answers are invented and add up as the server's do.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const tile = (page: Page, name: string) => page.locator("button.tile").filter({ hasText: name });
const asked = (page: Page) => { const its: string[] = []; page.on("request", (r) => { const u = new URL(r.url()); if (/^\/v1\/reports\/(overview|attendance|members)$/.test(u.pathname)) its.push(u.searchParams.get("scope") ?? "all"); }); return its; };
const panel = (page: Page) => page.locator("#beside .panel");

async function open(page: Page, { at, path = "/", hold = 0, role = "administrator", also }: { at?: string; path?: string; hold?: number; role?: Role; also?: () => Promise<void> } = {}) {
  await world(page, { role, at });
  const may = roles[role].at, seen = clubs.filter((c) => !may || may.includes(c.id));
  await page.route((url) => url.pathname.startsWith("/v1/reports"), async (route) => {
    const url = new URL(route.request().url());
    if (hold) await new Promise((done) => setTimeout(done, hold));
    // As the server does, for a split that would read too many classes one by one.
    if (url.searchParams.get("by") === "coach" && !url.searchParams.has("scope") && url.searchParams.get("days") === "28")
      return route.fulfill({ status: 422, json: { type: "invalid", title: "Invalid", status: 422, field: "scope", detail: "These are too many classes to split this way. Choose one club or a shorter time." } });
    await route.fulfill({ json: reports(url.pathname.slice(4), url.searchParams, seen, NOW) });
  });
  await also?.();
  await page.goto(path);
}

test("a number opens the rows it is made of, at all clubs and at one", async ({ page }) => {
  await open(page);
  const joined = await tile(page, "Joined").locator("b").first().textContent();
  await tile(page, "Joined").click();
  await expect(panel(page).getByRole("heading").first()).toHaveText("All 250 clubs");
  await expect(panel(page).getByText(`100 of ${joined}`)).toBeVisible();
  await panel(page).getByRole("button", { name: "Show more" }).click();
  await expect(panel(page).getByText(`200 of ${joined}`)).toBeVisible();
  const cell = page.locator("button.number[aria-label^=Cancelled]").nth(2), n = Number(await cell.textContent().then((t) => t!.replace(/\D/g, "")));
  await cell.click();
  await expect(panel(page).locator("tbody tr")).toHaveCount(n);
  await expect(panel(page).getByRole("button", { name: /^Cancelled/ })).toHaveAttribute("aria-current", "true");
  await page.goBack();
});

test("on a low window the table keeps some rows, and the page is turned to them", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 640 });
  await open(page, { path: "/?open=all&number=joined" });
  await expect(page.locator(".row:not(.wait)").nth(5)).toBeAttached();
  expect(await page.locator("main .table-box").evaluate((e) => e.clientHeight)).toBeGreaterThanOrEqual(320);
  const cell = page.locator("button.number[aria-label^=Cancelled]").nth(2), n = Number((await cell.textContent())!.replace(/\D/g, ""));
  await cell.click();
  await expect(panel(page).locator("tbody tr")).toHaveCount(n);
});

test("the clubs are sorted by a number, found by a name and compared with a year before", async ({ page }) => {
  await open(page);
  const first = page.locator(".row .lead").first();
  // Without choosing an order, what is unusual stands first and the largest change after it.
  await expect(first).toContainText("Tidewater Market Hall");
  await expect(page.getByRole("button", { name: "Largest change first" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("columnheader", { name: "Region" })).toBeVisible();
  await page.getByRole("columnheader", { name: "Club" }).getByRole("button").first().click();
  await expect(first).not.toContainText("Tidewater Market Hall");
  await page.getByRole("columnheader", { name: "Cancelled" }).getByRole("button").first().click();
  await page.getByRole("columnheader", { name: "Cancelled" }).getByRole("button").first().click();
  await expect(first).toContainText("Tidewater Market Hall");
  await expect(page.locator(".row").first().getByText("Unusual")).toBeVisible();
  await page.getByRole("button", { name: "vs last year", exact: true }).click();
  await expect(page.locator(".row").first().getByText("No data").first()).toBeVisible();
  await page.getByRole("searchbox", { name: "Search clubs" }).fill("chicago elm court");
  await expect(page.getByText("1 club", { exact: true })).toBeVisible();
  await page.getByRole("searchbox", { name: "Search clubs" }).fill("nowhere");
  await expect(page.getByText("No club fits")).toBeVisible();
});

test("one club has what waits under its numbers, and says when it was closed", async ({ page }) => {
  await open(page, { at: "club-0-1" });
  await expect(tile(page, "Joined")).toContainText("Closed on Dec 15");
  const waits = await page.getByRole("region", { name: "Needs attention" }).boundingBox(), numbers = await tile(page, "Joined").boundingBox();
  expect(waits!.y).toBeGreaterThan(numbers!.y);
  for (const name of ["Price", "Starts", "Sold by", "Came by"]) await expect(page.getByRole("columnheader", { name })).toBeVisible();
  await tile(page, "Class attendance").click();
  await expect(page.getByRole("columnheader", { name: "Late cancellations" })).toBeVisible();
});

test("a day has a name, and the one that goes on is only chosen by hand", async ({ page }) => {
  await open(page);
  const picker = page.getByRole("group", { name: "Day" });
  await expect(picker).toContainText("YesterdayTue, Dec 22");
  await expect(picker.getByRole("button", { name: "Next day" })).toBeDisabled();
  await picker.getByRole("button", { name: "Day before" }).click();
  await expect(page).toHaveURL(/day=2026-12-21/);
  await expect(picker).toContainText("Mon, Dec 21");
  await picker.getByRole("button", { name: "Next day" }).click();
  await expect(page).not.toHaveURL(/day=/);
  await picker.getByRole("button", { name: "Tue, Dec 22" }).click();
  await page.getByRole("gridcell", { name: "23" }).or(page.getByRole("button", { name: /December 23/ })).first().click();
  await expect(picker).toContainText("TodayWed, Dec 23");
});

test("what waits is counted for the club that is chosen", async ({ page }) => {
  await open(page);
  const waits = page.getByRole("region", { name: "Needs attention" });
  const owing = async () => big(await waits.getByRole("link", { name: /owes? money/ }).locator("b").textContent());
  const all = await owing();
  expect(all).toBeGreaterThan(1000);
  await open(page, { at: "club-0-6" });
  await expect.poll(owing).toBeLessThan(all / 100);
});

test("a region holds for the day, what waits, the balances and every report", async ({ page }) => {
  // The last question about every club, so that none is still to come when the region is chosen.
  const last = page.waitForRequest(/\/v1\/reports\/unusual/);
  await open(page);
  await last;
  const waits = page.getByRole("region", { name: "Needs attention" }), own = clubs.filter((c) => c.region === 0).length;
  const owing = async () => big(await waits.getByRole("link", { name: /owes? money/ }).locator("b").textContent());
  const all = await owing();
  const wants: string[] = []; page.on("request", (r) => { const u = new URL(r.url()); if (/^\/v1\/(reports\/(?!numbers)|overview|clubs\/page)/.test(u.pathname)) wants.push(u.searchParams.get("scope") ?? `everywhere at ${u.pathname}`); });
  await page.getByRole("button", { name: /^Shown: / }).click();
  await page.getByRole("option", { name: /^Northeast/ }).click();
  await expect(page.getByText(`${own} clubs`, { exact: true })).toBeVisible();
  await expect.poll(owing).toBeLessThan(all / 5);
  // Who has no way to pay is counted where they are at home, and the list says so.
  const noWay = waits.getByRole("link", { name: /no payment method/ });
  if (!(await noWay.isVisible())) await waits.getByRole("button", { name: /^Show all/ }).click();
  const without = await noWay.locator("b").textContent();
  await noWay.click();
  await expect(page.getByRole("button", { name: "Region Northeast" })).toBeVisible();
  await expect(page.locator(".how-many")).toHaveText(`${without} people`);
  await page.goBack();
  await tile(page, "Joined").click();
  await expect(panel(page).getByRole("heading").first()).toHaveText("Northeast");
  for (const path of ["/?view=balances", "/reports/members", "/reports/attendance", "/reports/coaches"]) {
    await page.goto(path);
    await expect(page.getByRole("button", { name: /^Shown: / })).toHaveAccessibleName("Shown: Northeast. Change");
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  }
  expect([...new Set(wants)]).toEqual(["region:region-0"]);
});

test("a club that stands still between two systems comes first, with the way to its switch", async ({ page }) => {
  const still = { move_id: "move-1", turn_id: "turn-1", club: "Tidewater North", state: "switching", rehearsal: false, since: "2026-12-23T14:00:00Z" };
  await world(page, { role: "administrator" });
  await page.route("**/v1/overview*", (route) => route.fulfill({ json: { ...(answer("GET", route.request().url(), null, "administrator").body as object), stands_still: [still, { ...still, turn_id: "turn-2", club: "Tidewater South", state: "returning" }] } }));
  await page.goto("/");
  const lines = page.getByRole("list", { name: "Needs attention" }).getByRole("listitem");
  await expect(lines.nth(0)).toContainText("Tidewater North stands still on the way to Harbor");
  await expect(lines.nth(0).getByRole("link")).toHaveAttribute("href", "/move/club/move-1/switch/turn-1");
  await expect(lines.nth(1)).toContainText("Tidewater South stands still on the way back");
});

test("the balances stand beside the day, only for whoever sees the billing", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const views = page.getByRole("navigation", { name: "Views" }), table = page.getByRole("grid", { name: "Clubs" });
  await expect(views.getByRole("link")).toHaveText(["Yesterday", "Balances"]);
  await expect(tile(page, "Joined")).toBeVisible();
  await views.getByRole("link", { name: "Balances" }).click();
  for (const name of [/^Overdue/, "Payers who owe", "No payment method", "Active", "Frozen", "Memberships a month"]) await expect(table.getByRole("columnheader", { name })).toBeVisible();
  await expect(tile(page, "Joined")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Needs attention" })).toHaveCount(1);
  // A club opens in the same view, and there the way back to the day is still beside it.
  await table.locator(".row .lead a").first().click();
  await expect(page).toHaveURL(/\/\?view=balances$/);
  await expect(page.getByRole("list", { name: "Balances" }).locator("li")).toHaveCount(6);
  await expect(table).toHaveCount(0);
  await views.getByRole("link", { name: "Yesterday" }).click();
  await expect(tile(page, "Joined")).toBeVisible();
  // Finance sees no reports, so there is nothing to choose between. The club that was opened is still the one shown.
  await open(page, { role: "finance" });
  await expect(page.getByRole("list", { name: "Balances" }).locator("li")).toHaveCount(6);
  await expect(views).toHaveCount(0);
});

test("who may not see billing gets no balances, also not by the address", async ({ page }) => {
  // Everything a page reads about money at a club comes from one of these.
  const money: string[] = []; page.on("request", (r) => { const at = new URL(r.url()).pathname; if (/^\/v1\/(clubs\/page|billing\/|run-by)/.test(at)) money.push(at); });
  await open(page, { role: "analyst", path: "/?view=balances" });
  await expect(tile(page, "Joined")).toBeVisible();
  await expect(page.getByRole("link", { name: "Balances" })).toHaveCount(0);
  await expect(page.getByRole("list", { name: "Balances" })).toHaveCount(0);
  await expect(page.getByRole("main").getByText(/overdue|payers who owe|payers? owes?|payment method|memberships a month|\$/i)).toHaveCount(0);
  await page.goto("/?view=balances&club=club-0-6");
  await expect(tile(page, "Joined")).toBeVisible();
  await expect(page.getByRole("list", { name: "Balances" })).toHaveCount(0);
  expect(money).toEqual([]);
  await open(page, { role: "front-desk", path: "/?view=balances" });
  await expect(page).toHaveURL(/\/desk$/);
});

test("the front desk opens on the desk, and neither the overview nor a report is there", async ({ page }) => {
  await open(page, { role: "front-desk" });
  await expect(page).toHaveURL(/\/desk$/);
  await page.goto("/members");
  const menu = page.getByRole("navigation", { name: "Menu" });
  await expect(menu.getByRole("link").first()).toBeVisible();
  for (const name of ["Overview", "Reports"]) await expect(menu.getByText(name, { exact: true })).toHaveCount(0);
  for (const path of ["/reports/members", REPORT, "/reports/coaches"]) {
    await page.goto(path);
    await expect(page.getByRole("heading", { name: "You cannot see this page" })).toBeVisible();
  }
});

test("the page says once how many clubs are compared, and why not the others", async ({ page }) => {
  await open(page);
  const says = page.getByRole("button", { name: /^Compared: 249 clubs last week, \d+ last year$/ });
  await says.hover();
  await expect(page.getByRole("status").filter({ hasText: "Closed on Dec 15" })).toBeVisible();
  await expect(tile(page, "Joined")).not.toContainText("clubs");
});

test("what a number counts is said on a press and to the keys", async ({ page }) => {
  await open(page);
  const about = page.getByRole("button", { name: "What Joined counts" });
  await about.click();
  await expect(page.getByText("Memberships that began on this day")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByText("Memberships that began on this day")).toHaveCount(0);
  await tile(page, "Joined").focus();
  await page.keyboard.press("Tab");
  await expect(page.getByText("Memberships that began on this day")).toBeVisible();
});

test("nothing moves when the numbers arrive", async ({ page }) => {
  await open(page, { hold: 2500 });
  await expect(page.locator(".report-numbers .bone").first()).toBeVisible();
  const where = () => page.evaluate(() => [".attention", ".tool-row", ".table-head", ".day-picker"].map((s) => Math.round(document.querySelector(s)!.getBoundingClientRect().top)));
  const before = await where();
  await expect(page.locator("button.tile").first()).toBeVisible();
  await expect(page.locator(".row .number").first()).toBeVisible();
  expect(await where()).toEqual(before);
});

for (const width of [1024, 1280, 1728])
  test(`nothing moves when what waits and then the font arrive late, at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    const gate = () => { let open = () => {}; const shut = new Promise<void>((done) => { open = done; }); return { open, shut }; };
    const words = gate(), font = gate();
    // A page is whole for the browser only when its font is there, so this is not waited for.
    const going = open(page, { also: async () => {
      await page.route(/inter-latin-[^/]*\.woff2$/, async (route) => { await font.shut; await route.continue(); });
      await page.route(/\/v1\/(overview|content\/reviews)(\?|$)/, async (route) => { await words.shut; await route.fallback(); });
    } });
    await expect(page.locator(".attention .bone").first()).toBeVisible();
    await expect(page.locator(".row .number").first()).toBeVisible();
    const where = () => page.evaluate(() => [".attention", ".tool-row", ".table-head", ".row"].map((s) => Math.round(document.querySelector(s)!.getBoundingClientRect().top)));
    const before = await where();
    words.open();
    await expect(page.locator(".attention").getByRole("link").first()).toBeVisible();
    expect(await where()).toEqual(before);
    expect(await page.evaluate(() => [...document.fonts].some((f) => f.family === "Inter" && f.status === "loaded"))).toBe(false);
    font.open();
    await going;
    await expect.poll(() => page.evaluate(() => [...document.fonts].some((f) => f.family === "Inter" && f.status === "loaded"))).toBe(true);
    expect(await where()).toEqual(before);
  });

for (const [name, size, scheme] of [["large", { width: 1728, height: 1000 }, "light"], ["large and dark", { width: 1728, height: 1000 }, "dark"], ["phone", { width: 390, height: 844 }, "light"]] as const)
  test(`axe finds nothing, ${name}`, async ({ page }) => {
    await page.setViewportSize(size);
    await page.emulateMedia({ colorScheme: scheme });
    await open(page);
    await expect(page.locator(".row .number").first()).toBeAttached();
    expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => [v.id, v.nodes.map((n) => n.html.slice(0, 160))])).toEqual([]);
    await tile(page, "Class attendance").click();
    await expect(panel(page).locator("tbody tr").first()).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => [v.id, v.nodes.map((n) => n.html.slice(0, 160))])).toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  });

const count = (n: number) => n.toLocaleString("en-US");
const REPORT = "/reports/attendance", big = (s: string | null | undefined) => Number((s ?? "").replace(/[^\d]/g, ""));

test("attendance adds up however it is split, and a row opens the classes it is made of", async ({ page }) => {
  const scopes = asked(page);
  await open(page, { path: `${REPORT}?days=7`, at: "club-0-6", hold: 200 });
  const all = page.getByRole("button", { name: /^All together/ }), split = page.getByRole("navigation", { name: "Split by" });
  await expect(page.locator(".row")).toHaveCount(8);
  const came = big(await all.locator("b").first().textContent());
  expect(came).toBeGreaterThan(100);
  for (const name of ["Room", "Hour", "Weekday", "Coach", "Class"]) {
    await split.getByRole("button", { name, exact: true }).click();
    await expect(page.locator("[role=columnheader]").first()).toContainText(name);
    await expect.poll(async () => (await page.locator(".row b").allTextContents()).reduce((n, x) => n + big(x), 0)).toBe(came);
  }
  await expect(split.getByRole("button", { name: "Club", exact: true })).toHaveCount(0);
  const row = page.locator(".row").first(), its = big(await row.locator("b").textContent());
  // Never all clubs, not even before the club is known.
  expect(new Set(scopes)).toEqual(new Set(["club:club-0-6"]));
  await row.click();
  await expect(panel(page).locator("dd").first()).toHaveText(String(its));
  await expect(panel(page).getByRole("status").last()).toContainText(/\d/);
  while (await panel(page).getByRole("button", { name: "Show more" }).isVisible()) await panel(page).getByRole("button", { name: "Show more" }).click();
  await expect(panel(page).getByRole("status").last()).toContainText(`${its} came`);
  expect((await panel(page).locator("tbody tr td:nth-of-type(1)").allTextContents()).reduce((n, x) => n + big(x), 0)).toBe(its);
});

test("the line is read by keyboard and as a table, and dates are chosen", async ({ page }) => {
  await open(page, { path: REPORT });
  const line = page.getByRole("group", { name: /^People who came/ }), says = line.getByRole("status");
  await line.focus();
  await page.keyboard.press("End");
  await expect(says).toContainText("came");
  const last = big(await says.locator("b").first().textContent());
  await page.keyboard.press("Escape");
  await expect(says).toBeHidden();
  await page.getByRole("button", { name: "As a table" }).click();
  const rows = page.getByRole("region", { name: "The line as a table" }).locator("tbody tr");
  await expect(rows).toHaveCount(28);
  expect(big(await rows.last().locator("td").first().textContent())).toBe(last);
  await page.getByRole("button", { name: /^Dates/ }).click();
  await page.getByRole("menuitemradio", { name: "Last 12 weeks" }).click();
  await expect(rows).toHaveCount(12);
  await expect(page.getByRole("heading", { name: "People who came, by week" })).toBeVisible();
  await page.getByRole("button", { name: "vs last year" }).click();
  await expect(page.getByText(/The line and the changes count only days/)).toBeVisible();
});

test("a split of too many classes says what to choose, and offers it", async ({ page }) => {
  await open(page, { path: `${REPORT}?by=coach` });
  await expect(page.getByText("These are too many classes to split this way. Choose one club or a shorter time.")).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Split by" })).toBeVisible();
  await page.getByRole("button", { name: "Show the last 7 days" }).click();
  await expect(page.locator(".row")).toHaveCount(8);
});

test("days that are still being added up say when to look again, and a shorter span is there now", async ({ page }) => {
  await open(page, { path: "/reports/attendance" });
  await page.route((url) => url.pathname === "/v1/reports/attendance" && url.searchParams.get("days") !== "7", (route) =>
    route.fulfill({ status: 422, json: { type: "invalid", title: "Invalid", status: 422, field: "sums", detail: "Harbor is still adding up these days for all clubs. Look again in an hour, or choose one club or a shorter time now." } }));
  await page.reload();
  await expect(page.getByText("These days are being added up")).toBeVisible();
  await expect(page.getByText("Look again in an hour")).toBeVisible();
  if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT });
  await page.getByRole("button", { name: "Show the last 7 days" }).click();
  await expect(page.getByText("These days are being added up")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^All together/ })).toBeVisible();
});

test("who may not plan classes sees no coaches, and the attendance page is clean for a screen reader", async ({ page }) => {
  await open(page, { path: `${REPORT}?by=coach`, role: "analyst" });
  await expect(page.getByRole("navigation", { name: "Split by" }).getByRole("button", { name: "Coach" })).toHaveCount(0);
  await expect(page.getByRole("columnheader", { name: "Class", exact: true })).toBeVisible();
  for (const [wide, high] of [[1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width: wide, height: high });
    await expect(page.locator(".row").first()).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target).join(", ")}`)).toEqual([]);
  }
});

test("memberships add up from the first day to the last, and a row opens who joined and who left", async ({ page }) => {
  await open(page, { path: "/reports/members" });
  await expect(page.locator(".row")).toHaveCount(7);
  const whole = page.getByRole("button", { name: /^All together/ }), all = big(await whole.locator("b").first().textContent());
  expect(all).toBeGreaterThan(500_000);
  const added = async () => (await page.locator(".row [role=gridcell]:nth-of-type(2) b").allTextContents()).reduce((n, x) => n + big(x), 0);
  await expect.poll(added).toBe(all);
  const facts = async () => { await expect(panel(page).locator(".report-facts").first()).toBeVisible(); return Object.fromEntries(await panel(page).locator(".report-facts div").evaluateAll((its) => its.map((x) => [x.querySelector("dt")!.textContent, x.querySelector("dd")!.textContent]))); };
  const sum = (f: Record<string, string | null>) => { const [first, ...more] = Object.entries(f), signed = (s: string | null) => big(s) * (s!.startsWith("\u2212") ? -1 : 1); let n = big(first![1]); for (const [name, says] of more) { if (name.startsWith("After")) return [n, big(says)]; n += signed(says); } return []; };
  await page.locator(".row").first().click();
  const plan = await facts(), [worked, stands] = sum(plan);
  expect(worked).toBe(stands);
  for (const [name, fact] of [["Joined", "Joined"], ["Left", "Left"]] as const) {
    await panel(page).getByRole("navigation", { name: "Who" }).getByRole("button", { name }).click();
    await expect(panel(page).getByRole("status").last()).toContainText(`of ${count(big(plan[fact]!))}`);
  }
  // At one club those who moved to another are in the sum as well, and the clubs are no split.
  await open(page, { path: "/reports/members", at: "club-0-6" });
  await expect(page.getByRole("navigation", { name: "Views" }).getByRole("button")).toHaveText(["By plan", "How long they stay"]);
  await page.getByRole("button", { name: /^All together/ }).click();
  const club = await facts();
  expect(club["Moved from or to another club"]).toBe("\u22123");
  expect(sum(club)[0]).toBe(sum(club)[1]);
});

test("who joined and left is read by keyboard and as a table, by week when it is long", async ({ page }) => {
  await open(page, { path: "/reports/members?by=club&days=84&vs=year", at: undefined });
  const chart = page.getByRole("group", { name: /^Joined and left/ });
  await chart.focus();
  await page.keyboard.press("End");
  await expect(chart.getByRole("status")).toContainText(/joined.*left.*memberships at the end/);
  await page.getByRole("button", { name: "As a table" }).click();
  await expect(page.getByRole("region", { name: "The line as a table" }).locator("tbody tr")).toHaveCount(12);
  await expect(page.getByText(/The changes count only clubs that had memberships then: \d+ of 250 clubs\./)).toBeVisible();
  await page.getByRole("searchbox", { name: "Search clubs" }).fill("market hall");
  await page.keyboard.press("Enter");
  await expect(page.locator(".row")).toHaveCount(8);
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
});

test("a split that cannot show every span says so where the days are chosen, and never asks for more", async ({ page }) => {
  await open(page, { path: `${REPORT}?days=364` });
  const split = page.getByRole("navigation", { name: "Split by" }), refused: string[] = [];
  page.on("response", (r) => { if (r.status() === 422) refused.push(r.url()); });
  await split.getByRole("button", { name: "Room", exact: true }).click();
  await expect(page).toHaveURL(/days=28/);
  await page.getByRole("button", { name: /^Dates/ }).click();
  await expect(page.getByRole("menuitemradio")).toHaveText(["Last 7 days", "Last 4 weeks"]);
  await expect(page.getByRole("menuitem", { name: "Choose dates" })).toContainText("Rooms are read class by class. For these clubs that works for up to 4 weeks.");
  await page.keyboard.press("Escape");
  await split.getByRole("button", { name: /^Coach/ }).click();
  await expect(page).toHaveURL(/days=7/);
  await expect(page.getByRole("button", { name: "vs previous week", exact: true })).toBeVisible();
  await expect(page.locator("[role=columnheader]").first()).toContainText("Coach");
  expect(refused).toEqual([]);
});

test("how long members stay is said by the month they joined, and never before the time is over", async ({ page }) => {
  await open(page, { path: "/reports/members?days=84" });
  await page.getByRole("navigation", { name: "Views" }).getByRole("button", { name: "How long they stay" }).click();
  const rows = page.locator(".report-stay tbody tr");
  await expect(rows).toHaveCount(26);
  // This month and the one before cannot know who stays yet.
  for (const [n, not] of [[0, 5], [1, 5], [2, 4], [25, 0]] as const) await expect(rows.nth(n).getByText("Not over yet")).toHaveCount(not);
  const [joined, first] = await rows.nth(25).locator("td").evaluateAll((its) => its.map((x) => x.textContent ?? ""));
  expect(big(first!.split("%")[0])).toBe(Math.round((big(first!.split("%")[1]) / big(joined)) * 100));
  await expect(page.getByText(/78,000 memberships brought in from another system are not counted/)).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  await page.getByRole("button", { name: "By plan" }).click();
  await expect(page).toHaveURL(/days=84/);
});

test("hours in class add up by coach and by club, and a coach opens the classes behind them", async ({ page }) => {
  await open(page, { path: "/reports/coaches" });
  const whole = page.getByRole("button", { name: /^All together/ }), all = big((await whole.locator("b").first().textContent())!);
  // At 250 clubs a week is what can be shown at once, so it is shown without being asked for, and nothing longer is offered.
  await page.getByRole("button", { name: /^Dates/ }).click();
  await expect(page.getByRole("menuitemradio")).toHaveText(["Last 7 days"]);
  await page.keyboard.press("Escape");
  await page.getByRole("navigation", { name: "Views" }).getByRole("button", { name: "By club" }).click();
  await expect(page.getByRole("status").filter({ hasText: "250 clubs" })).toBeVisible();
  expect(big((await whole.locator("b").first().textContent())!)).toBe(all);
  await page.getByRole("button", { name: "By coach" }).click();
  await expect(page.getByRole("status").filter({ hasText: /^[\d,]+ coaches$/ })).toBeVisible();
  const row = page.locator(".row").first(), its = big((await row.locator("b").textContent())!);
  await row.click();
  const panel = page.locator("#beside .panel");
  await expect(panel.locator("tbody tr").first()).toContainText(/Led|Covered|Assisted/);
  await expect(panel.getByRole("status").last()).toContainText(`${its.toLocaleString("en-US")} hours`);
  await expect(panel.getByRole("link", { name: "Open the coach" })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
});

test("no column stands half off the page, no number is cut, and on a phone nothing sticks to the edge", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const table = page.locator(".table[role=grid]"), over = () => table.evaluate((e) => e.scrollWidth - e.clientWidth);
  // The end of the last word counts, not the box around it, which may hide what is longer.
  const cut = () => table.locator("[role=gridcell]").evaluateAll((all) => all.filter((c) => { const r = document.createRange(); r.selectNodeContents(c); const its = c.getBoundingClientRect(), words = r.getBoundingClientRect(); return words.right > its.right + 1 || words.left < its.left - 1 || c.scrollWidth > c.clientWidth + 1; }).map((c) => c.textContent));
  for (const path of ["/", "/?view=balances", "/reports/members", "/reports/attendance", "/reports/coaches"]) {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(path);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    for (const width of [1440, 1280, 1024]) {
      await page.setViewportSize({ width, height: 900 });
      await expect.poll(over, `${path} ${width}`).toBeLessThanOrEqual(0);
      await expect.poll(cut, `${path} ${width}`).toEqual([]);
    }
    await page.setViewportSize({ width: 390, height: 844 });
    const first = page.locator(".row:not(.wait)").first().locator(".lead").getByText(/\w/).last();
    await expect.poll(() => first.evaluate((e) => { const r = document.createRange(); r.selectNodeContents(e.lastChild!); return Math.round(r.getBoundingClientRect().left); }), path).toBeGreaterThanOrEqual(16);
  }
});

test("the line of a report has the whole width", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  for (const path of ["/reports/members", "/reports/attendance"]) {
    await page.goto(path);
    const line = page.getByRole("region", { name: "Over time" });
    await expect.poll(() => line.locator("svg").evaluate((e) => e.getBoundingClientRect().width), path).toBeGreaterThan(1100);
    await expect(line.locator("path.is")).toHaveAttribute("d", /L/);
  }
});

test("a page for one club says so in the bar, when all of them are chosen", async ({ page }) => {
  await open(page, { path: "/schedule" });
  const bar = page.getByRole("button", { name: /^Shown: / });
  await expect(bar).toContainText("One club at a time");
  await expect(bar).toHaveAccessibleName(/^Shown: .+\. One club at a time\. Change$/);
  const [text, box] = await bar.evaluate((e) => [e.querySelector(".scope-name")!.getBoundingClientRect(), e.getBoundingClientRect()]);
  expect(text!.top).toBeGreaterThanOrEqual(box!.top);
  expect(text!.bottom).toBeLessThanOrEqual(box!.bottom);
  await page.goto("/");
  await expect(bar).toHaveAccessibleName("Shown: All 250 clubs. Change");
  await expect(bar).not.toContainText("One club at a time");
});

for (const path of ["/", "/?view=balances"]) test(`who charges and the steps that are left may fail, and the overview still comes, ${path}`, async ({ page }) => {
  await open(page, { path: "about:blank" });
  await page.route("**/v1/session", async (route) => { const said = answer("GET", route.request().url(), null, "administrator"); await route.fulfill({ json: { ...(said.body as object), setup: { left: 2, finished: false } } }); });
  for (const its of ["billing/nobody-charges", "run-by", "setup"]) await page.route(`**/v1/${its}`, (r) => r.fulfill({ status: 404, json: {} }));
  await page.goto(path);
  await expect(page.locator(".row:not(.wait), .report-rows tbody tr").first()).toBeVisible();
  // It stays, and does not begin again.
  await page.waitForTimeout(1500);
  await expect(page.locator("main h1 ~ .loading, .report-top > .loading")).toHaveCount(0);
  await expect(page.locator(".row:not(.wait), .report-rows tbody tr").first()).toBeVisible();
});

/** The steps answer as they are told to, and it is counted how often they are asked for. `clubs` as in a new Harbor, when there are none. */
async function stepsAnswer(page: Page, how: number | "never", clubs = true) {
  const asked: string[] = [];
  await open(page, { path: "about:blank" });
  await page.route("**/v1/session", async (route) => { const said = answer("GET", route.request().url(), null, "administrator"); await route.fulfill({ json: { ...(said.body as object), setup: { left: 2, finished: false } } }); });
  await page.route("**/v1/setup", async (route) => { asked.push(route.request().method()); if (how !== "never") await route.fulfill({ status: how, json: {} }); });
  if (!clubs) for (const its of ["clubs", "regions"]) await page.route(`**/v1/${its}`, (r) => r.fulfill({ json: [] }));
  return asked;
}
for (const how of [404, 500, "never"] as const) {
  for (const path of ["/", "/?view=balances"]) test(`the overview stands without the steps, ${how}, ${path}`, async ({ page }) => {
    const asked = await stepsAnswer(page, how);
    await page.goto(path);
    await expect(page.locator(".row:not(.wait), .report-rows tbody tr").first()).toBeVisible();
    await page.waitForTimeout(3000);
    await expect(page.locator(".row:not(.wait), .report-rows tbody tr").first()).toBeVisible();
    await expect(page.getByRole("region", { name: "Set up Harbor" })).toHaveCount(0);
    expect(asked.length).toBeLessThanOrEqual(2);
  });
  test(`the first page of a Harbor with no club stands without the steps, ${how}`, async ({ page }) => {
    const asked = await stepsAnswer(page, how, false);
    await page.goto("/");
    await expect(page.getByText("Nothing here yet")).toBeVisible();
    await page.waitForTimeout(3000);
    await expect(page.getByText("Nothing here yet")).toBeVisible();
    expect(asked.length).toBeLessThanOrEqual(2);
  });
  test(`the guide says that its steps could not be loaded, ${how}`, async ({ page }) => {
    test.setTimeout(60_000);
    const asked = await stepsAnswer(page, how);
    await page.goto("/set-up");
    const said = page.locator("main").getByRole("alert");
    await expect(said).toContainText("The steps could not be loaded.", { timeout: 30_000 });
    expect(asked.length).toBeLessThanOrEqual(2);
    const before = asked.length;
    await said.getByRole("button", { name: "Try again" }).click();
    await expect.poll(() => asked.length).toBe(before + 1);
    await expect(said).toContainText("The steps could not be loaded.");
  });
}

for (const [width, height] of [[1440, 900], [390, 844]] as const) for (const at of [undefined, "club-0-3"]) for (const path of ["/", "/?view=balances"]) test(`the overview stays where it is while it loads, ${width}, ${at ?? "all"}, ${path}`, async ({ page }) => {
  await page.setViewportSize({ width, height });
  await open(page, { path: "about:blank", at });
  // Every answer comes at a time of its own.
  let n = 0;
  await page.route("**/v1/**", async (route) => { await new Promise((done) => setTimeout(done, [80, 420, 230, 700, 150, 560, 900][n++ % 7])); await route.fallback(); });
  await page.addInitScript(() => { const seen = window as unknown as { moved: number; by: string[] }; seen.moved = 0; seen.by = []; new PerformanceObserver((all) => { for (const e of all.getEntries() as (PerformanceEntry & { value: number; hadRecentInput: boolean; sources: { node?: Element; previousRect: DOMRect; currentRect: DOMRect }[] })[]) { seen.moved += e.value; for (const s of e.sources) seen.by.push(`${s.node?.nodeName} ${s.node?.className} ${s.previousRect.y} ${s.currentRect.y}`); } }).observe({ type: "layout-shift", buffered: true }); });
  await page.goto(path);
  await expect(page.locator(".row:not(.wait), .report-rows tbody tr, .of-club b:not(:has(.bone))").first()).toBeVisible();
  await expect(page.locator("main .bone")).toHaveCount(0);
  await page.waitForTimeout(500);
  const { moved, by } = await page.evaluate(() => { const w = window as unknown as { moved: number; by: string[] }; return { moved: w.moved, by: w.by }; });
  expect(moved, by.join("\n")).toBeLessThanOrEqual(0.05);
});
