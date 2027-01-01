import AxeBuilder from "@axe-core/playwright";
import { execFileSync } from "node:child_process";
import { type Browser, expect, type Page, test } from "@playwright/test";
import { harbor } from "./sign-in";

/** `harbor serve` with an empty database of its own, beside the one the other tests use. */
const base = process.env.HARBOR_NEW_URL ?? "http://127.0.0.1:4647";
const env = { ...process.env, DATABASE_URL: process.env.HARBOR_NEW_DATABASE ?? process.env.DATABASE_URL };
const trouble: string[] = [];
let ada: Page, ben: Page;

/** Signs somebody in with a link, as whoever runs the server makes one. */
async function into(browser: Browser, email: string, name: string) {
  const link = execFileSync(harbor, ["sign-in-link", email, "--name", name, "--url", base], { env }).toString().match(/https?:\/\/\S+/)![0];
  const page = await (await browser.newContext({ baseURL: base, locale: "en-GB", timezoneId: "Europe/Amsterdam" })).newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
  await page.goto(link);
  await expect(page).not.toHaveURL(/sign-in/);
  return page;
}

test.describe.configure({ mode: "serial", timeout: 120_000 });
test.beforeAll(async ({ browser }) => { ada = await into(browser, "ada@example.com", "Ada Moss"); });
test.afterAll(async () => { await ada.context().close(); await ben?.context().close(); expect(trouble).toEqual([]); });

