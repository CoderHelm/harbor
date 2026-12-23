import AxeBuilder from "@axe-core/playwright";
import { execFileSync } from "node:child_process";
import { type Browser, expect, type Page, test } from "@playwright/test";
import { harbor } from "./sign-in";

/** `harbor serve` with an empty database of its own, beside the one the other tests use. */
const base = process.env.HARBOR_NEW_URL ?? "http://127.0.0.1:4637";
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
  await expect(ada.locator(".loading")).toHaveCount(0);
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
  await expect(ada.getByRole("heading", { level: 2, name: step })).toBeVisible();
  if (found) await expect(ada.locator(".facts")).toContainText(found);
}
const state = (step: string) => ada.getByRole("table", { name: "Steps" }).getByRole("row", { name: step });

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

test("the first sign in shows every step, and begins with the first that is not done", async () => {
  await expect(ada.getByRole("heading", { level: 1, name: "Welcome to Harbor" })).toBeVisible();
  await expect(ada.getByRole("table", { name: "Steps" }).locator("tbody tr")).toHaveCount(8);
  await works("first-day");
  await ada.getByRole("link", { name: "Begin" }).click();
  await expect(ada.getByRole("heading", { level: 2, name: "A second administrator" })).toBeVisible();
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
  await expect(ada.locator(".facts")).toContainText("Ben Hart has not signed in yet.");
  ben = await into(browser, "ben@example.com", "Ben Hart");
  await ada.getByRole("button", { name: "Check again" }).click();
  await expect(ada.locator(".facts")).toContainText("Ada Moss and Ben Hart have signed in as administrators.");
  await expect(ada.getByRole("region", { name: "Set up Harbor" })).toHaveCount(0);
});

test("a step is left for later, and coming back opens the next one", async () => {
  await opens("Staff sign-in");
  await ada.getByRole("button", { name: "Leave for later" }).click();
  await expect(state("Staff sign-in")).toContainText("For later");
  await opens("Your first club", "There is no club yet.");
});

test("the first club has a time zone, a currency and hours", async () => {
  await ada.getByRole("link", { name: "Add a club" }).click();
  await ada.getByLabel("Name").fill("Tidewater North");
  await ada.getByLabel("Country").selectOption("NL");
  await expect(ada.getByLabel("Currency")).toHaveValue("EUR");
  await ada.getByRole("button", { name: "Add club" }).click();
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(ada.locator(".facts")).toContainText("No opening hours yet: Tidewater North.");
  await expect(ada.getByRole("link", { name: "Write opening hours" })).toHaveAttribute("href", "/website/club_details");
  const [club] = await ask<{ id: string }[]>(ada, "GET", "/v1/clubs");
  await hours("Tidewater North", club!.id);
});

test("a plan is written, approved by somebody else and gets a price", async () => {
  await opens("Plans and prices", "There is no plan yet.");
  await ada.getByRole("link", { name: "Write a plan" }).click();
  await ada.getByRole("button", { name: "New plan" }).click();
  await ada.getByRole("dialog").getByLabel("Name").fill("One Club");
  await ada.getByRole("button", { name: "Start a draft" }).click();
  await expect(ada.getByRole("heading", { level: 1, name: "One Club" })).toBeVisible();
  await ada.getByRole("button", { name: "Send for review" }).click();
  await ada.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect(ada.getByRole("region", { name: "Review" })).toContainText("Ada Moss asks for a review");
  await opens("Plans and prices", "written and not published yet");

  await ben.goto("/changes");
  await ben.getByRole("link", { name: /^Review / }).first().click();
  await ben.getByRole("button", { name: "Approve" }).click();
  await expect(ben.getByRole("button", { name: "Publish" })).toBeVisible();

  const { items } = await ask<{ items: { id: string }[] }>(ada, "GET", "/v1/content?kind=plan&limit=1");
  const plan = items[0]!.id;
  const price = await approved("price", { product: plan, amount: { amount_minor: 8900, currency: "EUR" } });
  const account = await approved("account_map", { name: "Income", account: "4000", tax: "Services", kinds: ["plan"] });
  const release = await ask<{ id: string; version: number }>(ada, "POST", "/v1/content/releases", { name: "Opening", add: [plan, price, account] });
  await ask(ada, "POST", `/v1/content/releases/${release.id}/publish`, undefined, release.version);
  await opens("Your data");
  await expect(state("Plans and prices")).toContainText("Done");
  await ada.getByRole("button", { name: "Leave for later" }).click();
});

