import { type Browser, type BrowserContext, expect, type Page, test } from "@playwright/test";
import { problems } from "./readable";
import { link } from "./sign-in";

let context: BrowserContext;
let page: Page;
const trouble: string[] = [];

async function open(browser: Browser) {
  context = await browser.newContext();
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
}

test.beforeAll(async ({ browser }) => {
  await open(browser);
  await page.goto("/members?standing=owes");
  await expect(page).toHaveURL(/sign-in/);
  await page.goto("about:blank");
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });
test.describe.configure({ mode: "serial" });

test("the secret of a link to add a card is never part of a request's address", async ({ browser }) => {
  const visitor = await browser.newPage();
  const asked: string[] = [];
  visitor.on("request", (r) => asked.push(r.url()));
  await visitor.goto("/pay#made-up-secret");
  await expect(visitor.getByRole("heading", { name: "This link no longer works" })).toBeVisible();
  await expect(visitor).toHaveURL("/pay");
  await visitor.goto("/pay?sessionId=CS1");
  await expect(visitor.getByRole("heading", { name: "This link no longer works" })).toBeVisible();
  await expect(visitor).toHaveURL("/pay");
  expect(asked.filter((url) => url.includes("method-links")).length).toBeGreaterThan(1);
  expect(asked.filter((url) => new URL(url).href.split("#")[0]!.includes("made-up-secret"))).toEqual([]);
  await visitor.close();
  const elsewhere = await browser.newPage();
  await elsewhere.goto("/pay");
  await expect(elsewhere.getByRole("heading", { name: "Open your link again" })).toBeVisible();
  await elsewhere.close();
});

test("a link signs in once, and never stays in the address", async ({ browser }) => {
  const url = link();
  await page.goto(url);
  // Back to the page that was asked for before signing in.
  await expect(page.getByRole("heading", { name: "Members" })).toBeVisible();
  await expect(page).toHaveURL("/members?view=owing");
  const other = await browser.newContext();
  const second = await other.newPage();
  await second.goto(url);
  await expect(second.getByRole("alert")).toBeVisible();
  await other.close();
});

