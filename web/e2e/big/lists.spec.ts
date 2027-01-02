import { readFileSync } from "node:fs";
import { expect as soon, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer, clubs, regionRows } from "./world";

// The app with an organization of 250 clubs and a million members. The answers are invented, so only the pages are tried here.
test.setTimeout(150_000);
const expect = soon.configure({ timeout: 30_000 });
const grid = (page: Page) => page.getByRole("grid");
const row = (page: Page, n: number) => page.locator(`[aria-rowindex="${n + 1}"]`);
const panel = (page: Page) => page.locator("#beside .panel");

test("the keys walk through the list and the panel follows", async ({ page }) => {
  await world(page);
  await page.goto("/members");
  const names = page.locator(".row .lead a");
  await expect(names.first()).toBeVisible();
  await page.keyboard.press("/");
  await expect(page.getByRole("searchbox", { name: "Search people" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(grid(page)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Space");
  await expect(panel(page).getByRole("heading").first()).toHaveText((await names.nth(0).textContent())!);
  await page.keyboard.press("ArrowDown");
  await expect(panel(page).getByRole("heading").first()).toHaveText((await names.nth(1).textContent())!);
  await expect(grid(page)).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel(page)).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/members\/p\d+$/);
});

test("whoever types and goes on at once is not brought back to the list", async ({ page }) => {
  await world(page);
  // The moment the search waits for ends exactly when the address has changed and the list is still on the screen.
  await page.addInitScript(() => {
    const wait = window.setTimeout.bind(window), push = history.pushState.bind(history), due: (() => void)[] = [];
    window.setTimeout = ((run: () => void, ms?: number, ...rest: unknown[]) => (ms === 180 ? due.push(run) : wait(run, ms, ...rest))) as typeof window.setTimeout;
    history.pushState = (...to) => { push(...to); for (const run of due.splice(0)) run(); };
  });
  await page.goto("/members");
  const first = page.locator(".row .lead a").first();
  await expect(first).toBeVisible();
  await first.click();
  await page.getByRole("searchbox", { name: "Search people" }).fill("a");
  await panel(page).getByRole("link", { name: "Open the full page" }).click();
  await expect(page.locator(".row")).toHaveCount(0);
  await expect(page).toHaveURL(/\/members\/p\d+$/);
});

for (const first of ["the search", "the press"]) test(`a search and a press on a row at the same moment both count, ${first} first`, async ({ page }) => {
  await world(page);
  // The second comes when the address has taken in the first and the page has not been drawn again.
  await page.addInitScript((first) => {
    const wait = window.setTimeout.bind(window), replace = history.replaceState.bind(history), due: (() => void)[] = [], search = () => { for (const run of due.splice(0)) run(); };
    window.setTimeout = ((run: () => void, ms?: number, ...rest: unknown[]) => (ms === 180 ? due.push(run) : wait(run, ms, ...rest))) as typeof window.setTimeout;
    if (first === "the search") window.addEventListener("click", search, true);
    else history.replaceState = (...to) => { replace(...to); if (new URL(window.location.href).searchParams.has("open")) search(); };
  }, first);
  await page.goto("/members");
  const its = page.locator(".row .lead a").first(), name = await its.textContent();
  await page.getByRole("searchbox", { name: "Search people" }).fill("a");
  await its.click();
  await expect(panel(page).getByRole("heading").first()).toHaveText(name!);
  await expect(page).toHaveURL(/search=a(&|$)/);
  await expect(page).toHaveURL(/open=p\d+/);
  await expect(page.getByRole("searchbox", { name: "Search people" })).toHaveValue("a");
});

test("a press opens the row it began on when another answer comes before it is let go", async ({ page }) => {
  await world(page, { hold: 700 });
  await page.goto("/members");
  const its = page.locator(".row .lead a").nth(5), many = page.locator(".how-many"), name = await its.textContent(), before = await many.textContent();
  await page.getByRole("searchbox", { name: "Search people" }).fill(name!);
  await expect(page.locator(".table-body.old")).toBeVisible();
  await its.hover();
  await page.mouse.down();
  await expect(many).not.toHaveText(before!);
  await page.mouse.up();
  await expect(panel(page).getByRole("heading").first()).toHaveText(name!);
  // Let go, the list shows the new answer.
  await expect(page.locator(".table-body.old")).toHaveCount(0);
  await expect(many).toHaveText(await grid(page).evaluate((g) => { const n = Number(g.getAttribute("aria-rowcount")) - 1; return `${n.toLocaleString()} ${n === 1 ? "person" : "people"}`; }));
});

test("rows are chosen one by one, by a range and all that match", async ({ page }) => {
  await world(page);
  await page.goto("/owed?view=late");
  await expect(row(page, 1).locator("input")).toBeVisible();
  await row(page, 1).locator(".pick").click();
  await row(page, 5).locator(".pick").click({ modifiers: ["Shift"] });
  await expect(page.getByText("5 chosen")).toBeVisible();
  await page.getByRole("button", { name: /^Choose all/ }).click();
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Send a reminder" });
  await expect(dialog.getByRole("button", { name: /^Send to [\d,]+$/ })).toBeEnabled();
  // The button, the list and the sum speak of the same people, and whoever is left out can be looked at.
  const n = (await dialog.getByRole("button", { name: /^Send to/ }).textContent())!.replace("Send to ", "");
  await dialog.getByRole("button", { name: `Show all ${n}` }).click();
  await expect(dialog.getByRole("region", { name: "The people" }).locator("li")).toHaveCount(200);
  await dialog.getByRole("button", { name: /Reminded in the last 3 days/ }).click();
  await expect(dialog.getByRole("list", { name: "Left out" }).locator(".who-of li")).not.toHaveCount(0);
  await expect(dialog.getByText("No email, and no phone")).toBeVisible();
});

test("a reminder says how many companies are left out before it goes to people", async ({ page }) => {
  await world(page);
  const dialog = page.getByRole("dialog", { name: "Send a reminder" });
  const left = dialog.getByRole("button", { name: /^A company, and this goes to people/ });
  // With companies alone there is nobody to send it to.
  await page.goto("/owed?own=1&where=kind:any:company");
  await expect(page.locator(".how-many")).toHaveText(/^\d+ payers$/);
  const companies = (await page.locator(".how-many").textContent())!.split(" ")[0]!;
  await row(page, 1).locator(".pick").click();
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  await expect(left).toContainText("1 left out");
  await expect(dialog.getByRole("button", { name: /^Send/ })).toBeDisabled();
  // Among everybody who owes, all of them are left out and counted.
  await page.goto("/owed?view=all");
  await row(page, 1).locator(".pick").click();
  await page.getByRole("button", { name: /^Choose all/ }).click();
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  await expect(left).toContainText(`people${companies} left out`);
  await expect(dialog.getByRole("button", { name: /^Send to [\d,]+$/ })).toBeEnabled();
});

test("a press after a lost answer reminds nobody twice", async ({ page }) => {
  await world(page);
  const keys: (string | undefined)[] = [];
  await page.route("**/v1/bulk/unpaid.remind", async (r) => {
    if (r.request().postDataJSON().dry_run) return r.fallback();
    keys.push(r.request().headers()["idempotency-key"]);
    return keys.length === 1 ? r.abort() : r.fulfill({ status: 202, contentType: "application/json", body: "{}" });
  });
  await page.goto("/owed?view=late");
  await row(page, 1).locator(".pick").click();
  await row(page, 5).locator(".pick").click({ modifiers: ["Shift"] });
  await page.getByRole("button", { name: "Send a reminder" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Send a reminder" }), send = dialog.getByRole("button", { name: /^Send to/ });
  await send.click();
  await expect(dialog.getByRole("alert")).toBeVisible();
  await send.click();
  await expect(dialog).toHaveCount(0);
  expect(keys).toHaveLength(2);
  expect(keys[0]).toMatch(/^[0-9a-f-]{36}$/);
  expect(keys[1]).toBe(keys[0]);
});

test("a million rows scroll to the last, and a letter is found", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/members");
  await expect(page.getByText("About 1,000,000 people")).toBeVisible();
  await grid(page).focus();
  await page.keyboard.press("End");
  await expect(row(page, 1_000_000).locator(".lead a")).toContainText("Ziegler");
  await page.getByRole("button", { name: "Go to" }).click();
  await page.getByRole("button", { name: "M", exact: true }).click();
  await expect(page.locator(".row.hand .lead a")).toContainText(/ M\w+/);
  expect(await page.locator(".row").count()).toBeLessThan(120);
});

test("a server that cannot do things to many shows no button for it", async ({ page }) => {
  await world(page);
  // One that says nothing of them is not asked for them either.
  const asked: string[] = [];
  page.on("request", (r) => { if (/\/v1\/(bulk|views)/.test(r.url())) asked.push(r.url()); });
  await page.route("**/v1/session", (r) => { const { has: _, lists: __, ...body } = answer("GET", r.request().url(), null).body as { has: unknown; lists: unknown }; return r.fulfill({ json: body }); });
  await page.goto("/owed?own=1&search=mateo");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.locator(".pick")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Save as a view" })).toHaveCount(0);
  await page.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Print these rows" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Export these rows" })).toHaveCount(0);
  expect(asked).toEqual([]);
});