test("the demo provider is connected, and a membership is sold and paid", async () => {
  await opens("Payment provider", "No payment provider is connected.");
  await ada.getByRole("link", { name: "Open payment provider" }).click();
  await ada.getByRole("button", { name: "Add a provider" }).click();
  await ada.getByRole("dialog").getByLabel("Provider").selectOption("demo");
  await ada.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(ada.getByRole("dialog")).toHaveCount(0);
  await ada.getByRole("link", { name: "Back to the steps" }).click();
  await expect(ada.locator(".facts")).toContainText("It takes no real money.");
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
  await opens("Members’ website");
  await expect(state("A test payment")).toContainText("Done");
});

test("when the rest is left for later the first page is about the club, and the guide stays in Settings", async () => {
  await ada.getByRole("button", { name: "Leave for later" }).click();
  await ada.goto("/");
  await expect(ada.getByRole("heading", { name: "Clubs" })).toBeVisible();
  await expect(ada.getByText("Set up Harbor")).toHaveCount(0);
  await ada.goto("/set-up");
  await expect(ada.getByRole("heading", { level: 1, name: "Set up Harbor" })).toBeVisible();
  await works("all");
  await state("Staff sign-in").getByRole("link").click();
  await ada.getByRole("button", { name: "Take it up again" }).click();
  await ada.goto("/");
  await expect(ada.getByRole("region", { name: "Set up Harbor" })).toContainText("Next: Staff sign-in.");
  await works("today");
});

test("an install on AWS says what is wrong and how to mend it, and looks again", async () => {
  const at = (checked_at: string, alarms: object) => ({ next: "alarms", can_look: true, checked_at, steps: [
    { code: "address", state: "done", part: null, found: "Harbor answers at harbor.example.com.", mend: null, who: "x", may: true, later: null, on_today: false },
    { code: "alarms", part: null, who: "Whoever reads the email the alarms go to", may: true, later: null, on_today: true, ...alarms },
  ] });
  let now = at("2030-01-01T10:00:00Z", { state: "waiting", found: "AWS waits for somebody to confirm the email address. Until then no alarm reaches anybody.", mend: "Open the email \"AWS Notification - Subscription Confirmation\" and follow its link.", takes: "AWS keeps the link good for two days, and then forgets the address.", otherwise: "Look in the spam folder." }), looked = 0;
  await ada.route("**/v1/setup", (route) => route.fulfill({ json: now }));
  await ada.route("**/v1/setup/look", (route) => { looked++; now = at("2030-01-01T10:01:00Z", { state: "done", found: "Alarms reach one address.", mend: null, on_today: false }); return route.fulfill({ status: 202 }); });
  await opens("Alarms", "AWS waits for somebody to confirm");
  await expect(ada.locator(".facts")).toContainText("good for two days");
  await expect(ada.locator(".facts")).toContainText("Look in the spam folder.");
  await works("alarms");
  await ada.getByRole("button", { name: "Check again" }).click();
  await expect(ada.getByRole("status").filter({ hasText: "Harbor is asking AWS." })).toBeVisible();
  await expect(ada.locator(".facts")).toContainText("Alarms reach one address.", { timeout: 15_000 });
  expect(looked).toBe(1);
  await ada.unrouteAll();
});

test("a second club needs a price of its own", async () => {
  const { items } = await ask<{ items: { id: string }[] }>(ada, "GET", "/v1/content?kind=plan&limit=1");
  const south = await ask<{ id: string }>(ada, "POST", "/v1/clubs", { name: "Tidewater South", time_zone: "America/New_York", currency: "USD", country: "US" });
  await hours("Tidewater South", south.id);
  await ada.goto("/set-up/plans");
  await expect(ada.locator(".facts")).toContainText("No plan has a price at Tidewater South.");
  await works("wrong");
  await publish(await approved("price", { product: items[0]!.id, clubs: [south.id], amount: { amount_minor: 9900, currency: "USD" } }));
  await ada.goto("/set-up/plans");
  await expect(ada.locator(".facts")).toContainText("One plan can be sold.");
});
