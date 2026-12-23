import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";

/** `harbor serve --teams teams.localhost:4627`, beside the install the other tests use. */
const base = process.env.HARBOR_TEAMS_URL ?? "http://teams.localhost:4627";
const at = (address: string) => base.replace("://", `://${address}.`);
const mail = join(process.env.HARBOR_TEAMS_FILES ?? "../data/teams", "mail/requests");
let context: BrowserContext;
let page: Page;
const trouble: string[] = [];

test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ locale: "en-GB", timezoneId: "Europe/Amsterdam" });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial", timeout: 120_000 });

/** The link in the newest email to somebody. The server leaves its emails in a folder here. */
async function linkFor(email: string) {
  let found: string | undefined;
  await expect.poll(() => {
    const all = readdirSync(mail).toSorted().map((f) => JSON.parse(readFileSync(join(mail, f), "utf8")) as { to: string; text: string });
    return (found = all.filter((m) => m.to === email).at(-1)?.text.match(/https?:\S+#\S+/)?.[0]);
  }).toBeTruthy();
  return found!;
}

/** The code in the newest email to somebody. */
async function codeFor(email: string) {
  let found: string | undefined;
  await expect.poll(() => {
    const all = readdirSync(mail).toSorted().map((f) => JSON.parse(readFileSync(join(mail, f), "utf8")) as { to: string; text: string });
    return (found = all.filter((m) => m.to === email).at(-1)?.text.match(/^\d{6}/)?.[0]);
  }).toBeTruthy();
  return found!;
}

/** Looks at the page on every screen, and keeps a picture of it. */
async function works(name: string) {
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/teams-${name}-${width}-${colorScheme}.png`, fullPage: true });
      // Soft, so every width is looked at. The test still fails.
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
      const { violations } = await new AxeBuilder({ page }).analyze();
      expect.soft(violations.map((v) => `${width} ${colorScheme}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
}
const heading = (name: string | RegExp, of = page) => of.getByRole("heading", { level: 1, name });

test("while sign up is closed the page says how to ask", async () => {
  await page.route("**/v1/hosting/start", (route) => route.fulfill({ json: { open: false, terms: null, base: "teams.localhost" } }));
  await page.goto(`${base}/start`);
  await expect(heading("By invitation")).toBeVisible();
  await expect(page.getByText("ask whoever runs this server")).toBeVisible();
  await expect(page.getByRole("link", { name: "Host it yourself" })).toBeVisible();
  await page.unrouteAll();
  await page.route("**/v1/hosting/start", (route) => route.fulfill({ json: { open: false, terms: null, base: "app.harborforclubs.com" } }));
  await page.reload();
  await expect(page.getByRole("link", { name: "ask us on GitHub" })).toBeVisible();
  await works("start-closed");
  await page.unrouteAll();
});

test("somebody goes from the first page to a working Harbor alone", async () => {
  await page.goto(`${base}/start`);
  await expect(heading("Start with Harbor")).toBeVisible();
  await works("start");
  await page.getByLabel("Name of your organization").fill("Harbor Point");
  await page.getByLabel("Address").fill("point");
  await expect(page.getByText("This address is free.")).toBeVisible();
  await page.getByLabel("Your name").fill("Cleo Hart");
  await page.getByLabel("Your email").fill("cleo@example.com");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("checkbox")).toHaveAccessibleDescription(/agree to them first/);
  await page.getByRole("checkbox").check();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(heading("Check your email")).toBeVisible();
  await works("code");
  const code = await codeFor("cleo@example.com");
  await page.getByLabel("Code").fill(code === "000000" ? "000001" : "000000");
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(page.getByLabel("Code")).toHaveAccessibleDescription(/not the code/);
  await page.getByLabel("Code").fill(code);
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(heading("Welcome to Harbor Point")).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).origin).toBe(at("point"));
  await works("first-steps");
});

test("the page that waits says how far it is", async () => {
  const team = { id: "0199c000-0000-7000-8000-000000000001", name: "Saltmarsh", host: "saltmarsh.teams.localhost", state: "making", step: "accounts", slow: false, ends_at: null };
  await page.route("**/v1/hosting/teams/*", (route) => route.fulfill({ json: team }));
  await page.route("**/v1/hosting/session", (route) => route.fulfill({ json: { email: "cleo@example.com", base: "teams.localhost", teams: [team], may_make: true, terms: null } }));
  await page.goto(base);
  await page.getByRole("button", { name: "Saltmarsh" }).click();
  await expect(heading("Making Saltmarsh")).toBeVisible();
  await expect(page.getByRole("listitem").nth(1)).toHaveAttribute("aria-current", "step");
  await works("waiting");
  await page.unrouteAll();
});

