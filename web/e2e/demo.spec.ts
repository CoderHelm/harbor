import { type BrowserContext, expect, type Page, type Request, test } from "@playwright/test";
import { atOneClub, follows, lasts, shown } from "./ended";
import { problems } from "./readable";
import { goTo } from "./sign-in";

/** `harbor serve --demo`, beside the install the other tests use. */
const baseURL = process.env.HARBOR_DEMO_URL ?? "http://127.0.0.1:4617";
let context: BrowserContext;
let page: Page;
const trouble: string[] = [];

// One visitor for all of it, because one address can hold only a few copies.
test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ baseURL });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial", timeout: 120_000 });

const start = (of = page) => of.getByRole("list", { name: "Start as" }).getByRole("button", { name: "Administrator" });
const bar = (of = page) => of.getByRole("region", { name: "About this demo" });

/** Looks at the page on every screen, and keeps a picture of it. */
async function works(name: string) {
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/demo-${name}-${width}-${colorScheme}.png`, fullPage: true });
      // Soft, so every width is looked at. The test still fails.
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      expect.soft((await problems(page)).map((v) => `${width} ${colorScheme}: ${v}`)).toEqual([]);
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}
/** A column that stays in sight while the page moves under it does not slide below the bar on top. */
async function stays(column: string) {
  await page.evaluate(() => window.scrollTo(0, 240));
  const at = await page.locator(column).first().evaluate((c) => {
    const its = c.getBoundingClientRect(), room = c.parentElement!.getBoundingClientRect();
    return { top: its.top, bar: document.querySelector(".topbar")!.getBoundingClientRect().bottom, moved: window.scrollY, ends: room.bottom - its.bottom < 2 };
  });
  // Where what stands beside it is no longer than itself, it goes with the page.
  expect(at.ends || at.top >= at.bar, `${column} ${JSON.stringify(at)}`).toBe(true);
  await page.screenshot({ path: `shots/demo-stays${column.replaceAll(/[^a-z]+/g, "-")}-1440.png` });
  await page.evaluate(() => window.scrollTo(0, 0));
}
/** The server's answer to somebody who wants to come in. */
const answers = (status: number, state: string, next_at: string | null = null) =>
  page.route(/\/v1\/demo(\?|$)/, (r) => (r.request().method() === "POST" ? r.fulfill({ status, json: { state, next_at } }) : r.continue()));

test("two visitors work apart, and each sees what this is", async ({ browser }) => {
  await page.goto("/members");
  await expect(start()).toBeVisible();
  await works("start");
  await start().click();
  // The page that was asked for.
  await expect(page.getByRole("heading", { name: "Members", level: 1 })).toBeVisible();
  await expect(bar()).toContainText(/Deleted at \d/);
  await expect(page.locator(".loading")).toHaveCount(0);
  await works("members");
  const made = await page.evaluate(async () => {
    const reply = await fetch("/v1/people", { method: "POST", headers: { "content-type": "application/json", "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, body: JSON.stringify({ first_name: "Quillon", last_name: "Zebedee" }) });
    return (await reply.json()) as { id: string };
  });
  await page.goto(`/members/${made.id}`);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Zebedee");

  const other = await browser.newContext({ baseURL });
  const second = await other.newPage();
  await second.goto("/");
  await start(second).click();
  await expect(bar(second)).toBeVisible();
  await second.goto(`/members/${made.id}`);
  await expect(second.getByRole("heading", { name: "There is no such person" })).toBeVisible();
  await other.close();
});

test("the schedule opens on a club with classes, whatever day it is", async () => {
  await goTo(page, "Calendar", "Calendar");
  // The top is the one place that says the club, and this page shows one club only.
  const at = page.getByRole("button", { name: /^Shown: / });
  await expect(at).toHaveAccessibleName(/Tidewater Harbour/);
  // A whole week by room, and each day of it opens from its head.
  const days = page.locator(".cal-week-heads").getByRole("button");
  await expect(days).toHaveCount(7);
  await expect(page.locator(".cal-week [data-id]").first()).toBeVisible();
  await works("schedule-first");
  for (const club of ["Tidewater Harbour", "Tidewater North Shore", "Tidewater Lakeside", "Tidewater Foundry"]) {
    await page.evaluate(async (name) => {
      const clubs = (await (await fetch("/v1/clubs")).json()) as { id: string; name: string }[];
      localStorage.setItem("harbor-club", clubs.find((c) => c.name === name)!.id);
    }, club);
    for (let n = 0; n < 7; n++) {
      await page.goto("/schedule?view=week");
      const day = (await days.nth(n).locator("b").textContent())!;
      await days.nth(n).click();
      await expect(page.getByRole("heading", { level: 1 })).toHaveText(new RegExp(` ${day}$`));
      await expect(page.locator(".cal-grid [data-id]").first(), `${club}, day ${n + 1}`).toBeVisible();
    }
  }
  // Elsewhere all clubs can be chosen again, and the schedule stays with the one used last.
  await at.click();
  await expect(page.getByRole("option", { name: "All 4 clubs" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await goTo(page, "Members", "Members");
  await at.click();
  await page.getByRole("option", { name: "All 4 clubs" }).click();
  await expect(at).toHaveAccessibleName(/All 4 clubs/);
  await goTo(page, "Calendar", "Calendar");
  await expect(at).toHaveAccessibleName(/Tidewater Foundry/);
});

test("the invented clubs have a week of classes, and a change is only in the copy it was made in", async ({ browser }) => {
  const timetable = (of: Page) => of.evaluate(async () => {
    const clubs = (await (await fetch("/v1/clubs")).json()) as { id: string; name: string }[];
    const club = clubs.find((c) => c.name === "Tidewater Harbour")!.id, day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
    localStorage.setItem("harbor-club", club);
    return ((await (await fetch(`/v1/schedule?club_id=${club}&from=${day(1)}&to=${day(6)}`)).json()) as { sessions: { id: string; name: string; state: string; starts_local: string }[] }).sessions;
  });
  await page.goto("/");
  await expect(bar()).toBeVisible();
  const before = await timetable(page);
  const its = before.find((s) => s.state === "published")!;
  await page.goto(`/schedule?view=day&by=room&day=${its.starts_local.slice(0, 10)}`);
  await expect(page.locator(".cal-grid [data-id]").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await works("schedule");
  await page.goto(`/schedule?view=week&day=${its.starts_local.slice(0, 10)}`);
  await expect(page.locator(".cal-week [data-id]").first()).toBeVisible();
  await works("schedule-week");
  const status = await page.evaluate(async (id) => (await fetch(`/v1/schedule/sessions/${id}/cancel`, { method: "POST", headers: { "content-type": "application/json", "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, body: JSON.stringify({ reason: "The room is being painted." }) })).status, its.id);
  expect(status).toBe(200);
  expect((await timetable(page)).find((s) => s.id === its.id)!.state).toBe("cancelled");

  // Whoever comes next finds it as it was. Their copy can be made from a later one of the day, with other ids.
  const other = await browser.newContext({ baseURL });
  const next = await other.newPage();
  await next.goto("/");
  await start(next).click();
  await expect(bar(next)).toBeVisible({ timeout: 30_000 });
  const same = (s: { name: string; starts_local: string }) => s.name === its.name && s.starts_local === its.starts_local;
  const states = (all: typeof before) => all.filter(same).map((s) => s.state).toSorted();
  expect(states(await timetable(next))).toEqual(states(before));
  await other.close();
});

test("somebody frozen, a household and a company that helps pay are there to be tried", async () => {
  const settled = async () => { await expect(page.getByRole("heading", { level: 1 })).toBeVisible(); await expect(page.locator(".loading")).toHaveCount(0); };
  await page.goto("/members?standing=frozen");
  await settled();
  await page.getByRole("grid", { name: "Members" }).locator(".row .lead a").first().click();
  await page.getByRole("link", { name: "Open the full page" }).click();
  await expect(page.getByText(/^Frozen (until|since) /).first()).toBeVisible();
  await settled();
  await works("frozen");

  const home = await page.evaluate(async () => {
    const { people } = (await (await fetch("/v1/people?standing=active")).json()) as { people: { id: string; plan: string | null }[] };
    return people.find((p) => p.plan === "Family")!.id;
  });
  await page.goto(`/members/${home}/household`);
  await expect(page.getByText("Main contact").first()).toBeVisible();
  await settled();
  await works("household");

  await page.goto("/companies");
  await page.getByRole("link", { name: "Gannet Ferries" }).click();
  await expect(page.getByText("50% of any plan")).toBeVisible();
  await settled();
  await works("company");
});

/** Every picture on the page is there. */
const pictures = async () => {
  const all = page.locator("main img");
  await expect(all.first()).toBeVisible();
  for (const picture of await all.all()) {
    await picture.scrollIntoViewIfNeeded();
    await expect.poll(() => picture.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBeGreaterThan(0);
  }
};

test("what the invented clubs sell and say is there with its pictures", async () => {
  await page.goto("/images");
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures();
  await works("images");
  await expect(page.getByText("up to 5 MB")).toBeVisible();
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
  await page.goto("/settings/club-hours");
  await page.getByRole("grid").getByRole("link", { name: "Tidewater Foundry" }).click();
  await page.getByRole("link", { name: "Edit hours" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tidewater Foundry");
  await page.getByLabel("Phone").fill("+1 303 555 0144");
  await expect(page.locator(".saving")).toContainText("Saved");
  await expect(page.getByRole("complementary", { name: "Preview" })).toContainText("+1 303 555 0144");
  await pictures();
  await works("club");
  await page.goto("/plans");
  await page.getByRole("grid").getByRole("link", { name: "All Clubs" }).click();
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await expect(page.getByRole("complementary", { name: "Preview" })).toBeVisible();
  await pictures();
  await works("plan");
  await stays(".editor > aside");
});

test("a club that has not moved yet says so, and refuses a change with the reason", async () => {
  await page.goto("/payments");
  const said = page.getByText("The other system still charges the members of Tidewater North Shore, and Harbor doesn't charge them.");
  await expect(said).toBeVisible();
  await expect(page.getByText(/^Who charges members at/)).toHaveCount(0);
  await page.locator(".who-charges").filter({ has: said }).getByRole("link", { name: "Go to the move" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Tidewater North Shore" })).toBeVisible();
  await works("not-moved");
  const refused = await page.evaluate(async () => {
    const get = async (path: string) => (await fetch(path)).json();
    const club = ((await get("/v1/clubs")) as { id: string; name: string }[]).find((c) => c.name === "Tidewater North Shore")!.id;
    const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
    const [its] = ((await get(`/v1/schedule?club_id=${club}&from=${day(1)}&to=${day(6)}`)) as { sessions: { id: string }[] }).sessions;
    const r = await fetch(`/v1/schedule/sessions/${its!.id}/cancel`, { method: "POST", headers: { "content-type": "application/json", "idempotency-key": crypto.randomUUID(), "x-harbor-request": "1" }, body: JSON.stringify({ reason: "The coach is ill" }) });
    return { status: r.status, body: await r.text() };
  });
  expect(refused.status, refused.body).toBe(409);
  expect(refused.body).toContain("still run by your current system");
});

test("the page about updates says on which day the newest release was signed", async () => {
  const says = { running: "v1.2.0", can_update: true, state: "current", detail: "", look_failed: false, time_zones: { release: "2026f", unsure: [] } };
  const newest = page.getByText("v1.2.0, signed on Dec 3, 2026", { exact: true });
  await page.route("**/v1/updates", (route) => route.fulfill({ json: { ...says, latest: { version: "v1.2.0", notes: "", signed: "2026-12-03" } } }));
  await page.goto("/updates");
  await expect(newest).toBeVisible();
  await works("updates-signed");
  // An updater from before this wrote no day.
  await page.unroute("**/v1/updates");
  await page.route("**/v1/updates", (route) => route.fulfill({ json: { ...says, latest: { version: "v1.2.0", notes: "" } } }));
  await page.reload();
  await expect(page.getByText("Harbor is up to date.")).toBeVisible();
  await expect(page.getByText("Newest release")).toHaveCount(0);
  await page.unroute("**/v1/updates");
});

test("who comes in can be looked at, and the page says it cannot be changed", async () => {
  for (const [name, path, title] of [["users", "/settings/staff", "Staff"], ["roles", "/settings/roles", "Roles"], ["sign-in", "/settings/sign-in", "Sign in"], ["keys", "/settings/keys", "API keys"], ["updates", "/updates", "Updates"]] as const) {
    await page.goto(path);
    await expect(page.getByRole("heading", { name: title, level: 1 })).toBeVisible();
    await expect(page.getByText("View only on this page")).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    await works(name);
  }
  await page.goto("/settings/staff/invite");
  await page.getByLabel("Name").fill("Iris Vale");
  await page.getByLabel("Work email").fill("iris.vale@tidewater.example.com");
  await page.getByRole("button", { name: "Send the invitation" }).click();
  await expect(page.getByText("switched off in the demo")).toBeVisible();
  await works("refused");
  await page.goto("/move");
  await expect(page.getByText("View only on this page")).toHaveCount(0);
});

test("the invented export is moved in, from its own headings to its members", async () => {
  await page.goto("/move");
  await expect(page.getByText("Do not upload real members.")).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await works("move");
  await page.getByRole("button", { name: "Import Saltmarsh" }).click();
  await page.getByLabel("What do you call the old system?").fill("Saltmarsh");
  for (const [question, answer] of [["Your time zone", "America/New_York"], ["Currency", "USD"], ["Country", "US"], ["Memberships are billed", "monthly"]] as const) {
    const field = page.getByLabel(question, { exact: true });
    if (await field.count()) await field.selectOption(answer);
  }
  await expect(page.getByRole("button", { name: "Check every row" })).toBeEnabled();
  await works("matching");
  await stays(".match > aside");
  await page.getByRole("button", { name: "Check every row" }).click();
  // The person with an impossible birth date is named by number, and everybody else can be loaded.
  await expect(page.getByText("The birth date is not a date Harbor can read", { exact: false }).first()).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("20233").first()).toBeVisible();
  await works("checked");
  await page.getByRole("button", { name: /^Load [\d,]+ rows$/ }).click();
  // Two were refused. One of them had ended, so nobody pays for it.
  await expect(page.getByRole("heading", { name: "1 membership did not come in" })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("Its price is $139.00 a month.", { exact: false })).toBeVisible();
  await expect(page.getByText("Every other row is accounted for, and its money agrees.")).toBeVisible();
});

const roles = [["Regional manager", "Nora Whitfield", "/"], ["Club manager", "Maya Lund", "/"], ["Front desk", "Jo Ek", "/desk"], ["Billing", "Ines Duarte", "/owed"], ["Coach", "Priya Santoro", "/my-day"], ["Administrator", "Grace Lin", "/"]] as const;
/**
 * A change of role ends with the page loaded again. The bar can name the new role before that, and the address can be
 * clean already, so a test that goes on then has its next page cut off. The page itself only stands once it is over.
 */
const settled = async (job: string) => {
  await expect(bar().getByRole("button", { name: `Viewing as ${job}. Change` })).toBeVisible();
  await expect(page).not.toHaveURL((url) => url.searchParams.has("as"));
  await expect(page.getByRole("main")).toBeVisible();
};
const become = async (from: string, to: string, there = true) => {
  await page.getByRole("button", { name: `Viewing as ${from}. Change` }).click();
  await page.getByRole("menuitemradio", { name: to }).click();
  if (!there) return;
  await settled(to);
  await expect(page.locator(".loading")).toHaveCount(0);
};

test("a visitor can take every role, and each opens on its own first page", async () => {
  await page.goto("/");
  let was = "Administrator";
  for (const [job, who, first] of roles) {
    await become(was, job);
    await expect(page).toHaveURL(first);
    expect(await page.evaluate(async () => ((await (await fetch("/v1/session")).json()) as { name: string }).name)).toBe(who);
    if (job === "Coach") {
      await expect(page.getByRole("link", { name: "Members", exact: true })).toHaveCount(0);
      // On any day of the week.
      await expect(page.getByRole("table", { name: "Your classes" }).getByRole("button", { name: /Boxing Basics/ }).first()).toBeVisible();
    }
    if (job === "Front desk") {
      const menu = page.getByRole("navigation", { name: "Menu" });
      // Checking in fills the screen, so the menu is looked at from the page next to it.
      await page.goto("/entries");
      await expect(menu.getByRole("link")).toHaveText(["Front desk", "Check-ins", "Sales", "Stock", "Calendar", "Members", "Signatures"]);
      await expect(page.getByRole("link", { name: /^Approvals/ })).toHaveCount(0);
      for (const to of ["/billing", "/owed", "/invoices", "/payments", "/matching", "/companies", "/coming", "/plans", "/changes", "/images", "/settings/tax-codes", "/billing-setup", "/moving-payments", "/activity"]) {
        await page.goto(to);
        await expect(page.getByRole("heading", { name: "You cannot see this page" }), to).toBeVisible();
      }
      const answers = await page.evaluate(async () => Object.fromEntries(await Promise.all(
        ["billing/debts", "billing/runs", "unpaid/page", "invoices", "payments", "companies", "membership-changes", "content/reviews", "content/images", "audit-log", "roles"].map(async (path) => [path, (await fetch(`/v1/${path}`)).status] as const),
      )));
      expect(new Set(Object.values(answers)), JSON.stringify(answers)).toEqual(new Set([403]));
      await page.goto(first);
    }
    await works(job.toLowerCase().replace(" ", "-"));
    was = job;
  }
  await page.getByRole("button", { name: "Viewing as Administrator. Change" }).click();
  await expect(page.getByRole("menuitemradio")).toHaveCount(roles.length);
  await works("roles");
  await page.keyboard.press("Escape");
});

test("the front desk opens with people in line, and a sample card is scanned like any other", async () => {
  await page.goto("/?as=front-desk");
  await expect(page).toHaveURL("/desk");
  await expect(page.getByRole("heading", { level: 1, name: "Front desk" })).toBeVisible();
  await expect(page.getByRole("complementary", { name: "People" }).getByRole("listitem").first()).toBeVisible();
  // Two who may come in, one who may not, and something from the shelf.
  for (const what of ["active", "frozen", "active", "shelf"]) {
    const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
    await page.getByRole("button", { name: "Scan a sample card" }).click();
    const answer = (await (await heard).json()) as { kind: string; card?: { first_name: string; last_name: string; decision: { allowed: boolean } }; item?: { name: string } };
    if (what === "shelf") {
      expect(answer.kind).toBe("item");
      await expect(page.getByRole("complementary", { name: "Sell" })).toContainText(answer.item!.name);
      break;
    }
    expect(answer.kind).toBe("person");
    if (what === "frozen") expect(answer.card!.decision.allowed).toBe(false);
    await expect(page.getByRole("heading", { level: 2, name: `${answer.card!.first_name} ${answer.card!.last_name}` })).toBeVisible();
    if (what === "frozen") await works("desk-refused");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
  }
  // What was tried is ticked off in the list of things to try.
  await page.getByRole("button", { name: "Try this, 4 left" }).click();
  await expect(page.getByRole("menuitem", { name: /Scan a member/ })).toContainText("Done");
  await works("desk-try-this");
  await page.keyboard.press("Escape");
  await page.goto("/members?as=administrator");
  await settled("Administrator");
});

test("every sample card gives the front desk an answer", async () => {
  await page.goto("/?as=front-desk");
  await expect(page).toHaveURL("/desk");
  const reasons = new Set<string>(), main = page.getByRole("main"), card = main.getByRole("button", { name: "Scan a sample card" });
  // One press more than there are kinds. Once somebody stands at the desk, the sample card is under More.
  for (let press = 1; press <= 6; press++) {
    const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"), { timeout: 15_000 });
    if (await card.isVisible()) await card.click();
    else {
      await main.locator(".desk-bar").getByRole("button", { name: "More" }).click();
      await page.getByRole("menuitem", { name: "Scan a sample card" }).click();
    }
    const answer = (await (await heard).json()) as { card?: { decision: { allowed: boolean; reason: string } } };
    if (answer.card && !answer.card.decision.allowed) reasons.add(answer.card.decision.reason);
    await expect(page.getByText("Your role does not include this"), `press ${press}`).toHaveCount(0);
  }
  expect([...reasons].sort()).toEqual(["ended", "frozen"]);

  await page.goto("/desk/scan");
  await page.getByRole("button", { name: "Start", exact: true }).click();
  const says = page.locator(".scan-says"), words = { yes: /^Welcome/, no: /^Please see the front desk/, again: /^Scan again/ };
  for (const [name, answers] of [["A member who may come in", ["yes"]], ["A member who may not", ["no"]], ["Half a code", ["again"]], ["Four people in a row", ["yes", "yes", "no", "yes"]]] as const) {
    for (const press of [1, 2]) {
      await expect(says).toHaveText("Scan your card or phone", { timeout: 20_000 });
      const sent: Request[] = [], hears = (r: Request) => { if (r.url().endsWith("/v1/desk/screen/scan")) sent.push(r); };
      page.on("request", hears);
      await bar().getByRole("button", { name: "Try this" }).click();
      await page.getByRole("menuitem", { name }).click();
      await expect.poll(() => sent.length, { message: `${name}, press ${press}`, timeout: 15_000 }).toBe(answers.length);
      page.off("request", hears);
      const said = await Promise.all(sent.map(async (r) => (await (await r.response())!.json()) as { answer: string; photo: string | null }));
      expect(said.map((a) => a.answer), `${name}, press ${press}`).toEqual(answers);
      // The last of them stands there for a while, with the face that is drawn for them.
      await expect(says).toHaveText(words[answers.at(-1)!]);
      await expect(says.locator(".scan-photo.there img")).toHaveCount(said.at(-1)!.photo ? 1 : 0);
      if (press === 2) await page.screenshot({ path: `shots/demo-scan-${name.toLowerCase().replaceAll(" ", "-")}.png` });
    }
  }
  await page.goto("/members?as=administrator");
  await settled("Administrator");
});

const screens = [[1440, 900], [1024, 768], [390, 844]] as const;

test("nothing can be pressed while the role is changing, and a change that fails gives the page back", async () => {
  const pages = page.getByRole("main"), menu = page.getByRole("navigation", { name: "Menu" }), sample = page.getByRole("button", { name: "Scan a sample card" });
  await page.goto("/members");
  await expect(pages).toBeVisible();
  // Each page that is loaded writes down whether anything of Harbor stood in it.
  await page.addInitScript(() => {
    const loads = JSON.parse(sessionStorage.getItem("loads") ?? "[]") as { at: string; stood: boolean }[], mine = loads.push({ at: location.pathname, stood: false }) - 1;
    const look = () => { loads[mine]!.stood ||= document.querySelector("main, nav, .desk") !== null; sessionStorage.setItem("loads", JSON.stringify(loads)); };
    look();
    new MutationObserver(look).observe(document, { childList: true, subtree: true });
  });
  let answer = () => {}, load = () => {};
  const answered = new Promise<void>((go) => { answer = go; }), loaded = new Promise<void>((go) => { load = go; });
  await page.route("**/v1/demo/staff", async (route) => { await answered; await route.continue(); }, { times: 1 });
  const asked = page.waitForRequest("**/v1/demo/staff");
  await page.goto("/?as=front-desk");
  await asked;
  // The bar says whose copy it is, and below it is only the empty frame.
  await expect(bar()).toBeVisible();
  for (const gone of [pages, menu, sample]) await expect(gone).toHaveCount(0);
  // The server has changed the role, and the page is still on its way.
  await page.route((url) => url.pathname === "/desk", async (route) => { await loaded; await route.continue(); }, { times: 1 });
  const again = page.waitForRequest((r) => r.isNavigationRequest() && new URL(r.url()).pathname === "/desk");
  answer();
  await again;
  await page.waitForTimeout(500);
  load();
  const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
  await sample.click();
  await heard;
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("loads")!) as unknown)).toEqual([{ at: "/", stood: false }, { at: "/desk", stood: true }]);
  await page.route("**/v1/demo/staff", (route) => route.fulfill({ status: 503, contentType: "application/problem+json", json: { type: "busy", status: 503, detail: "Harbor is busy. Try again." } }), { times: 1 });
  await page.goto("/desk?as=administrator");
  await expect(bar().getByRole("alert")).toHaveText("Harbor is busy. Try again.");
  await expect(page).toHaveURL("/desk");
  await expect(sample).toBeVisible();
});

test("the bar of the demo is one line on every screen, and a phone has the time in the menu of the roles", async () => {
  await page.goto("/?as=front-desk");
  await expect(page).toHaveURL("/desk");
  const role = bar().getByRole("button", { name: "Viewing as Front desk. Change" });
  const beside = bar().locator(".rest").getByText(/^Deleted at \d/);
  const under = page.getByRole("menu").getByText(/^This copy is deleted at \d/);
  for (const [width, height] of screens) {
    await page.setViewportSize({ width, height });
    const phone = width === 390;
    await expect(beside).toBeVisible({ visible: !phone });
    const tops = await bar().getByRole("button").evaluateAll((all) => all.map((b) => { const r = b.getBoundingClientRect(); return [Math.round(r.top), r.height]; }));
    expect(new Set(tops.map(String)).size, `${width}`).toBe(1);
    expect(await bar().evaluate((b) => b.getBoundingClientRect().height), `${width}`).toBeLessThanOrEqual(phone ? 41 : 33);
    await role.click();
    await expect(page.getByRole("menuitemradio")).toHaveCount(6);
    await expect(under).toBeVisible({ visible: phone });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      expect(await problems(page), `${width} ${colorScheme}`).toEqual([]);
      await page.screenshot({ path: `shots/demo-bar-${width}-${colorScheme}.png` });
    }
    await page.emulateMedia({ colorScheme: "light" });
    await page.keyboard.press("Escape");
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await become("Front desk", "Administrator");
});

test("what fills the window ends where the window ends, below the bar of the demo", async () => {
  await page.goto("/?as=front-desk");
  await expect(page).toHaveURL("/desk");
  const heard = page.waitForResponse((r) => r.url().endsWith("/v1/desk/scan"));
  await page.getByRole("button", { name: "Scan a sample card" }).click();
  await heard;
  const next = page.getByRole("button", { name: "Next in line" });
  for (const [width, height] of screens) {
    await page.setViewportSize({ width, height });
    await page.evaluate(() => window.scrollTo(0, 0));
    await expect(next, `${width}`).toBeInViewport({ ratio: 1 });
    // Whole, and with nothing lying over it.
    expect(await next.evaluate((b) => { const r = b.getBoundingClientRect(); return [r.top + 3, r.bottom - 3].every((y) => b.contains(document.elementFromPoint(r.left + r.width / 2, y))); }), `${width}`).toBe(true);
    if (width > 820) expect(await page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight), `the desk at ${width}`).toBe(0);
    await page.screenshot({ path: `shots/demo-desk-next-${width}.png` });
  }
  // On a phone the shelf covers the desk, and not the bar with the way to another role.
  await page.getByRole("button", { name: "Sell", exact: true }).click();
  const top = await bar().evaluate((b) => b.getBoundingClientRect().bottom);
  expect(await page.getByRole("complementary", { name: "Sell" }).evaluate((s) => s.getBoundingClientRect().top)).toBeGreaterThanOrEqual(top);
  await page.screenshot({ path: "shots/demo-desk-sell-390.png" });

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/schedule?as=administrator");
  await settled("Administrator");
  for (const to of ["/schedule", "/members", "/payments"]) {
    await page.goto(to);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    for (const [width, height] of screens) {
      await page.setViewportSize({ width, height });
      await expect.poll(() => page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight), `${to} at ${width}`).toBe(0);
      await page.screenshot({ path: `shots/demo-fills${to.replace("/", "-")}-${width}.png` });
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  for (const [name, to, column] of [["join", "/members/join", ".quote"], ["message", "/messages/texts/welcome", ".mail-look"]] as const) {
    await page.goto(to);
    await expect(page.locator(column)).toBeVisible();
    await works(name);
    await stays(column);
  }
});

test("every entry of the menu opens a page, whoever looks", async () => {
  test.setTimeout(400_000);
  await page.goto("/");
  const menu = page.getByRole("navigation", { name: "Menu" });
  const entries = async () => {
    // Each one that is opened is no longer among the closed ones.
    const closed = menu.getByRole("button", { expanded: false });
    for (let n = 0; n < 12 && (await closed.count()); n++) await closed.first().click();
    await expect(closed).toHaveCount(0);
    return menu.getByRole("link").evaluateAll((all) => all.map((a) => new URL((a as HTMLAnchorElement).href).pathname));
  };
  let was = "Administrator";
  for (const [job, , first] of roles) {
    await become(was, job);
    was = job;
    // The desk fills the screen, so its menu is looked at from the page next to it.
    await page.goto(first === "/desk" ? "/entries" : first);
    await expect(menu.getByRole("link").first()).toBeVisible();
    const all = new Set(await entries()), settings = new Set<string>();
    if (all.has("/settings")) {
      await page.goto("/settings");
      await expect(menu.getByRole("searchbox", { name: "Find a setting" })).toBeVisible();
      for (const to of await entries()) { all.add(to); settings.add(to); }
    }
    for (const to of all) {
      const refused: string[] = [];
      // A club without a last run of its old system is told so with a 404, and the page says what to bring.
      const hear = (r: { status: () => number; url: () => string }) => { if ([403, 404, 500].includes(r.status()) && !/\/v1\/regions$|\/moving\/last-run$/.test(new URL(r.url()).pathname)) refused.push(`${r.status()} ${new URL(r.url()).pathname}`); };
      page.on("response", hear);
      await page.goto(to);
      await expect(page.getByRole("heading", { level: 1 }), `${job}: ${to}`).toBeVisible();
      await expect(page.locator(".loading"), `${job}: ${to}`).toHaveCount(0);
      expect.soft(await page.locator("main .failed").count(), `${job}: ${to} says it failed`).toBe(0);
      await expect.soft(page.getByRole("heading", { name: /^(Not found|There is nothing at this address|You cannot see this page)/ }), `${job}: ${to}`).toHaveCount(0);
      expect.soft(refused, `${job}: ${to}`).toEqual([]);
      // On a tablet the settings leave the least room next to the menu, and their tabs are looked at as well.
      await page.setViewportSize({ width: 1024, height: 900 });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll on ${to}`).toBeLessThanOrEqual(0);
      await page.setViewportSize({ width: 1440, height: 900 });
      if (settings.has(to)) for (const tab of await page.locator("main .views a").evaluateAll((links) => links.map((a) => new URL((a as HTMLAnchorElement).href).pathname))) { all.add(tab); settings.add(tab); }
      page.off("response", hear);
    }
  }
  await become(was, "Administrator").catch(() => undefined);
});

