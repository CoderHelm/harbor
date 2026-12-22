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

/** Looks at the page on every screen, and keeps a picture of it. */
async function works(name: string) {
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
  await expect(heading("New team")).toBeVisible();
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
  await page.getByLabel("Name of your organization").fill("Tidewater Clubs");
  await expect(page.getByLabel("Address")).toHaveValue("tidewater-clubs");
  await expect(page.getByText("This address is free.")).toBeVisible();
  await expect(page.getByLabel("Country")).toHaveValue("GB");
  await page.getByLabel("Address").fill("admin");
  await expect(page.getByLabel("Address")).toHaveAccessibleDescription(/Harbor keeps that one/);
  await page.getByLabel("Address").fill("tidewater");
  await page.getByRole("button", { name: "Make team" }).click();
  await expect(page.getByLabel("Your name")).toHaveAccessibleDescription("Give your name.");
  await page.getByLabel("Your name").fill("Ada Moss");
  await page.getByLabel("Country").selectOption("NL");
  await works("new");
  await page.getByRole("button", { name: "Make team" }).click();
  await expect(page.getByRole("heading", { name: "Nothing here yet" })).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).origin).toBe(at("tidewater"));
  await works("empty");
});

test("the first club is added", async () => {
  await page.getByRole("link", { name: "Add a club" }).click();
  await expect(page.getByLabel("Time zone")).toHaveValue("Europe/Amsterdam");
  await page.getByLabel("Name").fill("Tidewater North");
  await page.getByLabel("Country").selectOption("NL");
  await expect(page.getByLabel("Currency")).toHaveValue("EUR");
  await works("club");
  await page.getByRole("button", { name: "Add club" }).click();
  await expect(page.getByRole("rowheader", { name: "Tidewater North" })).toBeVisible();
  await works("clubs");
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
  await page.getByRole("menuitem", { name: "Your teams" }).click();
  await expect(heading("Your teams")).toBeVisible();
  await page.getByRole("button", { name: "New team" }).click();
  await page.getByLabel("Name of your organization").fill("Saltmarsh");
  await page.getByLabel("Your name").fill("Ada Moss");
  await page.getByLabel("Country").selectOption("NL");
  await page.getByRole("button", { name: "Make team" }).click();
  await expect(page.getByRole("heading", { name: "Nothing here yet" })).toBeVisible({ timeout: 60_000 });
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
  await page.getByRole("link", { name: "Find another team" }).click();
  await expect(heading("Your teams")).toBeVisible();
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(heading("Sign in to Harbor")).toBeVisible();
});

test("an address without a team says so", async () => {
  const reply = await page.goto(at("nobody"));
  expect(reply!.status()).toBe(404);
  await expect(heading("There is no team here")).toBeVisible();
  await works("nobody");
  await page.getByRole("button", { name: "Find your team" }).click();
  await expect(heading("Sign in to Harbor")).toBeVisible();
  for (const [mark, words] of [["closed", "This team is closed"], ["updating", "Harbor is updating"], ["making", "This team is being made"]] as const) {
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
