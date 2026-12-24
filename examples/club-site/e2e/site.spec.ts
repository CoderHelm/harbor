import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { type Page, expect, test } from "@playwright/test";

const files = process.env.HARBOR_FILES ?? "../../data/files";
const shots = process.env.SHOTS;
const harbor = process.env.VITE_HARBOR_URL ?? "http://localhost:4601";
const psql = process.env.PSQL?.split(" ");

/** Fails the test when the browser refuses or complains about anything, which is how a broken content policy shows. */
test.beforeEach(({ page }) => {
  page.on("console", (m) => {
    // A 401 or 409 is an answer the test may be about.
    if (m.type() === "error" && !m.text().includes("the server responded with a status")) throw new Error(m.text());
  });
  page.on("pageerror", (e) => {
    throw e;
  });
});

async function look(page: Page, name: string) {
  for (const [width, height] of [[1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${name} at ${width} scrolls sideways`).toBe(0);
    for (const colorScheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme });
      if (shots) await page.screenshot({ path: `${shots}/${name}-${width}-${colorScheme}.png`, fullPage: true });
      const found = await new AxeBuilder({ page }).analyze();
      expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`), `${name} at ${width}, ${colorScheme}`).toEqual([]);
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** The newest code that Harbor wrote instead of sending. */
function newestCode(): string {
  const mail = readdirSync(`${files}/mail`).map((f) => `${files}/mail/${f}`).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0]!;
  return readFileSync(mail, "utf8").match(/is (\d{4} \d{4})\./)![1]!;
}

/** Signs in on Harbor's own page, wherever the button was pressed. */
async function signIn(page: Page, email: string, name?: string) {
  await page.getByLabel("Email").fill(email);
  if (name) await look(page, `${name}-email`);
  const before = Date.now();
  await page.getByRole("button", { name: "Send me a code" }).click();
  await expect(page.getByRole("heading", { name: "Check your email" })).toBeVisible();
  if (name) await look(page, `${name}-code`);
  await expect.poll(() => { try { return Math.max(...readdirSync(`${files}/mail`).map((f) => statSync(`${files}/mail/${f}`).mtimeMs)); } catch { return 0; } }).toBeGreaterThan(before - 1000);
  await page.getByLabel("Code").fill(newestCode());
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}

/** After the first sign-in of a person the page offers a passkey, and not again for 30 days. */
const notNow = (page: Page) => page.getByRole("button", { name: "Not now" }).click();

const fresh = (who: string) => `${who}.${Date.now()}@example.com`;

test("anybody sees the classes and the prices", async ({ page }) => {
  await page.goto("/");
  await look(page, "home");
  await page.getByRole("link", { name: "See the classes" }).click();
  await expect(page.getByRole("table")).toBeVisible();
  await page.getByRole("button", { name: "Later" }).click();
  await expect(page.getByRole("row").nth(1)).toBeVisible();
  await look(page, "schedule");
  await page.goto("/join.html");
  await expect(page.getByRole("heading", { name: "Family" })).toBeVisible();
  await look(page, "plans");
});

test.describe("the docs", () => {
  // The page has its styles written into it, and this server's policy is meant for the pages of the example.
  test.use({ bypassCSP: true });
  const first = "dist/index.html", own = readFileSync(first);
  test.afterEach(() => writeFileSync(first, own));

  test("the page from the first five minutes of the docs shows the classes, in its colors", async ({ page }) => {
    const docs = readFileSync("../../docs/developers/README.md", "utf8");
    const block = (start: string) => docs.split(`\`\`\`${start}\n`)[1]!.split("\n```")[0]!;
    const html = block('html title="index.html"').replaceAll("http://localhost:4601", harbor);
    const css = block('css title="Your colors"');
    // At the address the docs name, since the key works only there, and from the server, since the browser asks where a page comes from.
    writeFileSync(first, html);
    await page.goto("/");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await page.getByRole("button", { name: "Later" }).click();
    const book = page.getByRole("button", { name: /^Book / }).first();
    await expect(book).toBeVisible();
    // The landmarks belong to the page, so an element brings none.
    for (const role of ["main", "region", "navigation", "banner", "contentinfo", "complementary"] as const) {
      await expect(page.locator("harbor-schedule").getByRole(role)).toHaveCount(0);
    }
    await look(page, "five-minutes");
    writeFileSync(first, html.replace("</style>", `${css}\n</style>`));
    await page.reload();
    await page.getByRole("button", { name: "Later" }).click();
    await expect(book).toHaveCSS("border-radius", "6px");
    await look(page, "five-minutes-colors");
    // Members come back to the same page, as the docs say.
    await book.click();
    await expect(page.getByLabel("Email")).toBeVisible();
  });
});

test("the whole way by keyboard, from a class to a new member's booking", async ({ page }) => {
  await page.goto("/classes.html");
  await page.getByRole("button", { name: "Later" }).focus();
  await page.keyboard.press("Enter");
  const first = page.getByRole("button", { name: /^Book / }).first();
  await expect(first).toBeVisible();
  const day = await page.getByRole("heading", { level: 1 }).textContent();
  await first.focus();
  await page.keyboard.press("Enter");
  await signIn(page, fresh("noor"), "sign-in");
  await expect(page.getByRole("heading", { name: "Your details" })).toBeVisible();
  await page.getByLabel("First name").fill("Noor");
  await page.getByLabel("Last name").fill("Ito");
  await page.getByLabel("Birth date").fill("1990-04-05");
  await look(page, "sign-in-new");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Sign in faster next time?" })).toBeVisible();
  await look(page, "sign-in-passkey");
  await notNow(page);
  // Back on the class page, on the day that was open, with nothing of the way there left in the address.
  await page.waitForURL("**/classes.html");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(day!);
  const again = page.getByRole("button", { name: /^Book / }).first();
  await expect(again).toBeEnabled();
  const row = page.getByRole("row", { name: (await again.getAttribute("aria-label"))!.replace(/^Book (.*),.*$/, "$1") });
  const [, left, of] = (await row.textContent())!.match(/(\d+) of (\d+) left/)!;
  await again.click();
  await expect(page.getByText(/ is booked, /)).toBeVisible();
  await expect(page.getByText("Booked: Noor")).toBeVisible();
  await expect(row).toContainText(left === "1" ? "Full" : `${Number(left) - 1} of ${of} left`);
  await look(page, "schedule-booked");
  await page.getByRole("button", { name: /^Cancel / }).first().click();
  await expect(page.getByText(/ is booked, /)).toHaveCount(0);
  await look(page, "schedule-cancel");
  await page.getByRole("button", { name: "Keep it" }).click();
  await page.reload();
  await page.getByRole("link", { name: "Your account" }).click();
  await expect(page.getByText("Coming up")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Cancel / })).toBeVisible();
});