test("a change of role keeps the page if the new role may see it, and a link can name the role", async () => {
  await page.goto("/members?view=frozen");
  await become("Administrator", "Front desk");
  await expect(page).toHaveURL("/members?view=frozen");
  await become("Front desk", "Coach");
  await expect(page).toHaveURL("/my-day");
  await page.goto("/invoices?as=billing");
  await settled("Billing");
  await expect(page).toHaveURL("/invoices");
  await page.goto("/?as=administrator");
  await settled("Administrator");
  await expect(page).toHaveURL("/");
});

test("a club manager marks a coach as away, and every class of that day is settled", async () => {
  type Class = { id: string; state: string; starts_local: string; staff: { name: string }[] };
  await page.goto("/?as=administrator");
  await settled("Administrator");
  await become("Administrator", "Club manager");
  const club = await page.evaluate(async () => ((await (await fetch("/v1/clubs")).json()) as { id: string; name: string }[]).find((c) => c.name === "Tidewater Harbour")!.id);
  const day = new Date(Date.now() + 5 * 86_400_000).toISOString().slice(0, 10);
  const classes = async () => page.evaluate(async ([club, day]) => ((await (await fetch(`/v1/schedule?club_id=${club}&from=${day}&to=${day}`)).json()) as { sessions: Class[] }).sessions, [club, day] as const);
  const hers = (await classes()).filter((s) => s.state !== "cancelled" && s.staff.some((x) => x.name === "Priya Santoro"));
  expect(hers.length).toBeGreaterThan(1);

  await page.goto(`/schedule?view=day&by=coach&day=${day}`);
  await page.getByRole("button", { name: "Priya Santoro", exact: true }).click();
  await page.getByRole("menuitem", { name: "Mark as away" }).click();
  const panel = page.getByRole("complementary").filter({ hasText: "Priya Santoro is away" });
  await expect(panel.getByRole("heading", { name: `${hers.length} classes need someone else` })).toBeVisible();
  const choices = panel.getByRole("button", { name: /^What happens with/ });
  await expect(choices).toHaveCount(hers.length);
  await choices.last().click();
  await page.getByRole("menuitemradio", { name: "Cancel the class" }).click();
  await panel.getByLabel("Why classes are cancelled").fill("The coach is ill");
  await choices.first().click();
  await page.getByRole("menuitem", { name: "Another coach" }).click();
  const others = page.getByRole("dialog", { name: /^A coach for/ });
  await others.getByRole("button", { name: /^Coach/ }).click();
  await page.locator("[role=option]:not([aria-disabled=true])").filter({ hasNotText: "Priya Santoro" }).first().click();
  const taker = (await choices.first().textContent())!.split("What happens with")[0]!.trim();
  await works("coach-away");
  await panel.getByRole("button", { name: /^Mark as away and settle/ }).click();
  await expect(page.getByText(/^Priya Santoro is marked as away\./)).toBeVisible();

  const after = new Map((await classes()).map((s) => [s.id, s])), inOrder = hers.toSorted((a, b) => a.starts_local.localeCompare(b.starts_local));
  expect(after.get(inOrder.at(-1)!.id)!.state).toBe("cancelled");
  expect(after.get(inOrder[0]!.id)!.staff.map((x) => x.name)).toEqual([taker]);
  // The coach finds neither of them among the classes to teach.
  await become("Club manager", "Coach");
  const mine = await page.evaluate(async () => JSON.stringify(await (await fetch("/v1/my-day")).json()));
  expect(mine).not.toContain(inOrder[0]!.id);
  await become("Coach", "Administrator");
});