test("views are asked for only where the server keeps them", async ({ page }) => {
  await world(page);
  const asked: string[] = [];
  page.on("request", (r) => { if (r.url().includes("/v1/views")) asked.push(new URL(r.url()).searchParams.get("list")!); });
  await page.route("**/v1/session", (r) => { const body = answer("GET", r.request().url(), null).body as { lists: string[] }; return r.fulfill({ json: { ...body, lists: body.lists.filter((l) => l !== "payments") } }); });
  for (const [at, offers] of [["/payments", 0], ["/companies", 1]] as const) {
    await page.goto(at);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    await page.getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem", { name: "Export these rows" })).toHaveCount(offers);
  }
  expect(asked).toEqual(["companies"]);
});

test("the pages with a line for each club show only the saved views they can", async ({ page }) => {
  await world(page);
  const asked: string[] = [], said = { shared: false, mine: true, left_out: [], version: 1 };
  page.on("request", (r) => { if (r.url().includes("/v1/views")) asked.push(new URL(r.url()).searchParams.get("list")!); });
  await page.route("**/v1/views?*", (r) => r.fulfill({ json: [{ ...said, id: "a", name: "Payouts of mine", query: "where=to_match:empty:no&sort=-last_payout" }, { ...said, id: "b", name: "Months of mine", query: "where=not_billed:empty:no&search=tide" }] }));
  for (const [at, here, not] of [["/matching", "Payouts of mine", "Months of mine"], ["/unbilled", "Months of mine", "Payouts of mine"]] as const) {
    await page.goto(at);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    await page.getByRole("navigation", { name: "Views" }).getByRole("button").click();
    await expect(page.getByText(here)).toHaveCount(1);
    await expect(page.getByText(not)).toHaveCount(0);
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem", { name: "Export these rows" })).toHaveCount(1);
  }
  expect(new Set(asked)).toEqual(new Set(["billing/clubs"]));
});

test("what is done right after typing stays when the search comes", async ({ page }) => {
  await world(page, { role: "administrator" });
  /** Types and presses in the same moment, sooner than the search is asked for. */
  const typeAndPress = (field: string, text: string, press: string) => page.evaluate(async ([field, text, press]) => {
    const input = document.querySelector<HTMLInputElement>(field!)!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await new Promise(requestAnimationFrame);
    document.querySelector<HTMLElement>(press!)!.click();
  }, [field, text, press]);
  await page.goto("/settings/staff");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  await typeAndPress(".tool-row input[type=search]", "mo", '[aria-rowindex="2"] .lead a');
  await expect(page).toHaveURL(/search=mo/);
  await expect(page).toHaveURL(/open=/);
  await expect(panel(page)).toBeVisible();
  await page.goto("/?view=balances");
  await expect(page.getByRole("grid", { name: "Clubs" }).locator(".row").first()).toBeVisible();
  await typeAndPress("#clubs-search", "a", '.list-part [role=columnheader][data-col="owing"] button');
  await expect(page).toHaveURL(/search=a/);
  await expect(page).toHaveURL(/sort=-?owing/);
  // The numbers of the day are searched on the page itself, so that stays in its field.
  await page.goto("/");
  await expect(page.getByRole("grid", { name: "Clubs" }).locator(".row").first()).toBeVisible();
  const field = page.getByRole("searchbox", { name: "Search clubs" });
  await typeAndPress('.tool-row[aria-label="Clubs"] input[type=search]', "king", '[role=columnheader][data-col="joined"] button');
  await expect(page).toHaveURL(/sort=-?joined/);
  await expect(field).toHaveValue("king");
  const names = page.getByRole("grid", { name: "Clubs" }).locator(".row .lead a");
  await expect(names.first()).toContainText(/king/i);
  expect((await names.allTextContents()).filter((n) => !/king/i.test(n))).toEqual([]);
});

test("one of 6,000 staff is found by name, and who waits for a role is one view", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/settings/staff");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  await expect(grid(page)).toHaveAttribute("aria-rowcount", "6001");
  await page.getByRole("link", { name: "No role yet" }).click();
  await expect(row(page, 1)).toContainText("No role yet");
  const name = (await row(page, 1).locator(".lead a").textContent())!;
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toContainText("so they see nothing");
  await page.goto("/settings/staff");
  await page.getByRole("searchbox", { name: "Search people" }).fill(name);
  await expect(row(page, 1).locator(".lead a")).toHaveText(name);
});

test("coaches open on those who teach, with cover and hours beside them", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/coaches");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  const views = page.getByRole("navigation", { name: "Views" });
  await expect(views.getByRole("link")).toHaveText(["Everyone", /^Cover/, "Hours and pay"]);
  await views.getByRole("button", { name: "Views" }).click();
  const before = (await grid(page).getAttribute("aria-rowcount"))!;
  await page.getByRole("option", { name: "No longer teach" }).click();
  await expect(grid(page)).not.toHaveAttribute("aria-rowcount", before);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toContainText("No longer teaches");
});

const seen: [string, string, ((page: Page) => Promise<unknown>)?][] = [
  ["products", "/plans"], ["prices with a panel", "/prices", (p) => p.locator(".row .lead a").first().click()], ["club hours", "/settings/club-hours"],
  ["staff", "/settings/staff"], ["staff with a panel", "/settings/staff?view=waiting", (p) => p.locator(".row .lead a").first().click()], ["coaches", "/coaches"], ["coaches with a panel", "/coaches?view=runs_out", (p) => p.locator(".row .lead a").first().click()],
  ["members", "/members"], ["members with a panel", "/members?own=1&search=mateo+abara+north+shore", (p) => p.locator(".row .lead a").first().click()], ["unpaid", "/owed"],
  ["unpaid with a panel", "/owed?own=1&search=mateo+abara+north+shore", async (p) => { await p.locator(".row .lead a").first().click(); await p.getByRole("button", { name: "Take payment" }).waitFor(); }], ["who to call", "/owed?filter=person"],
];
for (const [name, path, go] of seen) for (const colorScheme of ["light", "dark"] as const) test(`${name} can be read by everybody, ${colorScheme}`, async ({ page }) => {
  await page.emulateMedia({ colorScheme });
  await world(page);
  await page.goto(path);
  await expect(page.locator(".wait, .shape")).toHaveCount(0);
  await go?.(page);
  await page.waitForTimeout(300);
  expect(await problems(page)).toEqual([]);
});

for (const path of ["/members", "/owed", "/owed?filter=person", "/plans"]) test(`nothing moves while ${path} is on its way`, async ({ page }) => {
  await page.addInitScript(() => { const w = window as unknown as { moved: number }; w.moved = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) w.moved += (e as unknown as { value: number }).value; }).observe({ type: "layout-shift", buffered: true }); });
  await world(page, { hold: 1500 });
  await page.goto(path);
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(1800);
  expect(await page.evaluate(() => (window as unknown as { moved: number }).moved)).toBeLessThan(0.02);
});

test("a page that was seen comes back at once", async ({ page }) => {
  await world(page, { hold: 1500 });
  await page.goto("/members");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible({ timeout: 20_000 });
  await page.locator(".side").getByRole("button", { name: "Billing" }).click();
  await page.locator(".side").getByRole("link", { name: "Unpaid" }).click();
  await expect(page.getByRole("heading", { name: "Unpaid" })).toBeVisible();
  const took = await page.evaluate(() => new Promise<number>((done) => {
    const from = performance.now(), look = () => (document.querySelector('[role="grid"][aria-label="Members"] .row:not(.wait)') ? done(performance.now() - from) : requestAnimationFrame(look));
    history.back();
    look();
  }));
  // Every answer is held for 1500 ms here, so what comes sooner was kept.
  expect(took).toBeLessThan(500);
});