test("somebody new joins, sees the account, freezes and signs out", async ({ page }) => {
  await page.goto("/join.html");
  await page.getByRole("button", { name: "Join Family" }).click();
  await look(page, "join-signed-out");
  await page.getByRole("button", { name: "Continue with your email" }).click();
  await signIn(page, fresh("omar"));
  await page.getByLabel("First name").fill("Omar");
  await page.getByLabel("Last name").fill("Haddad");
  await page.getByLabel("Birth date").fill("1985-04-05");
  await page.getByRole("button", { name: "Continue" }).click();
  await notNow(page);
  await page.waitForURL("**/join.html");
  const pay = page.getByRole("button", { name: /^Join and pay \$/ });
  await expect(pay).toBeEnabled();
  await look(page, "join");
  await pay.click();
  await page.waitForURL("**/account.html?payment=done");
  await expect(page.getByRole("heading", { name: "Omar Haddad" })).toBeVisible();
  await expect(page.getByText(/^Family, \$/)).toBeVisible();
  await page.getByRole("button", { name: "Freeze" }).click();
  const until = new Date(Date.now() + 30 * 86_400_000).toISOString().slice(0, 10);
  await page.getByLabel("Last day").fill(until);
  await page.getByRole("group", { name: "Freeze" }).getByRole("button", { name: "Freeze" }).click();
  await expect(page.getByText("You pay nothing for those days.")).toBeVisible();
  await look(page, "account-freeze");
  await page.getByRole("button", { name: "Freeze the membership" }).click();
  await expect(page.getByText("Done. We have sent it to the club.")).toBeVisible();
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("button", { name: "Sign in" })).toBeVisible();
  await look(page, "account-signed-out");
});

test("two tabs can both sign in, coming from another site", async ({ context }) => {
  // localhost and 127.0.0.1 are different sites to a browser, as a club's site and its Harbor are.
  const site = "http://localhost:4620/account.html", email = fresh("tess");
  const tabs = [await context.newPage(), await context.newPage()];
  for (const tab of tabs) {
    await tab.goto(site);
    await tab.getByRole("button", { name: "Sign in" }).click();
    await expect(tab.getByLabel("Email")).toBeVisible();
  }
  for (const [n, tab] of tabs.entries()) {
    await signIn(tab, email);
    if (n === 0) {
      await tab.getByLabel("First name").fill("Tess");
      await tab.getByLabel("Last name").fill("Okoro");
      await tab.getByLabel("Birth date").fill("1988-04-05");
      await tab.getByRole("button", { name: "Continue" }).click();
      await notNow(tab);
    }
    await tab.waitForURL(site);
    await expect(tab.getByRole("heading", { name: "Tess Okoro" })).toBeVisible();
  }
});