test("invented people come and go", async () => {
  await page.goto(at("point"));
  await page.getByRole("button", { name: "Add invented people" }).click();
  await expect(page.getByText("The people here are invented.")).toBeVisible({ timeout: 90_000 });
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
  await works("invented");
  await page.getByRole("button", { name: "Take them out" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await works("take-out");
  await page.getByRole("dialog").getByRole("button", { name: "Take them out" }).click();
  await expect(heading("Welcome to Harbor Point")).toBeVisible({ timeout: 90_000 });
});

test("while a team is being restored every page says so", async () => {
  const team = await (await page.request.get(`${at("point")}/v1/team`)).json();
  await page.route("**/v1/team", (route) => route.fulfill({ json: { ...team, doing: "restore" } }));
  await page.goto(at("point"));
  await expect(page.getByRole("region", { name: "About this organization" })).toContainText("This organization is being restored to an earlier time.");
  await page.unrouteAll();
});

test("a team is deleted by its administrator, and opened again", async () => {
  await page.goto(`${at("point")}/settings/team`);
  await expect(heading("Your organization")).toBeVisible();
  await works("your-team");
  await page.getByRole("button", { name: "Delete the organization" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Delete the organization" }).click();
  await expect(dialog.getByRole("alert")).toContainText("not the name of the organization");
  await dialog.getByLabel("Type Harbor Point to go on").fill("Harbor Point");
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await works("delete");
  await dialog.getByRole("button", { name: "Delete the organization" }).click();
  await expect(heading("Your organizations")).toBeVisible();
  await page.getByRole("button", { name: "Harbor Point" }).click();
  await works("closed-team");
  await page.getByRole("button", { name: "Open it again" }).click();
  await expect(page).toHaveURL(new RegExp(`^${at("point")}`));
  await page.goto(base);
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(heading("Sign in to Harbor")).toBeVisible();
});

test("an email is proven by a link", async () => {
  await page.goto(base);
  await expect(heading("Sign in to Harbor")).toBeVisible();
  await works("email");
  await page.getByLabel("Email").fill("not an email");
  await page.getByRole("button", { name: "Email me a link" }).click();
  await expect(page.getByLabel("Email")).toHaveAccessibleDescription(/does not look like/);
  await page.getByLabel("Email").fill("ada@example.com");
  await page.keyboard.press("Enter");
  await expect(heading("Check your email")).toBeVisible();
  await works("sent");
  const link = await linkFor("ada@example.com");
  await page.goto("about:blank");
  await page.goto(link);
  await expect(heading("No organizations yet")).toBeVisible();
  // Not left in the address, and of no use to anybody else.
  expect(page.url()).toBe(`${base}/`);
  const other = await context.browser()!.newContext();
  const second = await other.newPage();
  await second.goto(link);
  await expect(second.getByRole("alert")).toContainText("already used");
  await expect(second.getByLabel("Email")).toBeVisible();
  await other.close();
});

test("a team is made, and whoever made it is in it", async () => {
  await page.getByRole("button", { name: "New organization" }).click();
  await expect(heading("New organization")).toBeVisible();
  await page.getByLabel("Name of your organization").fill("Tidewater Clubs");
  await expect(page.getByLabel("Address")).toHaveValue("tidewater-clubs");
  await expect(page.getByText("This address is free.")).toBeVisible();
  await expect(page.getByLabel("Country")).toHaveValue("GB");
  await page.getByLabel("Address").fill("admin");
  await expect(page.getByLabel("Address")).toHaveAccessibleDescription(/Harbor keeps that one/);
  await page.getByLabel("Address").fill("tidewater");
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(page.getByLabel("Your name")).toHaveAccessibleDescription("Give your name.");
  await page.getByLabel("Your name").fill("Ada Moss");
  await page.getByLabel("Country").selectOption("NL");
  await page.getByRole("checkbox").check();
  await works("new");
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(heading("Welcome to Tidewater Clubs")).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).origin).toBe(at("tidewater"));
  await works("empty");
});

test("the first club is added", async () => {
  await page.getByRole("link", { name: /^Add a club/ }).click();
  await expect(page.getByLabel("Time zone")).toHaveValue("Europe/Amsterdam");
  await page.getByLabel("Name").fill("Tidewater North");
  await page.getByLabel("Country").selectOption("NL");
  await expect(page.getByLabel("Currency")).toHaveValue("EUR");
  await works("club");
  await page.getByRole("button", { name: "Add club" }).click();
  await expect(page.getByRole("rowheader", { name: "Tidewater North" })).toBeVisible();
  await works("clubs");
  // What has no room in the bar is one press away, and the open page stays in sight.
  await page.setViewportSize({ width: 1024, height: 900 });
  const bar = page.getByRole("navigation", { name: "Settings" });
  await expect(bar.getByRole("link", { name: "Clubs" })).toBeInViewport({ ratio: 1 });
  await bar.getByRole("button", { name: "More in Settings" }).click();
  await page.getByRole("menuitem", { name: "Support" }).click();
  await expect(bar.getByRole("link", { name: "Support" })).toBeInViewport({ ratio: 1 });
  await expect(bar.getByRole("link", { name: "Your organization" })).toBeHidden();
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(bar.getByRole("button", { name: "More in Settings" })).toBeHidden();
  await expect(bar.getByRole("link", { name: "Your organization" })).toBeVisible();
  // What is done is marked, and the rest is still there to do.
  await page.goto(at("tidewater"));
  await expect(page.getByRole("row", { name: /^Add a club/ })).toContainText("Done");
  await expect(page.getByRole("row", { name: /^Bring your files/ })).not.toContainText("Done");
  await works("one-step-done");
});

test("support is let in for a time, and out again", async () => {
  await page.goto(`${at("tidewater")}/settings/support`);
  await page.getByLabel("For how long").selectOption("24");
  await works("support");
  await page.getByRole("button", { name: "Let support in" }).click();
  await expect(page.getByText("Let in by")).toBeVisible();
  await works("support-in");
  await page.getByRole("button", { name: "End it now" }).click();
  await expect(page.getByRole("button", { name: "Let support in" })).toBeVisible();
  // Whoever runs the server updates it, so there is no page for it.
  await expect(page.getByRole("link", { name: "Updates" })).toHaveCount(0);
});

test("a second team is beside the first, and shares nothing with it", async () => {
  await page.getByRole("button", { name: /^Account of/ }).click();
  await page.getByRole("menuitem", { name: "Your organizations" }).click();
  await expect(heading("Your organizations")).toBeVisible();
  await page.getByRole("button", { name: "New organization" }).click();
  await page.getByLabel("Name of your organization").fill("Saltmarsh");
  await page.getByLabel("Your name").fill("Ada Moss");
  await page.getByLabel("Country").selectOption("NL");
  await page.getByRole("checkbox").check();
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(heading("Welcome to Saltmarsh")).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).origin).toBe(at("saltmarsh"));
  // Signed in to both, each with its own.
  await page.goto(`${at("tidewater")}/settings/clubs`);
  await expect(page.getByRole("rowheader", { name: "Tidewater North" })).toBeVisible();
  await page.goto(`${at("saltmarsh")}/settings/clubs`);
  await expect(page.getByRole("heading", { name: "No clubs yet" })).toBeVisible();
  await page.goto(base);
  await expect(page.getByRole("button", { name: "Saltmarsh" })).toBeVisible();
  await works("list");
  await page.getByRole("button", { name: "Tidewater Clubs" }).click();
  await expect(page).toHaveURL(`${at("tidewater")}/`);
});