for (const last of lasts) {
  test(`a copy is gone, and whoever ${last.name} comes to the start page`, async () => {
    const answered = follows(page);
    await page.goto("/");
    await expect(bar()).toContainText(/Deleted at \d/);
    await atOneClub(page);
    await page.goto(last.open);
    await last.ready(page);
    await answered();
    // Without its cookie a visitor is somebody whose copy is gone.
    const cookies = await context.cookies();
    await context.clearCookies();
    expect(new URL(page.url()).pathname).toBe(last.open);
    await shown(page, () => last.act(page), "The demo was updated");
    expect(await page.evaluate(() => sessionStorage.getItem("harbor-after"))).toBe(last.back);
    await context.addCookies(cookies);
  });
}

test("a copy is gone, and whoever changes the role is offered that role and comes back to the page", async () => {
  await page.goto("/members?view=frozen");
  await expect(bar()).toContainText(/Deleted at \d/);
  // Whatever the page still asks for would hear of it before the change of role.
  await page.waitForLoadState("networkidle");
  const cookies = await context.cookies();
  await context.clearCookies();
  await shown(page, () => become("Administrator", "Front desk", false), "The demo was updated");
  await works("gone");
  await context.addCookies(cookies);
  await page.getByRole("button", { name: "Start as front desk" }).click();
  await settled("Front desk");
  await expect(page).toHaveURL("/members?view=frozen");
  await become("Front desk", "Administrator");
});