test("a family's account shows what is due, the children and the receipts", async ({ page }) => {
  test.skip(!psql, "needs PSQL to find a member of the demo who owes something");
  const find = "SELECT lower(c.value) FROM billing.account a JOIN people.person_contact c ON c.person_id = a.person_id AND c.kind = 'email' JOIN people.relationship r ON r.from_person_id = a.person_id AND r.kind = 'guardian' WHERE (SELECT sum(amount_minor) FROM billing.ledger_entry e WHERE e.account_id = a.id AND e.ledger_code = 'receivable') > 0 AND EXISTS (SELECT 1 FROM memberships.membership m WHERE m.account_id = a.id AND m.state = 'active') ORDER BY 1 LIMIT 1";
  const email = execFileSync(psql![0]!, [...psql!.slice(1), "-Atc", find]).toString().trim();
  await page.goto("/account.html");
  await page.getByRole("button", { name: "Sign in" }).click();
  await signIn(page, email);
  // Somebody of the demo, who may have signed in before.
  const due = page.getByText(/ is due$/);
  await expect(page.getByRole("button", { name: "Not now" }).or(due)).toBeVisible();
  if (!(await due.isVisible())) await notNow(page);
  await expect(due).toBeVisible();
  await expect(page.getByRole("heading", { name: "Children" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Receipts" })).toBeVisible();
  await expect(page.getByRole("status")).toHaveCount(0);
  await look(page, "account");
  await page.goto("/classes.html");
  await page.getByRole("button", { name: "Later" }).click();
  await page.getByRole("button", { name: /^Book / }).first().click();
  await expect(page.getByText("Who is it for?")).toBeVisible();
  await look(page, "schedule-family");
});

test("the page of the club's own code works with only the hooks", async ({ page }) => {
  await page.goto("/own.html");
  await expect(page.getByRole("button", { name: /^Take a place/ }).first()).toBeVisible();
  await expect(page.locator(".hb-table")).toHaveCount(0);
  await look(page, "own");
});

test("a page without React has the same elements from one script", async ({ page }) => {
  await page.goto("/plain.html");
  await expect(page.getByRole("table")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Family" })).toBeVisible();
  await look(page, "plain");
  // The site's own rules for headings do not reach in, and ours do not reach out.
  const sizes = await page.evaluate(() => {
    const inside = document.querySelector("harbor-memberships")!.shadowRoot!.querySelector("h3")!;
    return [getComputedStyle(inside).fontSize, getComputedStyle(document.querySelector("main > h2")!).fontSize];
  });
  expect(sizes).toEqual(["16px", "21px"]);
  // Late in the evening nothing of today is left to book.
  await page.getByRole("button", { name: "Later" }).click();
  await page.getByRole("button", { name: /^Book / }).first().click();
  await expect(page.getByLabel("Email")).toBeVisible();
});

test("a rude site's styles do not change the elements", async ({ page }) => {
  await page.goto("/classes.html");
  await expect(page.getByRole("table")).toBeVisible();
  const read = () => page.evaluate(() => [".hb-title", ".hb-day", ".hb-button", ".hb-strong"].map((s) => {
    const c = getComputedStyle(document.querySelector(s)!);
    return [c.font, c.color, c.margin, c.padding, c.textTransform, c.backgroundColor, c.letterSpacing, c.border];
  }));
  const before = await read();
  await page.evaluate(() => {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync("button,h1,h2,span,div,p{font:italic 40px serif;color:lime;margin:30px;padding:30px;text-transform:uppercase;letter-spacing:4px;background:pink;border:9px dotted red}main button:hover,main button{color:red}");
    document.adoptedStyleSheets = [sheet];
  });
  expect(await read()).toEqual(before);
});

test("the reference of the API reads well", async ({ page }) => {
  await page.goto(`${harbor}/v1/reference`);
  await expect(page.getByRole("heading", { name: "Harbor API" })).toBeVisible();
  await page.getByText("Book a class").first().click();
  await page.evaluate(() => window.scrollTo(0, 0));
  await look(page, "reference");
  await page.getByRole("link", { name: "People" }).click();
  await expect(page.getByRole("heading", { level: 2, name: "People" })).toBeVisible();
  await page.locator("summary").first().click();
  await look(page, "reference-people");
});