test("the search of the top bar has a name on a phone too", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await world(page);
  await page.goto("/members");
  await expect(page.getByRole("button", { name: "Search members and pages" })).toBeVisible();
  await expect(grid(page)).toBeVisible();
  expect(await problems(page)).toEqual([]);
});

test("links from before and from the overview open the same people", async ({ page }) => {
  await world(page);
  for (const [from, to] of [["/members?standing=owes", /\/members\?view=owing$/], ["/members?standing=endless_freeze", /where=needs:any:no_end$/], ["/members?search=mateo%20abara", /own=1&search=mateo\+abara$/], ["/members?club=club-0-3", /\/members$/], ["/owed?filter=declined", /\/owed\?view=refused$/]] as const) {
    await page.goto(from);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    await expect(page).toHaveURL(to);
  }
  await expect(page.getByRole("button", { name: "Shown: Tidewater North Shore. Change" })).toBeVisible();
});

test("a row is one line, with the club in a column of its own", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await world(page);
  for (const path of ["/members", "/owed", "/owed?filter=person", "/settings/club-hours"]) {
    await page.goto(path);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    await expect(page.getByRole("columnheader", { name: "Club" })).toBeVisible();
    const rows = await page.locator(".row:not(.wait)").evaluateAll((all) => all.map((r) => [r.getBoundingClientRect().height, ...[...r.querySelectorAll("[role=gridcell]")].map((c) => (c.scrollHeight > r.clientHeight ? 1 : 0))]));
    expect(rows.length).toBeGreaterThanOrEqual(20);
    // Nothing that has to be read out is cut off.
    expect(await page.locator(".row:not(.wait) [role=gridcell]").evaluateAll((all) => all.filter((c) => /^[+$]/.test(c.textContent!) && c.scrollWidth > c.clientWidth).length)).toBe(0);
    expect(await page.locator(".table-head span span").evaluateAll((all) => all.filter((c) => c.scrollWidth > c.clientWidth).map((c) => c.textContent))).toEqual([]);
    for (const [high, ...more] of rows) expect([high, ...more.filter(Boolean)]).toEqual([36]);
  }
});

test("what a list is filtered by is seen in it", async ({ page }) => {
  await world(page);
  await page.goto("/members");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Missing" })).toHaveCount(0);
  await page.getByRole("button", { name: "Views" }).click();
  await page.getByRole("option", { name: "Something missing" }).click();
  await expect(page.getByRole("columnheader", { name: "Missing" })).toBeVisible();
});

test("four views stand in the line, and the others are found by name", async ({ page }) => {
  await world(page);
  await page.goto("/owed");
  const line = page.getByRole("navigation", { name: "Views" }), views = line.getByRole("button");
  await expect(line.getByRole("link")).toHaveText(["All", "Card declined", "No payment method", "To decide"]);
  await views.click();
  await page.getByRole("combobox", { name: "Find a view" }).fill("call");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/filter=person$/);
  // The button says where one is, also on the page of another kind.
  await expect(views).toHaveText("Views, now To call");
  await expect(views).toHaveAttribute("aria-current", "page");
  await expect(line.getByRole("link")).toHaveText(["All", "Card declined", "No payment method", "To decide"]);
  await page.goto("/members");
  await expect(line.getByRole("link")).toHaveText(["All", "Owing", "Frozen", "Leaving soon"]);
});

test("everybody has a status, and what somebody owes has a column only where one asks", async ({ page }) => {
  await world(page);
  await page.goto("/members");
  const rows = page.locator(".row:not(.wait)");
  await expect(rows.first()).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Owes" })).toHaveCount(0);
  await expect(rows.locator(".quiet", { hasText: /^Active$/ }).first()).toBeVisible();
  for (const at of ["/members?view=owing", "/members?own=1&where=owes:over:5000", "/members?sort=-owes"]) {
    await page.goto(at);
    await expect(page.getByRole("columnheader", { name: "Owes" })).toBeVisible();
    await expect(rows.locator(".late", { hasText: /^Owes$/ }).first()).toBeVisible();
  }
});

test("the panel says what is owed at which club, and takes the payment", async ({ page }) => {
  await world(page);
  await page.goto("/owed?own=1&search=mateo+abara+north+shore");
  const pages = await page.evaluate(() => history.length);
  await page.locator(".row .lead a").first().click();
  await expect(panel(page).getByText(/^Owes \$/)).toBeVisible();
  await expect(panel(page).getByText("Ask for a card")).toHaveCount(1);
  // Back leaves the list, and does not go to a page nobody saw.
  expect(await page.evaluate(() => history.length)).toBe(pages);
  await panel(page).getByRole("button", { name: "Take payment" }).click();
  await expect(page.getByRole("dialog", { name: "Take payment" })).toBeVisible();
});