test("signed out of one team, its page says which team it is", async () => {
  await page.getByRole("button", { name: /^Account of/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(heading("Sign in to Tidewater Clubs")).toBeVisible();
  await works("sign-in");
  await page.getByRole("link", { name: "Find another organization" }).click();
  await expect(heading("Your organizations")).toBeVisible();
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(heading("Sign in to Harbor")).toBeVisible();
});

test("an address without a team says so", async () => {
  const reply = await page.goto(at("nobody"));
  expect(reply!.status()).toBe(404);
  await expect(heading("There is no organization here")).toBeVisible();
  await works("nobody");
  await page.getByRole("button", { name: "Find your organization" }).click();
  await expect(heading("Sign in to Harbor")).toBeVisible();
  for (const [mark, words] of [["closed", "This organization is closed"], ["updating", "Harbor is updating"], ["making", "This organization is being made"]] as const) {
    await page.route("**/*", async (route) => {
      if (route.request().resourceType() !== "document") return route.continue();
      const answer = await route.fetch();
      return route.fulfill({ response: answer, body: (await answer.text()).replace(/data-hosting="\w+"/, `data-hosting="${mark}"`) });
    });
    await page.goto(at("nobody"));
    await expect(heading(words)).toBeVisible();
    await works(mark);
    await page.unrouteAll();
  }
});