test("the overview leads to the people behind a number", async () => {
  await page.goto("/");
  await page.getByRole("link", { name: /owe money/ }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Unpaid" })).toBeVisible();
  await expect(page.getByRole("link", { name: "All", exact: true })).toHaveAttribute("aria-current", "page");
  // A company can come first.
  await page.locator('.row .lead a[href^="/members/"]').first().click();
  await page.getByRole("link", { name: "Open the full page" }).click();
  await expect(page).toHaveURL(/\/members\/[^/]+\/payments$/);
  await expect(page.getByRole("region", { name: "Balance" }).filter({ hasText: "Owes $" }).first()).toBeVisible();
  await page.getByRole("navigation", { name: "Member", exact: true }).getByRole("link", { name: "Overview", exact: true }).click();
  await expect(page.getByRole("region", { name: "Needs attention" })).toContainText("Owes $");
});

test("anyone is found from the keyboard", async () => {
  await page.goto("/plans");
  await expect(page.getByRole("heading", { name: "Products" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("Almeida");
  await expect(page.getByRole("dialog").getByRole("option").first()).toContainText("Almeida");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { level: 1 })).toContainText("Almeida");
});

test("a person is added, put right and written about, and it is all on record", async () => {
  await page.goto("/members");
  await page.getByRole("button", { name: "Add a member" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Add member" }).click();
  // Both names are marked at once.
  await expect(dialog.getByText("This is needed.")).toHaveCount(2);
  const last = `Test${Date.now()}`;
  await dialog.getByLabel("First name").fill("Wren");
  await dialog.getByLabel("Last name").fill(last);
  await dialog.getByRole("button", { name: "Add member" }).click();
  await expect(page.getByRole("heading", { name: `Wren ${last}` })).toBeVisible();
  await page.getByRole("button", { name: "Edit" }).click();
  await dialog.getByLabel("Goes by").fill("Wrenny");
  await dialog.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Goes by Wrenny")).toBeVisible();
  await page.getByRole("button", { name: "Add a note" }).click();
  await dialog.getByLabel("Note", { exact: true }).fill("Prefers mornings.");
  await dialog.getByRole("button", { name: "Save note" }).click();
  await expect(page.locator(".notes").getByText("Prefers mornings.")).toBeVisible();
  await page.getByRole("navigation", { name: "Member", exact: true }).getByRole("button", { name: /^More/ }).click();
  await page.getByRole("menuitemradio", { name: "History", exact: true }).click();
  await expect(page.getByText("preferred name:")).toContainText("Wrenny");
  await page.goto("/activity");
  await expect(page.getByRole("row").filter({ hasText: "Wrote a note about" }).first()).toContainText(`Wren ${last}`);
});

test("files are checked before anything is saved, and every row is accounted for", async () => {
  const id = `E${Date.now()}`;
  const file = (name: string, text: string) => ({ name, mimeType: "application/octet-stream", buffer: Buffer.from(text) });
  const about = { format: "harbor-import", version: 1, source: "browser-test" };
  await page.goto("/move");
  await page.getByTestId("files").setInputFiles([
    file("harbor.json", JSON.stringify(about)),
    file("clubs.csv", `id,name,time_zone,currency,country\n${id}-c,Quay Test Club,America/New_York,USD,US\n`),
    file("people.csv", `id,first_name,last_name,home_club_id\n${id}-1,Ivo,Quayside,${id}-c\n${id}-2,Una,Quayside,${id}-missing\n`),
  ]);
  await expect(page.getByRole("heading", { name: /1 is refused/ })).toBeVisible({ timeout: 20_000 });
  await expect(page.getByText("people.csv, line 3")).toBeVisible();
  await page.getByRole("button", { name: "Load 2 rows" }).click();
  await expect(page.getByRole("heading", { name: "1 row was refused" })).toBeVisible({ timeout: 20_000 });
  await expect(page.getByText("Every other row is accounted for.")).toBeVisible();
});

test("another system's files are matched, answered and loaded", async () => {
  const n = Date.now() % 1e8;
  const file = (name: string, text: string) => ({ name, mimeType: "text/csv", buffer: Buffer.from(text) });
  await page.goto("/move");
  await page.getByTestId("files").setInputFiles([
    file("Client List.csv", `Client #,Client Name,Mail,DOB,Acct Bal\n${n}1,"Quill, Ada",ada${n}@example.com,02/13/1980,45.00\n${n}2,"Quill, Cy",cy${n}@example.com,07/04/1975,0.00\n`),
    file("Active Contracts.csv", `Contract No,Client #,Package,Commenced,Contract Status,Paid Through,Monthly Rate\nK${n}1,${n}1,Quill Swim,01/15/2029,Active,02/14/2029,89.00\nK${n}2,${n}2,Quill Swim,03/01/2029,Snoozed,03/31/2029,49.00\n`),
  ]);
  const check = page.getByRole("button", { name: "Check every row" });
  await expect(check).toBeDisabled({ timeout: 20_000 });
  await expect(page.getByLabel("Client # is").first()).toHaveValue("person_id");
  await page.getByText("1 column Harbor did not match").click();
  await page.getByLabel("Mail is").selectOption("email");
  await expect(page.getByRole("heading", { name: "Ada Quill" })).toBeVisible();
  await page.getByLabel("What do you call the old system?").fill(`Old desk ${n}`);
  await page.getByLabel("Your club's name").fill(`Quill Club ${n}`);
  for (const [label, value] of [["Currency", "USD"], ["Country", "US"], ["Memberships are billed", "monthly"], ["A balance of 50.00 means", "owed"]] as const) {
    const box = page.getByLabel(label, { exact: true });
    if (await box.count()) await box.selectOption(value);
  }
  await page.getByLabel(/Snoozed/).selectOption("frozen");
  expect(await problems(page)).toEqual([]);
  await check.click();
  await page.getByRole("button", { name: /^Load/ }).click({ timeout: 20_000 });
  await expect(page.getByText("Every row is accounted for")).toBeVisible({ timeout: 20_000 });
});

test("everything can be taken out", async () => {
  await page.goto("/move");
  await page.getByRole("button", { name: "Make a copy" }).click();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download the zip" }).click({ timeout: 30_000 });
  expect((await download).suggestedFilename()).toMatch(/\.zip$/);
});

test("signing out ends the session", async () => {
  await page.goto("/");
  await page.getByRole("button", { name: /^Account of/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await page.goto("/members");
  await expect(page).toHaveURL(/sign-in/);
});