test("those to call come by the hundreds as one looks further", async ({ page }) => {
  await world(page);
  await page.goto("/owed?filter=person");
  await expect(page.getByRole("status").filter({ hasText: /^[\d,]+ people/ })).toBeVisible();
  await page.locator(".row .lead a").first().click();
  await expect(panel(page).locator('a[href^="tel:"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await grid(page).focus();
  await page.keyboard.press("End");
  await expect(page.locator(".row:not(.wait)").last()).toBeVisible();
  await expect(page.locator(".row.wait")).toHaveCount(0);
});

test("a product, its price and its clubs are columns, and each kind is a view", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await world(page);
  await page.goto("/plans/pack");
  await expect(page).toHaveURL(/\/plans\?view=pack$/);
  await expect(page.getByRole("button", { name: "Add a session pack" })).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Views" }).getByRole("link")).toHaveText(["Plans", "Session packs", "Services", "All"]);
  for (const [path, heads] of [["/plans", ["Name", "Price", "Clubs", "Members", "Billed a month"]], ["/plans?view=all", ["Name", "Type", "Price", "Clubs", "Last change"]], ["/prices/all", ["Product", "Price", "Clubs", "Status"]]] as const) {
    await page.goto(path);
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    for (const name of heads) await expect(page.getByRole("columnheader", { name, exact: true })).toBeVisible();
    expect(await page.locator(".row:not(.wait)").count()).toBeGreaterThanOrEqual(20);
  }
  await page.goto("/plans");
  await expect(page.locator(".how-many")).toHaveText(/ plans$/);
  await page.goto("/plans?view=all");
  await expect(page.locator(".how-many")).toHaveText(/ products$/);
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Members", exact: true })).toHaveCount(0);
  await page.goto("/prices/all");
  // What is over is only there for somebody who asks for it.
  await expect(page.getByRole("status").filter({ hasText: /prices$/ })).toBeVisible();
  const usual = await page.getByRole("status").filter({ hasText: /prices$/ }).textContent();
  await page.goto("/prices/all?own=1&where=state:any:gone");
  await expect(page.locator(".row:not(.wait)").first()).toContainText("Not offered any more");
  expect(await page.getByRole("status").filter({ hasText: /prices$/ }).textContent()).not.toBe(usual);
});

test("an empty list has one button for the first of it", async ({ page }) => {
  await world(page);
  await page.goto("/discounts");
  const add = page.getByRole("button", { name: "Add a discount", exact: true });
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(add).toHaveCount(1);
  await page.route((url) => url.pathname === "/v1/content/page", (route) => route.fulfill({ json: { rows: [], next: null, total: { count: 0, exact: true } } }));
  await page.reload();
  await expect(page.locator(".state").getByRole("heading", { name: "No discounts yet" })).toBeVisible();
  await expect(page.locator(".state").getByRole("button", { name: "Add a discount" })).toBeVisible();
  await expect(add).toHaveCount(1);
});

test("one holiday is set for several clubs at once", async ({ page }) => {
  await world(page);
  const sent: Record<string, unknown>[] = [];
  await page.route("**/v1/bulk/club-hours.day", (r) => { const body = r.request().postDataJSON(); if (!body.dry_run) sent.push(body); return r.fallback(); });
  await page.goto("/settings/club-hours");
  await expect(row(page, 1).locator("input")).toBeVisible();
  await row(page, 1).locator(".pick").click();
  await row(page, 12).locator(".pick").click({ modifiers: ["Shift"] });
  await page.getByRole("button", { name: "Set a different day" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Set a different day" });
  await dialog.getByLabel("Day", { exact: true }).fill("1/1/2027");
  await dialog.getByLabel("Day", { exact: true }).press("Tab");
  // The club without hours is left out, and the button counts the others.
  await expect(dialog.getByText("No hours yet")).toBeVisible();
  await dialog.getByRole("button", { name: "Set for 11 clubs" }).click();
  await expect(dialog).toHaveCount(0);
  expect(sent.map((s) => s.set)).toEqual([{ on: "2027-01-01", closed: true, why: null }]);
});

for (const all of [false, true]) test(`work on ${all ? "all rows that match" : "chosen rows"} waits for a fresh sign in, and then goes out once`, async ({ page }) => {
  await world(page);
  let proved = false;
  const sent: { key?: string; body: unknown; done: boolean }[] = [];
  await page.route("**/v1/bulk/club-hours.day", (r) => {
    const body = r.request().postDataJSON();
    if (body.dry_run) return r.fallback();
    sent.push({ key: r.request().headers()["idempotency-key"], body, done: proved });
    return proved ? r.fallback() : r.fulfill({ status: 403, contentType: "application/problem+json", body: JSON.stringify({ type: "prove_again", detail: "Sign in again to do this." }) });
  });
  await page.goto("/settings/club-hours");
  await row(page, 1).locator(".pick").click();
  if (all) await page.getByRole("button", { name: /^Choose all/ }).click();
  else await row(page, 3).locator(".pick").click();
  const chosen = page.getByRole("region", { name: "Chosen rows" }).getByRole("status"), before = await chosen.textContent();
  await page.getByRole("button", { name: "Set a different day" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Set a different day" }), box = page.getByRole("dialog").filter({ hasNotText: "Set a different day" });
  await dialog.getByLabel("Day", { exact: true }).fill("1/1/2027");
  await dialog.getByLabel("Day", { exact: true }).press("Tab");
  const go = dialog.getByRole("button", { name: /^Set for/ });
  await go.click();
  await expect(box).toBeVisible();
  // Whoever closes it has changed nothing, and has the same rows chosen.
  await page.keyboard.press("Escape");
  await expect(box).toHaveCount(0);
  await expect(dialog.getByText("Nothing was changed. This needs a fresh sign in.")).toBeVisible();
  await expect(chosen).toHaveText(before!);
  expect(sent).toHaveLength(1);
  await go.click();
  await expect(box).toBeVisible();
  proved = true;
  await page.evaluate(() => { const c = new BroadcastChannel("harbor-sign-in"); c.postMessage("again"); c.close(); });
  await expect(dialog).toHaveCount(0);
  expect(sent.filter((s) => s.done)).toHaveLength(1);
  expect(sent).toHaveLength(3);
  expect(sent[0]!.key).toBeTruthy();
  for (const s of sent) expect([s.key, s.body]).toEqual([sent[0]!.key, sent[0]!.body]);
  expect(Object.keys((sent[0]!.body as { select: object }).select).includes("except")).toBe(all);
});

test("a view with nothing in it says so, and only a search or a filter can be cleared", async ({ page }) => {
  await world(page);
  await page.route((url) => url.pathname === "/v1/club-hours/page", (r) => r.fulfill({ json: { rows: [], next: null, total: { count: 0, exact: true } } }));
  await page.goto("/settings/club-hours?view=missing");
  const clear = page.getByRole("button", { name: "Clear search and filters" });
  await expect(page.locator(".state").getByRole("heading", { name: "No club is missing its hours" })).toBeVisible();
  await expect(clear).toHaveCount(0);
  await page.getByRole("searchbox", { name: "Search clubs" }).fill("harbour");
  await expect(page.locator(".state").getByRole("heading", { name: "No clubs match" })).toBeVisible();
  await clear.click();
  // The view stays, and only what was typed is gone.
  await expect(page.locator(".state").getByRole("heading", { name: "No club is missing its hours" })).toBeVisible();
  await expect(clear).toHaveCount(0);
  // One without words of its own.
  await page.route((url) => url.pathname === "/v1/invoices/page", (r) => r.fulfill({ json: { rows: [], next: null, total: { count: 0, exact: true } } }));
  await page.goto("/invoices?view=written_off");
  await expect(page.locator(".state").getByRole("heading", { name: "No invoices here" })).toBeVisible();
  await expect(clear).toHaveCount(0);
});

test("prices are one row a product, and the clubs without one are named", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await world(page);
  await page.goto("/prices");
  for (const name of ["Product", "Lowest", "Highest", "Prices", "Clubs", "Clubs without a price", "Next change"]) await expect(page.getByRole("columnheader", { name, exact: true })).toBeVisible();
  await page.getByRole("link", { name: "Without a price", exact: true }).click();
  const first = page.locator(".row:not(.wait)").first();
  await expect(first.locator(".problem")).toBeVisible();
  // The view says it already, so no filter stands there, and its column is in sight beside the panel.
  await expect(page.getByRole("button", { name: "Remove Clubs without a price" })).toHaveCount(0);
  const heads = (await page.getByRole("columnheader").allTextContents()).map((t) => t.trim());
  expect(heads.slice(0, 3)).toEqual([expect.stringMatching(/^Product/), "Sold at", expect.stringMatching(/^Clubs without a price/)]);
  const missing = Number(await first.locator(".problem").textContent());
  await first.locator(".lead a").click();
  const panel = page.locator(".panel"), clubs = panel.locator(".at-clubs li");
  await expect(clubs.filter({ hasText: "No price" })).toHaveCount(missing);
  await expect(clubs.first()).toContainText("No price");
  expect(await panel.locator(".at-clubs li > :first-child").evaluateAll((all) => all.filter((e) => e.scrollWidth > e.clientWidth + 1).length)).toBe(0);
  const all = await clubs.count();
  await panel.getByLabel("Find a club").fill("lakeside");
  await expect(clubs).not.toHaveCount(all);
  for (const c of await clubs.allTextContents()) expect(c).toContain("Lakeside");
  await panel.getByLabel("Find a club").fill("");
  await panel.getByRole("button", { name: /^Add a price for / }).first().click();
  await expect(page.getByRole("dialog", { name: "Add a price" })).toBeVisible();
  await expect(page.getByRole("dialog").getByLabel("Price")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "All prices" }).click();
  await expect(page.getByRole("columnheader", { name: "Status", exact: true })).toBeVisible();
  await page.getByRole("link", { name: "By product" }).click();
  await expect(page.getByRole("columnheader", { name: "Lowest", exact: true })).toBeVisible();
});

test("what is for every club stands above what is for some of them", async ({ page }) => {
  await world(page);
  for (const path of ["/rules", "/kept"]) {
    await page.goto(path);
    await expect(page.locator(".row:not(.wait)").first()).toContainText("All clubs");
  }
});

test("every kind of rule has a list of its own, and what rules name opens from the menu beside it", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/rules");
  const views = page.getByRole("navigation", { name: "Views" }), head = (name: string) => page.getByRole("columnheader", { name, exact: true });
  await expect(views.getByRole("link")).toHaveText(["Freezes", "Changing plan", "Leaving", "Exceptions"]);
  for (const name of ["Kind", "Plans", "Limit in a year", "Fee", "Status", "In review", "Last change"]) await expect(head(name)).toBeVisible();
  await expect(page.locator(".how-many")).toHaveText(/^300 rules$/);
  await expect(page.getByRole("button", { name: "Add a freeze rule" })).toBeVisible();
  const asked = page.waitForRequest((r) => r.url().includes("/v1/rules/page") && r.url().includes("sort=-days_a_year"));
  await head("Limit in a year").getByRole("button").first().click();
  await head("Limit in a year").getByRole("button").first().click();
  await asked;
  await views.getByRole("link", { name: "Leaving" }).click();
  await expect(head("Leaving early")).toBeVisible();
  await page.locator(".right-tools").getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Reasons" }).click();
  await expect(page.locator(".row:not(.wait)").first()).toContainText("Health");
  await expect(page.getByRole("button", { name: "Add a reason" })).toBeVisible();
  await page.goto("/rules/cancel_policy");
  await expect(page).toHaveURL(/\/rules\?view=cancel_policy$/);
  expect(await problems(page)).toEqual([]);
});

test("a second press on the head of a column counts, however fast it comes", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/rules");
  const head = page.getByRole("columnheader", { name: "Limit in a year", exact: true }), press = (times: number) => head.getByRole("button").first().evaluate((b: HTMLElement, n) => { for (let i = 0; i < n; i++) b.click(); }, times);
  await press(2);
  await expect(page).toHaveURL(/sort=-days_a_year/);
  await expect(head).toHaveAttribute("aria-sort", "descending");
  await press(1);
  await expect(head).toHaveAttribute("aria-sort", "ascending");
  await press(2);
  await expect(page).toHaveURL(/sort=days_a_year/);
  // Another view begins with its own order, and a press goes by that one.
  await page.getByRole("navigation", { name: "Views" }).getByRole("link", { name: "Leaving" }).click();
  await expect(head).toHaveCount(0);
  await page.getByRole("columnheader", { name: "Last change", exact: true }).getByRole("button").first().click();
  await expect(page).toHaveURL(/sort=-?[a-z_]+$/);
});

test("the panel of a club shows its whole week, and sets hours where there are none", async ({ page }) => {
  await world(page);
  await page.goto("/settings/club-hours");
  await expect(page.getByRole("button", { name: "Add club hours" })).toHaveCount(0);
  await row(page, 1).locator(".lead a").click();
  const panel = page.locator(".panel");
  for (const day of ["Monday", "Sunday"]) await expect(panel.getByText(day, { exact: true }).first()).toBeVisible();
  await expect(panel.getByText("New Year's Day")).toBeVisible();
  await expect(panel.getByRole("link", { name: "Edit hours" })).toBeVisible();
  await page.getByRole("link", { name: "Not set", exact: true }).click();
  await expect(row(page, 1)).toContainText("Not set");
  await row(page, 1).locator(".lead a").click();
  await panel.getByRole("button", { name: "Set hours" }).click();
  await expect(page.getByRole("dialog", { name: "Add club hours" })).toBeVisible();
});

test("every line of the overview leads to the list with its filter on, and to as many people as it says", async ({ page }) => {
  for (const at of [undefined, "club-0-3"]) {
    await world(page, { role: "administrator", at });
    await page.goto("/");
    const lines = page.getByRole("list", { name: "Needs attention" }).locator('a:is([href^="/members"], [href^="/owed"])');
    await expect(lines.first()).toContainText(at ? /payers? owes? money/ : "payers owe money");
    await page.getByRole("button", { name: /^Show all \d+$/ }).click();
    const said = await lines.evaluateAll((all) => all.map((a) => ({ to: a.getAttribute("href")!, n: a.querySelector("b")!.textContent! })));
    expect(said.length).toBeGreaterThan(at ? 2 : 5);
    for (const { to, n } of said) {
      expect(n).not.toBe("0");
      await page.goto(to);
      await expect(page.locator(".how-many"), to).toHaveText(new RegExp(`^${n} (person|people|payers?)$`));
    }
  }
});

test("the overview says what is overdue at each club, and each row opens that club", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await world(page, { role: "administrator" });
  await page.goto("/?view=balances");
  const table = page.getByRole("grid", { name: "Clubs" });
  await expect(table.getByRole("columnheader", { name: "Overdue" })).toContainText("USD first");
  const amounts = await table.locator('.row [data-col="overdue"] span[title^="$"]').evaluateAll((all) => all.map((a) => [a.textContent!, a.getAttribute("title")!]));
  expect(amounts).toHaveLength(25);
  const minor = amounts.map(([, full]) => Number(full!.replace(/[^\d]/g, "")));
  expect(minor).toEqual([...minor].sort((a, b) => b - a));
  for (const [short, full] of amounts) { expect(short).toMatch(/^\$[\d,]+$/); expect(full).toMatch(/^\$[\d,]+\.\d\d$/); }
  // Money that is open in Harbor is there, also where the other system bills some of the members or all of them.
  const some = table.locator('.row [data-col="overdue"]').filter({ hasText: "Some members" });
  await expect(some).toHaveCount(1);
  await expect(some).toContainText("$99,200");
  await expect(table.locator('.row [data-col="overdue"]').nth(1)).toHaveText("$98,100");
  await expect(table.locator('.row [data-col="monthly"]').nth(1)).toHaveText("Billed in your other system");
  const [amount, words] = await some.locator(".worded > *").evaluateAll((all) => all.map((e) => e.getBoundingClientRect()));
  expect(words!.top).toBeGreaterThanOrEqual(amount!.bottom - 2);
  expect((await table.locator(".row").first().boundingBox())!.height).toBe(36);
  await expect(some.locator(".worded")).toHaveAttribute("title", /^Harbor bills some members of this club\./);
  // The words fit in the column of what is billed as well.
  expect(await table.locator('.row [data-col="monthly"] .quiet').first().evaluate((e) => e.scrollWidth <= e.parentElement!.clientWidth)).toBe(true);
  // The last page has the currency that few clubs use, and after it the clubs that Harbor does not bill.
  await page.goto("/?view=balances&page=10");
  const last = table.locator(".row");
  await expect(last.nth(-3).locator('[data-col="overdue"]')).toContainText("€");
  for (const says of ["Billed in your other system", "Billing not set"]) {
    const row = last.filter({ hasText: says });
    await expect(row).toHaveCount(1);
    await expect(row).not.toContainText(/[$€£]/);
    await expect(row.locator('[data-col="monthly"]')).toHaveText("");
    expect(await row.locator('[data-col="overdue"] .quiet').evaluate((e) => e.scrollWidth <= e.parentElement!.clientWidth)).toBe(true);
  }
  // On a phone the words stand below the name, which is there whole.
  const wide = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 900 });
  const phone = last.filter({ hasText: "Billing not set" });
  await expect(phone).toHaveCount(1);
  expect(await phone.locator(".lead a").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  // A laptop has no room for the frozen ones.
  await page.setViewportSize({ width: 1440, height: wide.height });
  await page.goto("/?view=balances");
  const first = table.locator(".row").first(), frozen = (await first.locator('[data-col="frozen"]').textContent())!;
  await first.locator('[data-col="frozen"] a').click();
  await expect(page).toHaveURL(/\/members\?view=frozen$/);
  await expect(page.locator(".how-many")).toHaveText(`${frozen} people`);
  await page.goto("/?view=balances");
  await page.getByRole("button", { name: /^Shown: / }).click();
  await page.getByRole("option", { name: /^All/ }).first().click();
  // The first two are set by hand in the invented answers, and nobody stands behind their numbers.
  const another = table.locator(".row").nth(2).locator(".lead a"), its = (await another.textContent())!;
  await another.click();
  await expect(page.getByRole("button", { name: `Shown: ${its}. Change` })).toBeVisible();
  // One club has its numbers and no table, and each number opens exactly those it counts.
  await expect(page.getByRole("list", { name: "Balances" }).locator("li")).toHaveCount(6);
  await expect(table).toHaveCount(0);
  for (const name of ["Payers who owe", "No payment method", "Frozen"]) {
    await page.goto("/?view=balances");
    const its = page.getByRole("list", { name: "Balances" }).getByRole("link", { name }), n = (await its.locator("b").textContent())!;
    await its.click();
    await expect(page.locator(".how-many")).toHaveText(new RegExp(`^${n} (person|people|payers?)$`));
  }
});