/** Looks at the page on every screen, and keeps a picture of it. */
async function works(name: string) {
  await expect(ada.locator("h1")).toBeVisible();
  await expect(ada.locator('.loading, .bone, [aria-busy="true"]')).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await ada.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1728, 1024, 390]) {
      await ada.setViewportSize({ width, height: 900 });
      await ada.screenshot({ path: `shots/set-up-${name}-${width}-${colorScheme}.png`, fullPage: true });
      expect.soft(await ada.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      const { violations } = await new AxeBuilder({ page: ada }).analyze();
      expect.soft(violations.map((v) => `${width} ${colorScheme}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    }
  }
  await ada.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await ada.setViewportSize({ width: 1440, height: 900 });
}

/** The step the guide opens by itself. */
async function opens(step: string, found?: string) {
  await ada.goto("/set-up");
  await expect(row(step)).toHaveAttribute("aria-expanded", "true");
  if (found) await expect(inside()).toContainText(found);
}
const row = (step: string) => ada.locator(".guide").getByRole("button", { name: step });
const inside = () => ada.locator(".guide .inside");

async function ask<T>(page: Page, method: string, path: string, data?: object, version?: number) {
  const headers = { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID(), ...(version ? { "if-match": `"${version}"` } : {}) };
  const reply = await page.request.fetch(path, { method, headers, data });
  expect(reply.ok(), `${method} ${path}: ${await reply.text()}`).toBe(true);
  return (await reply.json()) as T;
}
const version = async (id: string) => (await ask<{ draft: { version: number } }>(ada, "GET", `/v1/content/${id}`)).draft.version;
/** Written by Ada and approved by Ben. */
async function approved(kind: string, values: object) {
  const { id } = await ask<{ id: string }>(ada, "POST", "/v1/content", { kind, values });
  await ask(ben, "POST", `/v1/content/${id}/answer`, { approved: true }, await version(id));
  return id;
}
const publish = async (id: string) => ask(ada, "POST", `/v1/content/${id}/publish`, { starts_on: null }, await version(id));
async function hours(name: string, club: string) {
  const values = { name, clubs: [club], hours: [{ days: ["mon", "tue", "wed", "thu", "fri"], opens: "06:00", closes: "22:00" }] };
  const { id } = await ask<{ id: string }>(ada, "POST", "/v1/content", { kind: "club_details", values });
  await publish(id);
}

test("the first page is the guide, with the first step that is not done open", async () => {
  await expect(ada.getByRole("heading", { level: 1, name: "Welcome to Harbor" })).toBeVisible();
  // Outside AWS there is no address, no alarm and no backup to look at.
  await expect(ada.locator(".guide h2")).toHaveText(["Your people", "Your club", "Your front desk"]);
  await expect(ada.locator(".guide li")).toHaveCount(12);
  await expect(row("A second administrator")).toHaveAttribute("aria-expanded", "true");
  await works("first-day");
  await ada.getByRole("link", { name: "12 steps left" }).click();
  await expect(ada.getByRole("heading", { level: 1, name: "Set up Harbor" })).toBeVisible();
  await works("step");
});

test("a second administrator is invited, and counts once they were in", async ({ browser }) => {
  await ada.getByRole("link", { name: "Invite an administrator" }).click();
  await expect(ada.getByRole("region", { name: "Set up Harbor" })).toContainText("A second administrator");
  await ada.getByLabel("Name").fill("Ben Hart");
  await ada.getByLabel("Work email").fill("ben@example.com");
  await ada.getByRole("button", { name: "Add a role" }).click();
  await ada.getByRole("combobox", { name: "Role" }).selectOption({ label: "Administrator" });
  await ada.getByRole("button", { name: "Send the invitation" }).click();
  await expect(ada.getByRole("heading", { level: 1, name: "Ben Hart" })).toBeVisible();
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(inside()).toContainText("Ben Hart has not signed in yet.");
  ben = await into(browser, "ben@example.com", "Ben Hart");
  // Nobody presses anything: the open page finds it by itself.
  await expect(inside()).toContainText("Ada Moss and Ben Hart have signed in as administrators.", { timeout: 20_000 });
  await expect(ada.getByRole("link", { name: "11 steps left" })).toBeVisible();
  // It is written down for every other page as well, long before the hourly work.
  expect(await ada.evaluate(async () => (await (await fetch("/v1/session")).json()).setup)).toEqual({ left: 11, finished: false });
  await ada.getByRole("button", { name: "Next: Staff sign-in" }).click();
  await expect(row("Staff sign-in")).toHaveAttribute("aria-expanded", "true");
  await expect(ada.getByRole("region", { name: "Set up Harbor" })).toHaveCount(0);
});

test("a step is left for later, and coming back opens the next one", async () => {
  await opens("Staff sign-in");
  await ada.getByRole("button", { name: "Leave for later" }).click();
  await expect(row("Staff sign-in")).toContainText("For later");
  await expect(row("Your first club")).toHaveAttribute("aria-expanded", "true");
  await opens("Your first club", "There is no club yet.");
});

test("the first club has a time zone, a currency and hours", async () => {
  await ada.getByRole("link", { name: "Add a club" }).click();
  await ada.getByLabel("Name").fill("Tidewater North");
  await ada.getByLabel("Country").selectOption("NL");
  await expect(ada.getByLabel("Currency")).toHaveValue("EUR");
  // Somebody on a slow line is back at the steps before the club is saved. They stay there, and the step finds the club.
  await ada.route("**/v1/clubs", async (route) => { if (route.request().method() === "POST") await new Promise((done) => setTimeout(done, 1000)); await route.continue(); });
  await ada.getByRole("button", { name: "Add club" }).click();
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(inside()).toContainText("There is no club yet.");
  await expect(inside()).toContainText("No opening hours yet: Tidewater North.");
  await ada.unroute("**/v1/clubs");
  await expect(ada).toHaveURL(/\/set-up\/club$/);
  await expect(ada.getByRole("link", { name: "Add opening hours" })).toHaveAttribute("href", "/settings/club-hours");
  const [club] = await ask<{ id: string }[]>(ada, "GET", "/v1/clubs");
  await hours("Tidewater North", club!.id);
});

test("a plan is written, approved by somebody else and gets a price", async () => {
  await opens("Plans and prices", "There is no plan yet.");
  await ada.getByRole("link", { name: "Write a plan" }).click();
  await ada.getByRole("button", { name: "Add a plan" }).first().click();
  await ada.getByRole("dialog").getByLabel("Name").fill("One Club");
  await ada.getByRole("button", { name: "Start a draft" }).click();
  await expect(ada.getByRole("heading", { level: 1, name: "One Club" })).toBeVisible();
  await ada.getByRole("button", { name: "Send for review" }).click();
  await ada.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect(ada.getByRole("region", { name: "Review" })).toContainText("Ada Moss asks for a review");
  await opens("Plans and prices", "written and not published yet");

  await ben.goto("/changes");
  await ben.locator(".row", { hasText: "One Club" }).locator(".lead a").click();
  await ben.getByRole("button", { name: "Approve" }).click();
  await expect(ben.getByRole("button", { name: "Publish" })).toBeVisible();

  const { items } = await ask<{ items: { id: string }[] }>(ada, "GET", "/v1/content?kind=plan&limit=1");
  const plan = items[0]!.id;
  const price = await approved("price", { product: plan, amount: { amount_minor: 8900, currency: "EUR" } });
  const release = await ask<{ id: string; version: number }>(ada, "POST", "/v1/content/releases", { name: "Opening", add: [plan, price] });
  await ask(ada, "POST", `/v1/content/releases/${release.id}/publish`, undefined, release.version);
  await opens("Your data");
  await expect(row("Plans and prices")).toContainText("Done");
  await ada.getByRole("button", { name: "Leave for later" }).click();
  await expect(row("Your data")).toContainText("For later");
});

test("the demo provider is connected, and a membership is sold and paid", async () => {
  await opens("Payment provider", "No payment provider is connected.");
  await ada.getByRole("link", { name: "Open payment provider" }).click();
  await ada.getByRole("button", { name: "Add a provider" }).click();
  await ada.getByRole("dialog").getByLabel("Provider").selectOption("demo");
  await ada.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(ada.getByRole("dialog")).toHaveCount(0);
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(inside()).toContainText("It takes no real money.");
  await opens("A test payment", "No payment was taken");

  const [club] = await ask<{ id: string }[]>(ada, "GET", "/v1/clubs");
  const wren = await ask<{ id: string }>(ada, "POST", "/v1/people", { first_name: "Wren", last_name: "Tide", home_club_id: club!.id });
  await ada.goto(`/members/join?person=${wren.id}`);
  await ada.locator(".plans").getByText("One Club", { exact: true }).click();
  // Nobody is on the plan yet, so the desk says what it costs.
  await ada.getByLabel("Another price than the plan has").check();
  await ada.getByLabel("Price", { exact: true }).fill("89");
  await ada.getByLabel("Kind of price").selectOption({ index: 1 });
  await ada.getByLabel("Why they join").fill("Walked in");
  await ada.getByRole("button", { name: "Start the membership" }).click();
  await expect(ada.getByRole("button", { name: "Freeze", exact: true })).toBeVisible();

  // The card is stored on the provider's own page, which here is a pretend one.
  const [account] = await ask<{ id: string }[]>(ada, "GET", `/v1/billing/accounts?person_id=${wren.id}`);
  const setup = await ask<{ id: string }>(ada, "POST", `/v1/billing/accounts/${account!.id}/methods`, { kind: "card" });
  const stored = async () => (await ask<{ state: string }>(ada, "GET", `/v1/billing/setups/${setup.id}`)).state;
  await expect.poll(stored).toBe("ready");
  await ask(ada, "POST", `/v1/billing/setups/${setup.id}/pretend`, { behaves: "good" });
  await expect.poll(stored).toBe("done");
  await ask(ada, "POST", "/v1/invoices", { account_id: account!.id, lines: [{ description: "Locker", amount_minor: 1000 }] });
  await ask(ada, "POST", "/v1/payments", { account_id: account!.id, amount_minor: 1000, how: "stored" });
  await expect.poll(async () => (await ask<{ steps: { code: string; state: string }[] }>(ada, "GET", "/v1/setup")).steps.find((s) => s.code === "test_payment")!.state).toBe("done");
  await ada.goto("/set-up");
  await expect(row("A test payment")).toContainText("Done");
});

test("a club chooses its billing day, and that Harbor bills by itself", async () => {
  await opens("Monthly billing", "Nobody has decided who bills Tidewater North.");
  await ada.getByRole("link", { name: "Choose the billing day" }).click();
  await ada.getByRole("button", { name: "Decide" }).click();
  await ada.getByRole("dialog").getByLabel("Day of the month").fill("5");
  await ada.getByRole("dialog").getByRole("button", { name: "Switch it on" }).click();
  await expect(ada.getByRole("dialog")).toHaveCount(0);
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(inside()).toContainText("Harbor bills Tidewater North by itself on day 5 of each month.");
});

test("the front desk gets a place, ways to pay, a waiver and messages", async () => {
  await opens("Desks and doors", "No desk or door yet: Tidewater North.");
  await ada.getByRole("link", { name: "Add a desk or a door" }).click();
  await ada.getByRole("button", { name: "Add a desk or a door" }).click();
  await ada.getByRole("dialog").getByLabel("Name").fill("Front desk");
  await ada.getByRole("dialog").getByRole("button", { name: "Add", exact: true }).click();
  await expect(ada.getByRole("dialog")).toHaveCount(0);
  await opens("Payment methods", "Nothing can be paid at the desk yet: Tidewater North.");
  await ada.getByRole("link", { name: "Choose payment methods" }).click();
  await ada.getByRole("button", { name: /^Turn on/ }).first().click();
  await expect(ada.getByRole("button", { name: /^Turn off/ })).toHaveCount(1);

  await opens("Waivers and contracts", "There is nothing to sign yet.");
  await ada.getByRole("link", { name: "Write a text" }).click();
  await expect(ada.getByRole("button", { name: "Write a text" })).toBeVisible();
  const { id } = await ask<{ id: string }>(ada, "POST", "/v1/document-templates", { name: "Waiver", kind: "waiver", title: "Waiver", body: "At your own risk." });
  await ask(ada, "POST", `/v1/document-templates/${id}/publish`, {}, 1);
  await opens("Waivers and contracts", "Nobody has to sign anything yet.");
  await ada.getByRole("link", { name: "Choose who signs" }).click();
  await expect(ada.getByRole("button", { name: "Require a signature" })).toBeVisible();
  await ask(ada, "POST", "/v1/document-requirements", { template_id: id });

  await opens("Messages to members", "No messages to members yet: Tidewater North.");
  await works("front-desk");
  await ada.getByRole("link", { name: "Set up messages" }).click();
  await expect(ada.getByRole("heading", { name: "Ways to send" })).toBeVisible();
  const [club] = await ask<{ id: string }[]>(ada, "GET", "/v1/clubs");
  const rule = await ask<object>(ada, "GET", `/v1/message-rules?club_id=${club!.id}`);
  await ask(ada, "PUT", "/v1/message-rules", { ...rule, postal: "1 Harbor Road", sends_from: new Date().toISOString() });
  await ada.goto("/set-up");
  for (const name of ["Desks and doors", "Payment methods", "Waivers and contracts", "Messages to members"]) await expect(row(name)).toContainText("Done");
});

test("when the rest is left for later the first page is about the club, and the guide stays in Settings", async () => {
  await ada.goto("/");
  await expect(ada.getByRole("heading", { level: 1, name: "Overview" })).toBeVisible();
  await expect(ada.getByRole("link", { name: /steps? left/ })).toHaveCount(0);
  await expect(ada.getByText("Set up Harbor")).toHaveCount(0);
  await ada.goto("/set-up");
  await expect(ada.getByRole("heading", { level: 1, name: "Set up Harbor" })).toBeVisible();
  await expect(ada.getByRole("heading", { level: 2, name: "2 steps for later" })).toBeVisible();
  await works("all");
  await row("Staff sign-in").click();
  await ada.getByRole("button", { name: "Continue this step" }).click();
  await expect(ada.getByRole("link", { name: "1 step left" })).toBeVisible();
  await ada.goto("/");
  await expect(ada.getByRole("region", { name: "Set up Harbor" })).toContainText("Next: Staff sign-in.");
  await works("today");
});

const step = (code: string, state: string, found: string, more = {}) => ({ code, state, part: null, found, mend: null, takes: null, otherwise: null, late: false, copy: [], who: "Whoever manages your domain", may: true, later: null, on_today: state !== "done", ...more });

test("an install on AWS shows what to copy, says more when it takes long, and looks again by itself", async () => {
  const record = { mend: "Add this CNAME record where your domain is managed.", takes: "Usually a few minutes.", otherwise: "Compare the name and the value.", copy: [{ name: "Name", value: "harbor.example.com" }, { name: "Value", value: "d1.example.net" }] };
  const at = (address: object, checked_at = "2025-01-01T10:00:00Z") => ({ next: "address", can_look: true, checked_at, steps: [address, step("alarms", "done", "Alarms reach one address.")] });
  let now = at(step("address", "todo", "harbor.example.com does not point to Harbor yet.", record)), looked = 0;
  await ada.route("**/v1/setup", (route) => route.fulfill({ json: now }));
  await ada.route("**/v1/setup/look", (route) => { looked++; return route.fulfill({ status: 202 }); });
  await opens("Address and certificate", "does not point to Harbor yet");
  await expect(ada.getByRole("textbox", { name: "Name" })).toHaveValue("harbor.example.com");
  await expect(ada.getByRole("textbox", { name: "Value" })).toHaveValue("d1.example.net");
  await ada.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await ada.getByRole("button", { name: "Copy value" }).click();
  expect(await ada.evaluate(() => navigator.clipboard.readText())).toBe("d1.example.net");
  await expect(ada.getByText("Compare the name and the value.")).toBeHidden();
  await works("address");
  await expect.poll(() => looked, "the open page asks AWS by itself").toBeGreaterThan(0);

  now = at(step("address", "todo", "harbor.example.com does not point to Harbor yet.", { ...record, late: true }));
  await expect(ada.getByText("Compare the name and the value.")).toBeVisible({ timeout: 20_000 });
  await works("late");

  const before = looked;
  await ada.getByRole("button", { name: "Check again" }).click();
  // The last answer is years old, so the page says what it waits for and never that it has just checked.
  await expect(ada.getByRole("status").filter({ hasText: "Harbor is asking AWS now. Last answer:" })).toBeVisible();
  expect(looked).toBeGreaterThan(before);
  now = { ...at(step("address", "done", "Harbor answers at harbor.example.com."), new Date().toISOString()), next: null as never };
  await expect(inside()).toContainText("Harbor answers at harbor.example.com.", { timeout: 20_000 });
  await expect(inside()).toContainText(/Checked (just now|\d)/);
  await ada.unrouteAll({ behavior: "wait" });
});

test("when every step is done the page says so and leaves the menu", async () => {
  await ada.route("**/v1/setup", (route) => route.fulfill({ json: { next: null, can_look: false, checked_at: null, steps: [step("club", "done", "Tidewater North has its opening hours.")] } }));
  // The menu goes by the count that comes with who is signed in.
  await ada.route("**/v1/session", async (route) => { const answer = await route.fetch(); await route.fulfill({ response: answer, json: { ...(await answer.json()), setup: { left: 0, finished: true } } }); });
  await ada.goto("/set-up");
  await expect(ada.getByRole("heading", { level: 2, name: "Harbor is set up" })).toBeVisible();
  await works("finished");
  await ada.goto("/settings/clubs");
  const pages = ada.getByRole("navigation").getByRole("link", { name: "Clubs", exact: true });
  await expect(pages).toBeVisible();
  await expect(ada.getByRole("link", { name: "Set up Harbor" })).toHaveCount(0);
  await expect(ada.getByRole("link", { name: /steps? left/ })).toHaveCount(0);
  await ada.unrouteAll({ behavior: "wait" });
});

test("a second club needs a price of its own", async () => {
  const { items } = await ask<{ items: { id: string }[] }>(ada, "GET", "/v1/content?kind=plan&limit=1");
  const south = await ask<{ id: string }>(ada, "POST", "/v1/clubs", { name: "Tidewater South", time_zone: "America/New_York", currency: "USD", country: "US" });
  await hours("Tidewater South", south.id);
  await ada.goto("/set-up/plans");
  await expect(inside()).toContainText("No plan has a price at Tidewater South.");
  await works("wrong");
  await publish(await approved("price", { product: items[0]!.id, clubs: [south.id], amount: { amount_minor: 9900, currency: "USD" } }));
  await ada.goto("/set-up/plans");
  await expect(inside()).toContainText("One plan can be sold.");
});

test("with more than one club the billing day is chosen for all of them at once", async () => {
  await ada.goto("/set-up/billing");
  await expect(inside()).toContainText("Nobody has decided who bills Tidewater South.");
  await ada.getByRole("link", { name: "Choose the billing day" }).click();
  await expect(ada.getByRole("heading", { level: 1, name: "Monthly billing" })).toBeVisible();
  await ada.getByLabel("Day of the month").fill("8");
  const left = ada.getByRole("list", { name: "Left out" }), will = ada.getByRole("table", { name: "Clubs that will change" }).locator("tbody tr");
  // One was decided about before, and the other has no payment account yet. Each needs a tick of its own.
  await expect(left).toContainText("Decided otherwise already");
  await expect(ada.getByText("Nothing changes at these clubs.")).toBeVisible();
  await expect(ada.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
  await ada.getByRole("checkbox", { name: "No payment account is on: change these as well" }).check();
  await expect(will).toHaveCount(1);
  await expect(will).toContainText(/Tidewater South.*Not decided.*The 8th at /);
  await ada.getByRole("checkbox", { name: "Decided otherwise already: change these as well" }).check();
  await expect(will).toHaveCount(2);
  await expect(will.first()).toContainText(/Tidewater North.*The 5th.*The 8th/);
  await works("many-clubs");
  await ada.getByRole("button", { name: "Save for 2 clubs" }).click();
  await expect(ada.getByText("Saved for 2 clubs.")).toBeVisible();
  await expect(ada.getByText("Nothing changes at these clubs.")).toBeVisible();
  await ada.goto("/set-up/billing");
  await expect(inside()).toContainText("Harbor bills 2 clubs by itself on day 8 of each month.");
});

test("after a restore the charges wait until somebody resumes them", async () => {
  // As whoever runs the server says it after putting back the database and the files.
  expect(execFileSync(harbor, ["restored"], { env }).toString()).toContain("until somebody has compared the payments");
  expect(execFileSync(harbor, ["restored"], { env }).toString()).toContain("said already");
  await ada.goto("/billing");
  await expect(ada.getByRole("heading", { name: "Automatic charges are paused" })).toBeVisible();
  await works("restored");
  await ada.getByRole("button", { name: "Resume", exact: true }).click();
  const sure = ada.getByRole("dialog", { name: "Resume automatic charges?" });
  await expect(sure).toContainText("Automatic billing and open billing runs continue at every club.");
  await ada.screenshot({ path: "shots/set-up-restored-resume.png" });
  await sure.getByRole("button", { name: "Resume" }).click();
  await expect(ada.getByText("Automatic charges resumed.")).toBeVisible();
  await expect(ada.getByRole("heading", { name: "Automatic charges are paused" })).toHaveCount(0);
});
