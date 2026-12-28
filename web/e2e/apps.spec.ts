import AxeBuilder from "@axe-core/playwright";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { link, needsTheInventedApp } from "./sign-in";

// The server runs with the invented app in its list. It answers from the program itself, so nothing is called.
let context: BrowserContext;
let page: Page;
let files = "";

test.describe.configure({ mode: "serial", timeout: 180_000 });
test.beforeAll(async ({ browser }) => {
  context = await browser.newContext({ reducedMotion: "reduce" });
  page = await context.newPage();
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
  await needsTheInventedApp(page);
  await page.goto("/move");
  await page.getByRole("button", { name: "Start a move" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Club").fill("Harbour Lane");
  await dialog.getByLabel(/^Short name/).fill("harbour-app");
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Harbour Lane" })).toBeVisible();
  files = `${new URL(page.url()).pathname}/files`;
});
test.afterAll(async () => { await context.close(); });

/** Usable at any width and by everyone, with a picture of each. */
async function works(name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 768, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/apps-${name}-${width}-${colorScheme}.png`, fullPage: true });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} scrolls sideways at ${width}`).toBeLessThanOrEqual(0);
      const { violations } = await new AxeBuilder({ page }).analyze();
      expect.soft(violations.map((v) => `${name} ${width} ${colorScheme}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** More apps than the one, as a server would list them. All of them are invented. */
const invented = [
  { code: "gull", name: "Gull Desk", acts: true, by: "api", gives: ["clubs", "people", "contacts", "plans", "memberships", "membership_people"], lacks: [], asks: [], key: "Token", guide: [], reports: [], tried: "2030-02" },
  { code: "north-pier", name: "North Pier", acts: false, by: "files", gives: [], lacks: [{ what: "The last day billed", why: "The report does not say it. Harbor cannot know from which day to charge without it." }], asks: [], key: "", guide: ["Open Reports, then Members.", "Export it as CSV, for every location."], reports: [{ name: "Members report", headings: ["Member", "Plan", "Price"] }], tried: null },
];
const listed = async () => {
  const own = (await (await page.request.get("/v1/connectors")).json()) as object[];
  await page.route("**/v1/connectors", (route) => route.fulfill({ json: [...own, ...invented].sort((a, b) => ("name" in a && "name" in b ? String(a.name).localeCompare(String(b.name)) : 0)) }));
};

test("somebody finds the app they use, or is told what to do without it", async () => {
  await listed();
  await page.goto(files);
  await page.getByRole("link", { name: "Pick your app" }).click();
  await expect(page.getByRole("row", { name: /Gull Desk/ })).toContainText("Works together with Harbor");
  await expect(page.getByRole("row", { name: /Harbour Cloud/ })).toContainText("Brings your data over");
  await works("list");
  const search = page.getByLabel("Search the apps");
  await search.fill("pier");
  await expect(page.getByRole("row", { name: /Gull Desk/ })).toHaveCount(0);
  await search.fill("nothing like it");
  await expect(page.getByText("No app has that name here.")).toBeVisible();
  await expect(page.getByRole("link", { name: "My app is not here" })).toHaveAttribute("href", files);
  await works("list-nothing");
  await search.fill("");
  await page.getByRole("link", { name: "North Pier" }).click();
  await expect(page.getByRole("heading", { name: "Export from North Pier" })).toBeVisible();
  await works("files-only");
  await page.unroute("**/v1/connectors");
});

test("the line under the name says where the move stands, and is left out when there is nothing to say", async () => {
  await page.goto(files);
  const line = page.locator(".top p");
  await expect(line).toContainText("Moves to Harbor on");
  const address = `**/v1${new URL(page.url()).pathname.replace("/move/club/", "/moves/").replace("/files", "")}`;
  const move = (await (await page.request.get(address.slice(2))).json()) as object;
  let now = {};
  await page.route(address, (route) => route.fulfill({ json: { ...move, ...now } }));
  for (const [state, words] of [["closed", "Moved."], ["dropped", "Given up."], ["", ""]] as const) {
    now = { state };
    await page.reload();
    await expect(page.getByRole("heading", { level: 1, name: "Harbour Lane" })).toBeVisible();
    if (words) await expect(line).toHaveText(words);
    else await expect(line).toHaveCount(0);
  }
  await page.unroute(address);
});

test("a key is tried, refused, corrected, and then the app is followed", async () => {
  await page.goto(`${files}/app`);
  await page.getByRole("link", { name: "Harbour Cloud" }).click();
  await expect(page.getByLabel("API key")).toBeVisible();
  await works("connect");
  const type = async (key: string) => {
    await page.getByLabel("Account name").fill("tidewater");
    await page.getByLabel("Currency you charge in").selectOption("USD");
    await page.getByLabel("Country of your clubs").selectOption("US");
    await page.getByLabel("API key").fill(key);
  };
  await type("a-wrong-key");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("The app did not accept the key")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("a-wrong-key")).toHaveCount(0);
  await works("problem");
  await page.getByRole("link", { name: "Change", exact: true }).click();
  await expect(page.getByLabel("API key")).toHaveValue("");
  await type("harbour-key");
  await page.getByRole("button", { name: "Save and try it" }).click();
  await expect(page.getByRole("table", { name: "What we found" }).getByRole("row", { name: /^People \d/ })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole("heading", { level: 1 }), "the keyboard goes on from the heading").toBeFocused();
  await works("found");
  const top = async (name: string) => (await page.getByRole("heading", { name }).boundingBox())?.y ?? NaN;
  await page.setViewportSize({ width: 390, height: 900 });
  await expect.poll(async () => (await top("What it cannot bring")) < (await top("Keep current")), "read before the buttons on a phone").toBe(true);
  await page.setViewportSize({ width: 1440, height: 900 });
  // Not loaded: this Harbor is shared with the other tests.
  await expect(page.getByRole("button", { name: "Start reading" })).toBeEnabled();
  const now = (await (await page.request.get("/v1/connected-apps")).json()) as object[], soon = new Date(Date.now() + 3_600_000).toISOString();
  await page.route("**/v1/connected-apps", (route) => route.fulfill({ json: now.map((a) => ({ ...a, keeps: true, read_at: new Date().toISOString(), next_at: soon })) }));
  await page.reload();
  await expect(page.getByRole("button", { name: "Read now" })).toBeVisible();
  await works("following");
  await page.getByRole("button", { name: "More", exact: true }).and(page.locator(":not(.tab)")).click();
  await expect(page.getByRole("menuitem", { name: "Stop reading" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.unroute("**/v1/connected-apps");
  await page.reload();
  await page.getByRole("button", { name: "Remove the connection" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Remove it" }).click();
  await expect(page.getByLabel("Search the apps")).toBeVisible();
});