test("a sum that takes long comes after the rows, and is never shown as nothing", async ({ page }) => {
  await world(page, { role: "administrator" });
  let answer = "sums", go = () => {};
  const until = new Promise<void>((ok) => { go = ok; });
  await page.route((u) => u.searchParams.get("only") === "sums", async (r) => { await until; return answer === "none" ? r.fulfill({ json: { rows: [], next: null, prev: null, total: null, sums_later: false } }) : answer === "failed" ? r.fulfill({ status: 500, json: {} }) : r.fallback(); });
  await page.goto("/invoices?view=paid");
  const foot = page.locator(".table-foot");
  await expect(row(page, 1)).toContainText("TW-");
  await expect(foot).toContainText(/^[\d,]+ invoices, total:Adding up$/);
  const tall = (await foot.boundingBox())!.height;
  go();
  await expect(foot).toContainText(/total:\$[\d,.]+£/);
  expect((await foot.boundingBox())!.height).toBe(tall);
  await expect(foot.locator("[aria-live]")).toHaveText(/^\$[\d,.]+£[\d,.]+CA\$[\d,.]+€[\d,.]+$/);
  await page.setViewportSize({ width: 1024, height: 800 });
  expect((await foot.boundingBox())!.height).toBe(tall);
  answer = "failed";
  await page.goto("/invoices?view=paid");
  await expect(foot).toContainText(/total:Not added up\. Try again$/, { timeout: 60_000 });
  expect((await foot.boundingBox())!.height).toBe(tall);
  answer = "none";
  await foot.getByRole("button", { name: "Try again" }).click();
  await expect(foot).toContainText(/total:Too many to add up\. Filter the list for a sum\.$/);
  expect((await foot.boundingBox())!.height).toBe(tall);
  // Beside an open person there is even less room.
  await page.goto("/owed");
  await expect(foot).toContainText(/owe:\$[\d,.]+£[\d,.]+CA\$[\d,.]+€[\d,.]+$/);
  await row(page, 1).locator(".lead a").click();
  await expect(panel(page)).toBeVisible();
  expect((await foot.boundingBox())!.height).toBe(tall);
});