test("a stopped database is said to be starting, and the visitor is let in when it has", async () => {
  await answers(202, "waking");
  await page.goto("/sign-in");
  await start().click();
  await expect(page.getByRole("heading", { name: "Starting the demo" })).toBeVisible();
  await expect(page.getByText(/^\d+ s$/)).toBeVisible();
  await works("starting");
  await page.unrouteAll();
  await expect(bar()).toBeVisible({ timeout: 20_000 });
});

test("a full demo says when there is room, and too many copies are told apart from it", async () => {
  await answers(503, "full", new Date(Date.now() + 3_600_000).toISOString());
  await page.goto("/sign-in");
  await start().click();
  await expect(page.getByRole("heading", { name: "The demo is full" })).toBeVisible();
  await expect(page.getByText(/free at \d/)).toBeVisible();
  await works("full");
  await page.unrouteAll();
  await answers(429, "enough");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("heading", { name: "Too many copies are open" })).toBeVisible();
  await works("too-many");
  await page.unrouteAll();
});

test("a copy that has ended offers a new one", async () => {
  await page.evaluate(() => sessionStorage.setItem("harbor-demo-ends", new Date(Date.now() - 60_000).toISOString()));
  await page.goto("/sign-in");
  await expect(page.getByRole("heading", { name: "Your copy has ended" })).toBeVisible();
  await works("ended");
  await start().click();
  await expect(bar()).toBeVisible();
});