const shown = (page: Page) => page.getByRole("button", { name: /^Shown: / });
for (const width of [1440, 390]) test(`a region is chosen at the top and holds for the overview and the lists, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page, { role: "administrator" });
  // The Northeast lies in the East, which has one club of its own.
  await page.route("**/v1/regions", (r) => r.fulfill({ json: [{ id: "region-0", name: "Northeast", inside: "region-9", clubs: regionRows[0]!.clubs.slice(1) }, { id: "region-9", name: "East", inside: null, clubs: regionRows[0]!.clubs.slice(0, 1) }] }));
  const asked: string[] = [];
  page.on("request", (r) => { const u = new URL(r.url()); if (/\/(overview|unusual|clubs\/page|people\/page)$/.test(u.pathname)) asked.push(u.searchParams.get("scope") ?? "every club"); });
  await page.goto("/");
  await shown(page).click();
  await expect(page.getByRole("option", { name: /^Northeast/ })).toContainText(`${regionRows[0]!.clubs.length - 1} clubs, in East`);
  await expect(page.getByRole("option", { name: /^East/ })).toContainText(`${regionRows[0]!.clubs.length} clubs`);
  expect(await problems(page)).toEqual([]);
  asked.length = 0;
  await page.getByRole("option", { name: /^Northeast/ }).click();
  await expect(shown(page)).toHaveAccessibleName("Shown: Northeast. Change");
  await expect(page.locator(".how-many").first()).toHaveText(`${regionRows[0]!.clubs.length} clubs`);
  await page.goto("/members");
  await expect(row(page, 0)).toBeVisible();
  await expect(shown(page)).toHaveAccessibleName("Shown: Northeast. Change");
  // Nothing asks about every club while the regions are on their way.
  expect([...new Set(asked)]).toEqual(["region:region-0"]);
});

test("a page that cannot show a region says so and offers none", async ({ page }) => {
  await world(page, { role: "administrator", at: "region-0" });
  await page.goto("/coaches/cover");
  await expect(shown(page)).toHaveAccessibleName(`Shown: All ${clubs.length} clubs. Change`);
  await shown(page).click();
  await expect(page.getByRole("option").first()).toBeVisible();
  await expect(page.getByRole("option", { name: /^Northeast/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.goto("/members");
  await expect(shown(page)).toHaveAccessibleName("Shown: Northeast. Change");
});

test("an overdue invoice says for how long, and the foot what is not paid", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/invoices?view=overdue");
  await expect(row(page, 1)).toContainText(/\d+ days overdue/);
  const days = await page.locator('.row [data-col="status"]').evaluateAll((all) => all.map((c) => parseInt(c.textContent!, 10)));
  expect(days).toEqual([...days].sort((a, b) => b - a));
  await expect(page.getByRole("columnheader", { name: "Due" })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Date" })).toHaveCount(0);
  const foot = page.locator(".table-foot");
  await expect(foot).toContainText(/^[\d,]+ invoices, not paid:\$[\d,.]+£[\d,.]+CA\$[\d,.]+€[\d,.]+$/);
  await page.goto("/invoices?view=paid");
  await expect(foot).toContainText(/^[\d,]+ invoices, total:\$/);
  await page.goto("/invoices?view=written_off");
  await expect(row(page, 1)).toContainText("Written off");
  await expect(page.locator('.row [data-col="status"]', { hasText: "Written off, $29.00 paid" }).first()).toBeVisible();
  await page.goto("/invoices");
  await expect(foot).toContainText(/^200,000 invoices, not paid:\$/);
  await expect(page.locator(".how-many")).toHaveText("200,000 invoices");
  const numbers = await page.locator(".row .lead a").allTextContents();
  expect(numbers).toEqual([...numbers].sort().reverse());
  // Pressing a row opens the invoice, and pressing who pays opens them.
  await row(page, 1).locator("a.who").click();
  await expect(page).toHaveURL(/\/members\/p\d+\/payments$/);
});

test("nothing in a column is cut, and every table ends at its right edge", async ({ page }) => {
  await world(page, { role: "administrator" });
  for (const path of ["/", "/?view=balances", "/members", "/owed", "/invoices?view=overdue", "/companies", "/settings/clubs", "/settings/roles", "/coaches/pay", "/billing"]) for (const width of [1440, 2560]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(path);
    await expect(page.locator(".row:not(.wait)").nth(5)).toBeVisible();
    await page.waitForTimeout(200);
    expect(await page.locator(".row:not(.wait)").first().evaluate((r) => r.closest(".table")!.getBoundingClientRect().right - Math.max(...[...r.children].map((c) => c.getBoundingClientRect().right))), `${path} at ${width}`).toBeLessThanOrEqual(width === 1440 ? 20 : 17);
    expect(await page.locator(".row:not(.wait) > span, .row:not(.wait) .lead a").evaluateAll((all) => all.filter((c) => c.scrollWidth > c.clientWidth + 1).map((c) => c.textContent)), `${path} at ${width}`).toEqual([]);
    expect(await page.locator(".row:not(.wait) .lead").first().evaluate((c) => c.clientWidth / c.closest(".table")!.clientWidth), path).toBeLessThan(0.3);
  }
});

test("without the billing nobody is told what is missing about money", async ({ page }) => {
  await world(page, { role: "front-desk" });
  await page.goto("/members?view=missing");
  await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
  await expect(page.getByText("Payment method", { exact: true })).toHaveCount(0);
});

test("who owes stands by currency, with the sums in one line below", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/owed");
  await expect(page.getByRole("columnheader", { name: "Owes" })).toContainText("USD first");
  const foot = page.locator(".table-foot"), many = page.locator(".how-many");
  await expect(foot).toContainText(/^[\d,]+ payers owe:\$[\d,.]+£[\d,.]+CA\$[\d,.]+€[\d,.]+$/);
  // The same number above and below.
  expect(await many.textContent()).toBe((await foot.textContent())!.split(" owe:")[0]);
  expect((await foot.boundingBox())!.height).toBeLessThan(48);
  expect(await page.locator('.row [data-col="owes"]').evaluateAll((all) => all.every((c) => c.textContent!.startsWith("$")))).toBe(true);
  await expect(page.getByRole("button", { name: "Go to" })).toHaveCount(0);
  await page.getByRole("columnheader", { name: "Owes" }).getByRole("button").click();
  await expect(page.getByRole("columnheader", { name: "Owes" })).toContainText("EUR first");
  await expect(row(page, 1).locator('[data-col="owes"]')).toContainText("€");
});

test("what a role can do is on one screen", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/settings/roles/role-finance");
  await expect(page.getByRole("heading", { name: "Can do 7 of 31" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Save role" })).toBeInViewport({ ratio: 1 });
  expect(await problems(page)).toEqual([]);
  await page.getByRole("group", { name: "Members", exact: true }).getByRole("checkbox", { name: "Edit" }).check();
  await expect(page.getByRole("heading", { name: "Can do 8 of 31" })).toBeVisible();
  await expect(page.getByText("Edit members", { exact: true })).toBeVisible();
  await page.goto("/settings/roles/compare?roles=role-manager,role-desk,role-finance,role-sales");
  await expect(page.getByRole("table").getByRole("columnheader")).toHaveCount(4);
  await expect(page.getByRole("row", { name: /^See members and contact details/ })).toHaveCount(0);
  await page.getByRole("checkbox", { name: "Also show what they have in common" }).check();
  await expect(page.getByRole("row", { name: /^See members and contact details/ })).toBeVisible();
});

test("a right to change brings what has to be seen with it, and a role from before says what it lacks", async ({ page }) => {
  await world(page, { role: "administrator" });
  let sent: string[] = [];
  await page.route("**/v1/roles", async (route) => {
    const said = answer("GET", route.request().url(), null, "administrator").body as { roles: { id: string; permissions: string[] }[] };
    const roles = said.roles.map((r) => (r.id === "role-care" ? { ...r, permissions: ["memberships.write"] } : r));
    await route.fulfill({ json: { ...said, roles } });
  });
  await page.route("**/v1/roles/role-care", async (route) => { sent = route.request().postDataJSON().permissions; await route.fulfill({ json: { id: "role-care", permissions: sent } }); });
  const group = (name: string) => page.getByRole("group", { name, exact: true }), tick = (name: string, right: string) => group(name).getByRole("checkbox", { name: new RegExp(`^${right}`) });

  await page.goto("/settings/roles/new");
  await tick("Members", "Edit").check();
  await expect(tick("Members", "See")).toBeChecked();
  await expect(tick("Members", "See")).toBeDisabled();
  await expect(group("Members")).toContainText("Needed for: Edit members");
  await tick("Members", "Edit").uncheck();
  await expect(tick("Members", "See")).toBeChecked();
  await expect(tick("Members", "See")).toBeEnabled();

  await page.goto("/settings/roles/role-care");
  await expect(page.getByRole("note")).toContainText("This role can change things it cannot see, so some pages and previews are refused.");
  await expect(page.getByRole("note").getByRole("listitem")).toContainText("is missing. It is needed for:");
  await expect(tick("Memberships", "See")).toBeChecked();
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await problems(page), `${width}`).toEqual([]);
    await page.screenshot({ path: `shots/role-from-before-${width}.png`, fullPage: true });
  }
  await page.getByRole("button", { name: "Save role" }).click();
  await expect.poll(() => [...sent].sort()).toEqual(["memberships.read", "memberships.write"]);
});

test("a key that can only add says what it cannot see, and nothing is added to it", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/settings/keys/new");
  const members = page.getByRole("group", { name: "Members", exact: true });
  await members.getByRole("checkbox", { name: "Edit" }).check();
  const unseen = members.getByText("This key can add people but not see them."), see = members.getByRole("checkbox", { name: /^See/ });
  await expect(unseen).toBeVisible();
  await expect(see).not.toBeChecked();
  await see.check();
  await expect(unseen).toHaveCount(0);
  await see.uncheck();
  await expect(unseen).toBeVisible();
  const desk = page.getByRole("group", { name: "Front desk", exact: true }), lists = desk.getByText("This key can add a door but not see the desks or what they sell.");
  await desk.getByRole("checkbox", { name: /^Doors/ }).check();
  await expect(lists).toBeVisible();
  await desk.getByRole("checkbox", { name: /^Desk/ }).check();
  await expect(lists).toHaveCount(0);
  await desk.getByRole("checkbox", { name: /^Desk/ }).uncheck();
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await problems(page), `${width}`).toEqual([]);
    await page.screenshot({ path: `shots/key-unseen-${width}.png`, fullPage: true });
  }
});

test("a key takes its rights from the same table, and a long list of clubs is searched", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/settings/keys/new");
  await expect(page.getByRole("heading", { name: "Can do 1 of 24" })).toBeVisible();
  const members = page.getByRole("group", { name: "Members", exact: true });
  await expect(members.getByText("Sensitive. Edit members")).toBeVisible();
  await expect(page.getByRole("group", { name: "Memberships", exact: true }).getByRole("checkbox")).toHaveCount(1);
  await members.getByRole("checkbox", { name: "Edit" }).check();
  await expect(page.getByRole("heading", { name: "Can do 2 of 24" })).toBeVisible();
  await expect(page.locator("main input[type=checkbox]")).toHaveCount(25);
  const clubs = page.getByRole("button", { name: "At these clubs" });
  await clubs.click();
  await page.keyboard.type("quayside");
  await page.getByRole("option", { name: "Tidewater Quayside", exact: true }).click();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(clubs).toHaveText("Tidewater Harbour, Tidewater Quayside");
  expect(await problems(page)).toEqual([]);
});

test("the switch says how to see the clubs it leaves out", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/");
  await page.getByRole("button", { name: /^Shown: / }).click();
  const foot = page.locator(".finder-end"), find = page.getByRole("combobox", { name: /^Find: / });
  await expect(foot).toHaveText("Type to see others");
  await find.fill("tidewater");
  await expect(foot).toHaveText("Type more to see others");
  await find.fill("quayside");
  await expect(foot).toHaveCount(0);
});

test("a tick stands on the middle of the first line of its words", async ({ page }) => {
  await world(page, { role: "administrator" });
  for (const width of [1440, 390]) for (const path of ["/settings/roles/role-finance", "/settings/keys/new"]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(path);
    await expect(page.locator("label > input[type=checkbox]").nth(9)).toBeVisible();
    const off = await page.locator("label > input[type=checkbox]").evaluateAll((all) => all.map((tick) => {
      const box = tick.getBoundingClientRect(), words = document.createRange(), text = document.createTreeWalker(tick.parentElement!, NodeFilter.SHOW_TEXT);
      words.selectNodeContents(text.nextNode()!);
      const line = [...words.getClientRects()].find((r) => r.width > 0)!;
      return Math.abs(box.top + box.height / 2 - line.top - line.height / 2);
    }));
    expect(Math.max(...off), `${path} at ${width}`).toBeLessThanOrEqual(1);
  }
});

test("four roles are compared side by side at 1024", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await world(page, { role: "administrator" });
  await page.goto("/settings/roles/compare?roles=role-manager,role-desk,role-finance,role-sales");
  await expect(page.getByRole("columnheader", { name: "Membership adviser" })).toBeInViewport({ ratio: 1 });
});

for (const width of [1440, 900]) test(`the columns of a list are chosen in short rows, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page);
  await page.goto("/members");
  await page.getByRole("button", { name: "Columns" }).click();
  const rows = page.getByRole("dialog", { name: "Columns" }).getByRole("listitem");
  await expect(rows.first()).toBeVisible();
  const seen = await rows.evaluateAll((all) => all.map((li) => {
    const middle = (e: Element) => { const box = e.getBoundingClientRect(); return box.top + box.height / 2; };
    return { name: li.textContent, high: li.getBoundingClientRect().height, off: Math.max(...[...li.querySelectorAll("button")].map((b) => Math.abs(middle(b) - middle(li.querySelector("label")!)))) };
  }));
  expect(seen.length).toBeGreaterThan(5);
  for (const li of seen) {
    expect(li.high, `the height of ${li.name}`).toBeLessThanOrEqual(40);
    expect(li.off, `the buttons beside ${li.name}`).toBeLessThanOrEqual(2);
  }
});

test("a phone, which shows a list without columns, offers none to choose", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await world(page);
  await page.goto("/members");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  await expect(page.getByRole("button", { name: "Columns" })).toBeHidden();
});

test("at 1024 the money is in view, and a column that had no room comes back when it is chosen", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await world(page, { role: "administrator" });
  const beyond = () => page.locator(".table").first().evaluate((t) => t.scrollWidth - t.clientWidth);
  for (const [path, name, gone] of [["/?view=balances", "Memberships a month", "Frozen"], ["/billing", "Total", "Payers"], ["/companies", "Memberships paid for", "Email"], ["/owed", "Owes", "Phone"]] as const) {
    await page.goto(path);
    await expect(row(page, 1).locator(".lead a")).toBeVisible();
    await expect(page.getByRole("columnheader", { name }), path).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole("columnheader", { name: gone }), path).toHaveCount(0);
    await expect.poll(beyond, path).toBeLessThanOrEqual(0);
    await expect(page.getByRole("button", { name: "Columns" }), path).toBeVisible();
  }
  await page.getByRole("button", { name: "Columns" }).click();
  const box = page.getByRole("dialog", { name: "Columns" }).getByRole("checkbox", { name: "Phone" });
  await expect(box).not.toBeChecked();
  await box.check();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("columnheader", { name: "Phone" })).toHaveCount(1);
  // The name stays where it is while the rest goes by.
  await page.setViewportSize({ width: 900, height: 900 });
  await expect.poll(beyond).toBeGreaterThan(50);
  const lead = page.locator(".row:not(.wait) .lead").first(), left = (await lead.boundingBox())!.x;
  await page.locator(".table").first().evaluate((t) => { t.scrollLeft = 150; });
  await expect.poll(() => page.locator(".table").first().evaluate((t) => t.scrollLeft)).toBeGreaterThan(50);
  expect((await lead.boundingBox())!.x).toBe(left);
  await page.reload();
  await expect(page.getByRole("columnheader", { name: "Phone" })).toHaveCount(1);
});

test("the billing runs show the number they are ordered by", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/billing");
  await expect(row(page, 1).locator(".lead a")).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "Waiting" })).toHaveAttribute("aria-sort", "descending");
  const seen = await page.locator('.row:not(.wait) [data-col="waits"]').evaluateAll((all) => all.map((c) => Number(c.textContent!.replace(/\D/g, ""))));
  expect(seen.length).toBeGreaterThan(10);
  expect(seen).toEqual([...seen].sort((a, b) => b - a));
});

test("whatever a club waits for has its words, also where only that waits", async ({ page }) => {
  // What the server adds up, so that a kind it learns later is missed here first.
  const sum = readFileSync(new URL("../../../crates/harbor-server/src/billing/overview.rs", import.meta.url), "utf8").match(/const WAITS: &str = "(.+)";/)![1]!;
  const kinds = [...sum.matchAll(/w\.(\w+)/g)].map((m) => m[1]!), none = Object.fromEntries(kinds.map((k) => [k, 0]));
  expect(kinds.length).toBeGreaterThan(7);
  await world(page, { role: "administrator" });
  await page.route((url) => url.pathname === "/v1/billing/clubs/page", (route) => {
    const run = { id: "run-1", kind: "bill", period_start: "2026-12-01", period_end: "2026-12-31", state: "done", currency: "USD", total_minor: 90_000, payers: 12, left_over: 0 };
    const rows = kinds.map((kind, n) => ({ id: `club-${n}`, name: `Only ${kind}`, currency: "USD", ...none, [kind]: 2, waits: 2, missing: [], left_out: [], no_last_day: 0, run: { ...run, club_id: `club-${n}`, left_over: kind === "left_over" ? 2 : 0 } }));
    return route.fulfill({ json: { rows, total: { count: rows.length, exact: true }, next: null } });
  });
  await page.goto("/billing");
  await expect(row(page, kinds.length).locator(".lead a")).toBeVisible();
  const says = await page.locator('.row:not(.wait) [data-col="first"]').allTextContents();
  expect(kinds.filter((_, n) => !says[n]!.startsWith("2 "))).toEqual([]);
  expect(new Set(says).size).toBe(kinds.length);
});

test("the filters keep to one line, and fold into a button where the line is too short", async ({ page }) => {
  await world(page, { role: "administrator" });
  const lists = [
    ["/members", ["status:none:ended", "joined:from:2001-01-01", "age:over:3", "age:under:98", "club_id:any:club-0-3,club-0-4"]],
    ["/owed", ["late_days:over:1", "owes:over:100", "told_on:from:2020-01-01", "club_id:any:club-0-3,club-0-4"]],
    ["/invoices", ["issued_on:from:2020-01-01", "due_on:from:2020-01-01", "total:over:100", "club_id:any:club-0-3,club-0-4"]],
  ] as const;
  const filters = page.getByRole("group", { name: "Filters", exact: true }), folded = filters.getByRole("button", { name: "Filter 4" });
  const looks = async (what: string) => {
    await expect(page.locator(".row:not(.wait)").first()).toBeVisible();
    await expect.poll(() => page.locator(".tool-row").first().evaluate((bar) => {
      const box = bar.getBoundingClientRect(), beside = document.querySelector("#beside > .panel")?.getBoundingClientRect(), end = beside ? Math.min(box.right, beside.left) : box.right, all = [...bar.querySelectorAll(".conditions > :not(.pop), .right-tools button, .search-in")].filter((e) => e.getClientRects().length).map((e) => e.getBoundingClientRect());
      const line = [...bar.querySelectorAll(".conditions > :not(.pop)")].map((e) => Math.round(e.getBoundingClientRect().top + e.getBoundingClientRect().height / 2));
      return { cut: all.filter((r) => r.left < box.left || r.right > end + 0.5).length, lines: Math.max(...line) - Math.min(...line) < 4 ? 1 : 2 };
    }), what).toEqual({ cut: 0, lines: 1 });
  };
  for (const [path, where] of lists) {
    const query = `${path}?own=1${where.map((w) => `&where=${encodeURIComponent(w)}`).join("")}`;
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(query);
      await looks(`${path} at ${width}`);
      if (width === 390) await expect(folded).toBeVisible();
      // An invoice opens as a page of its own, and on a phone a panel takes the whole screen.
      if (width === 390 || path === "/invoices") continue;
      await page.locator(".row:not(.wait)").first().click();
      await expect(panel(page)).toBeVisible();
      await looks(`${path} at ${width} with the panel`);
      await page.screenshot({ path: `shots/big-filters${path.replace("/", "-")}-${width}.png` });
    }
  }
  // Each is changed and taken away in the list behind the button, and the focus comes back to it.
  await folded.click();
  const all = page.getByRole("dialog", { name: "Filters of this list" });
  await expect(all.getByRole("button", { name: /^Remove / })).toHaveCount(4);
  expect(await problems(page)).toEqual([]);
  await all.getByRole("button", { name: /^Date/ }).click();
  await page.keyboard.press("Escape");
  await expect(all).toBeVisible();
  await all.getByRole("button", { name: "Remove Date" }).click();
  const three = filters.getByRole("button", { name: "Filter 3" });
  await expect(three).toBeFocused();
  await three.click();
  await all.getByRole("button", { name: "Add a filter" }).click();
  await expect(page.getByRole("dialog", { name: "Add a filter" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(three).toBeFocused();
  // On a wide screen they stand open again.
  await page.setViewportSize({ width: 1728, height: 900 });
  await expect(filters.getByRole("button", { name: "Remove Due" })).toBeVisible();
  await filters.getByRole("button", { name: "Save as a view" }).click();
  await expect(page.getByRole("dialog", { name: "Save as a view" })).toBeVisible();
});

test("an amount is asked for in the currency its filter names", async ({ page }) => {
  await world(page, { role: "administrator" });
  const asked: string[][] = [];
  page.on("request", (r) => { const u = new URL(r.url()); if (/\/(people|invoices)\/page$/.test(u.pathname)) asked.push(u.searchParams.getAll("where")); });
  for (const [at, where] of [["/members?own=1&where=owes:over:5000", "owes:over:5000"], ["/invoices?own=1&where=total:under:9000", "total:under:9000"]] as const) {
    await page.goto(at);
    await expect(page.locator(".row .lead a").first()).toBeVisible();
    expect(asked.at(-1)).toEqual([where, "currency:any:USD"]);
  }
  await page.goto("/invoices?view=overdue");
  await expect(page.locator(".row .lead a").first()).toBeVisible();
  expect(asked.at(-1)!.join()).not.toContain("currency");
});

test("a joining fee that was not billed is decided apart from the days of its month", async ({ page }) => {
  await world(page, { role: "administrator", at: "club-0-3" });
  const both = { membership_id: "m-1", month: "2026-11-01", club_id: "club-0-3", account_id: "a-1", person_id: "p1", person: "Iris Moran", payer: "Iris Moran", plan: "One Club", from: "2026-11-09", ended_on: null, currency: "USD", run_id: null, cannot_bill: null, raised: [], large: false };
  await page.route((url) => url.pathname === "/v1/billing/unbilled", (route) => route.fulfill({ json: { count: 2, months: [{ ...both, joining_fee: false, to: "2026-11-30", amount_minor: 9460 }, { ...both, joining_fee: true, to: "2026-11-09", amount_minor: 5000 }], in_months: [{ month: "2026-11-01", count: 1, amount_minor: 14460, ended: 0, ended_minor: 0 }], in_part: [], not_known: [] } }));
  await page.goto("/unbilled");
  await expect(row(page, 1)).toContainText("$94.60");
  await expect(row(page, 2)).toContainText("One Club, joining fee");
  await page.screenshot({ path: "shots/big-not-billed-1440.png" });
  await row(page, 2).getByRole("link").first().click();
  const box = page.getByRole("dialog", { name: "The joining fee is not billed" });
  await expect(box.getByRole("button", { name: "Bill $50.00" })).toBeVisible();
  await page.screenshot({ path: "shots/big-not-billed-fee-1440.png" });
  await box.getByRole("button", { name: "Don't bill the joining fee" }).click();
  await page.getByLabel("Reason").fill("On us");
  const sent = page.waitForRequest((r) => r.method() === "POST" && r.url().endsWith("/v1/billing/unbilled/m-1/2026-11-01/let-go"));
  await page.route("**/v1/billing/unbilled/**", (route) => route.fulfill({ json: { membership_id: "m-1", month: "2026-11-01", amount_minor: 5000 } }));
  await page.getByRole("button", { name: "Don't bill the joining fee" }).click();
  expect((await sent).postDataJSON()).toEqual({ amount_minor: 5000, joining_fee: true, reason: "On us" });
  await expect(page.getByText("The joining fee will not be billed.")).toBeVisible();
  expect(await problems(page)).toEqual([]);
});
