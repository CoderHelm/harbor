import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { harbor, link } from "./sign-in";

// Follows docs/moving with the invented files, and takes its pictures. `npm run guide` puts them into the guide.
const pictures = process.env.GUIDE_PICTURES ?? "shots/guide";
const club = "Tidewater North";
let context: BrowserContext;
let page: Page;
let move = "";
const folder = join(mkdtempSync(join(tmpdir(), "harbor-")), "files");
const exports = (all = false) => readdirSync(join(folder, "exports")).map((f) => join(folder, "exports", f)).concat(all ? join(folder, "mapping.json") : []);

/** What makes a page scroll sideways, with how far it reaches out of the window. */
const tooWide = () => {
  if (document.documentElement.scrollWidth <= window.innerWidth) return [];
  const out = [...document.querySelectorAll<HTMLElement>("body *")].filter((e) => e.getBoundingClientRect().right > window.innerWidth + 0.5);
  const inner = out.filter((e) => !out.some((o) => o !== e && e.contains(o)));
  return inner.concat(out.slice(0, 1)).map((e) => `${e.tagName} ${e.className} +${Math.ceil(e.getBoundingClientRect().right - window.innerWidth)}: ${e.innerText.slice(0, 60)}`);
};

/** Usable at any width and by everyone, and pictured for the guide. */
async function fine(name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    expect.soft(await page.evaluate(tooWide), `${name} at ${width} is too wide`).toEqual([]);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect(violations.map((v) => `${name} at ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    await page.screenshot({ path: `shots/moving-${name}-${width}.png`, fullPage: !(await page.getByRole("dialog").count()) });
  }
  await page.setViewportSize({ width: 1200, height: 860 });
  await page.screenshot({ path: join(pictures, `${name}.png`) });
}
const say = async (reason: string, does: string | RegExp) => {
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").first().fill(reason);
  await dialog.getByRole("button", { name: does }).click();
  await expect(dialog).toHaveCount(0, { timeout: 15_000 });
};
/** Giving a club to another system wants a sign in from the last ten minutes. */
const signIn = async () => {
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
};
const view = (name: string) => page.getByRole("navigation", { name: "Move", exact: true }).getByRole("link", { name, exact: true }).click();

test.describe.configure({ mode: "serial" });
test.setTimeout(120_000);
test.beforeAll(async ({ browser }) => {
  execFileSync(harbor, ["import", "example", folder]);
  context = await browser.newContext({ reducedMotion: "reduce" });
  page = await context.newPage();
  await signIn();
});
test.afterAll(async () => { await context.close(); });

test("a move starts, and says what to ask for", async () => {
  await page.goto("/move");
  await page.getByRole("button", { name: "Start a move" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Club").fill(club);
  await dialog.getByLabel(/^Short name/).fill("old-system");
  await dialog.getByLabel(/^Who runs/).fill("Noor Hale");
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page.getByRole("heading", { level: 1, name: club })).toBeVisible();
  move = new URL(page.url()).pathname;
  await fine("steps-first");
  await view("Ask");
  await expect(page.getByRole("row", { name: /Everyone you have a record of/ })).toContainText("Needed");
  await fine("ask");
  await page.getByRole("button", { name: "Read the letter" }).click();
  await expect(page.getByRole("dialog")).toContainText("Please send us a complete export");
  await page.keyboard.press("Escape");
});

test("the exports are matched, checked and loaded, and the money agrees", async () => {
  await page.goto("/move");
  await page.getByTestId("files").setInputFiles(exports());
  const check = page.getByRole("button", { name: "Check every row" });
  await expect(check).toBeDisabled({ timeout: 20_000 });
  await page.getByLabel("What do you call the old system?").fill("old-system");
  for (const [label, value] of [["Currency", "USD"], ["Country", "US"], ["Memberships are billed", "monthly"], ["A balance of 50.00 means", "owed"]] as const) {
    const box = page.getByLabel(label, { exact: true });
    if (await box.count()) await box.selectOption(value);
  }
  await page.getByLabel(/Winding Down/).selectOption("active");
  await fine("match");
  await page.getByLabel(/Prospect/).selectOption({ label: "Leave these rows out" });
  await check.click();
  await expect(page.getByRole("heading", { name: /are refused/ })).toBeVisible({ timeout: 20_000 });
  await page.getByRole("button", { name: /^Load/ }).click();
  await expect(page.getByText("Every row is accounted for and all money agrees")).toBeVisible({ timeout: 30_000 });
  await fine("trial");
});

test("what stays refused gets a reason", async () => {
  await page.goto(`${move}/files`);
  const open = page.getByRole("button", { name: /^Say why/ });
  await expect(open.first()).toBeVisible();
  await fine("refused");
  while (await open.count()) {
    const left = await open.count();
    await open.first().click();
    await say("A mistake in the old system, on the list to correct there.", "Leave out");
    await expect(open).toHaveCount(left - 1);
  }
});

test("the next delivery loads by itself", async () => {
  await page.getByRole("button", { name: "Set up regular updates" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("heading", { name: "How the updates come" })).toBeVisible();
  await page.getByTestId("delivery").setInputFiles(exports());
  await expect(page.getByText(/Every row is accounted for/)).toBeVisible({ timeout: 30_000 });
  await page.goto(`${move}/files`);
  await expect(page.getByRole("table", { name: "Deliveries" }).getByRole("row", { name: /Loaded/ })).toHaveCount(1);
  await fine("files");
});

test("a database is connected once, and a mistake in it is said", async () => {
  await page.getByRole("link", { name: "Connect the database" }).click();
  await expect(page.getByLabel("Server", { exact: true })).toBeVisible();
  await fine("connect");
  // A whole connection pasted into one field is neither sent nor left on the screen.
  let sent = 0;
  await page.route("**/v1/feeds/*/connection", (route) => { sent++; return route.continue(); });
  await page.getByLabel("Server", { exact: true }).fill("postgres://harbor_reader:only-for-this-test@reports.old-system.invalid");
  await page.getByLabel("Name of the database", { exact: true }).fill("reports");
  await page.getByLabel("User", { exact: true }).fill("harbor_reader");
  await page.getByLabel("Password", { exact: true }).fill("only-for-this-test");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("may have held a password")).toBeVisible();
  await expect(page.getByLabel("Server", { exact: true })).toHaveValue("");
  expect(sent).toBe(0);
  await page.unroute("**/v1/feeds/*/connection");
  await page.getByLabel("Server", { exact: true }).fill("reports.old-system.invalid");
  await page.getByLabel("Name of the database", { exact: true }).fill("reports");
  await page.getByLabel("User", { exact: true }).fill("harbor_reader");
  await page.getByLabel("Password", { exact: true }).fill("only-for-this-test");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("There is no server called reports.old-system.invalid")).toBeVisible({ timeout: 30_000 });
  await fine("connect-problem");
  expect(await page.content()).not.toContain("only-for-this-test");
  expect(await (await page.request.get("/v1/connections")).text()).not.toContain("only-for-this-test");
  // The password is asked for again before it would go to another server.
  await page.getByRole("button", { name: "Change", exact: true }).click();
  await expect(page.getByLabel("Password", { exact: true })).toHaveValue("");
  await page.getByLabel("Server", { exact: true }).fill("other.old-system.invalid");
  await page.getByRole("button", { name: "Save and try it" }).click();
  await expect(page.getByText("Type the password again")).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();

  // What a trial finds, as a server would answer it.
  const own = (await (await page.request.get("/v1/connections")).json())[0];
  const files = [["people", 1204], ["memberships", 861], ["balances", 97]].map(([file, rows]) => ({ file, rows }));
  const shown = { ...own, problem: null, recipe: "version = 1", found: { at: new Date().toISOString(), refreshed: true, whole: true, files } };
  await page.route("**/v1/connections", (route) => route.fulfill({ json: [shown] }));
  await page.route("**/v1/connections/address", (route) => route.fulfill({ json: { can: true, address: "192.0.2.10", changing: false, problem: null } }));
  await page.reload();
  await expect(page.getByRole("row", { name: /People/ })).toContainText("1,204");
  await expect(page.getByRole("button", { name: "Start reading" })).toBeEnabled();
  await fine("connect-found");
  await page.unroute("**/v1/connections");
  await page.unroute("**/v1/connections/address");
});

test("staff compare members and say what is wrong", async () => {
  await view("Look");
  await page.getByRole("button", { name: "Pick members" }).click();
  await page.getByRole("button", { name: "Look at the next" }).click();
  await expect(page.getByRole("button", { name: "Right", exact: true })).toBeVisible();
  await fine("look");
  await page.getByRole("button", { name: "Right", exact: true }).click();
  await expect(page.getByText(/^1 of /)).toBeVisible();
  await page.getByRole("button", { name: "Wrong", exact: true }).click();
  await say("Pays 79 there, 89 here", "Save");
  await expect(page.getByRole("heading", { name: "To put right" })).toBeVisible();
  await page.keyboard.press("Escape");
});

test("two months of billing are compared, by cause", async () => {
  await view("Billing");
  const compare = async (back: number, file: string) => {
    await page.getByRole("button", { name: "Compare a month" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Month").selectOption({ index: back });
    await dialog.getByLabel(/^What your current system billed/).setInputFiles(join(folder, "billed", file));
    await dialog.getByRole("button", { name: "Compare", exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 20_000 });
  };
  await compare(1, "North, last month.csv");
  await compare(0, "North, this month.csv");
  await expect(page.getByRole("heading", { name: "Everyone on Student differs by the same amount: 3" })).toBeVisible();
  await fine("billing");
  await page.getByRole("button", { name: /^Explain it Everyone on Student/ }).click();
  await say("Students keep the price of last year until August.", "Explain");
  await expect(page.getByText(/Explained by .*Students keep/)).toBeVisible();
  await view("Steps");
  await expect(page.getByRole("row", { name: /Keep current/ })).toContainText(/The newest data is from [A-Z][a-z]{2} \d{1,2}, \d{1,2}:\d{2}\s[AP]M\./);
  await expect(page.getByRole("row", { name: /1\. Collect/ })).toContainText(/[A-Z][a-z]{2} \d{1,2}(, \d{4})? to ([A-Z][a-z]{2} )?\d{1,2}/);
  await fine("steps");
});

test("classes say who runs them, and Harbor takes one type over", async () => {
  await view("Classes");
  await page.getByRole("checkbox", { name: "Morning Swim" }).check();
  await fine("classes");
  await page.getByRole("button", { name: "Take these over" }).click();
  // The first look at the classes after the press may still come before Harbor has them.
  const classes = `**/v1/moves/${move.split("/").pop()}/classes`;
  let asked = 0, early = "";
  await page.route(classes, async (route) => {
    if (asked++ > 0) return route.continue();
    await route.fulfill({ status: 200, contentType: "application/json", body: early });
  });
  early = await (await page.request.get(classes.replace("**", ""))).text();
  await page.getByRole("dialog").getByRole("button", { name: "Take over now" }).click();
  const kinds = page.getByRole("table", { name: "Types of class" });
  await expect(kinds.getByRole("row", { name: /^Morning Swim/ })).toContainText("Harbor", { timeout: 20_000 });
  await expect(kinds.getByRole("row", { name: /^Yoga/ })).toContainText("Your current system");
  await expect(page.getByRole("table", { name: "Taken over so far" }).getByRole("row", { name: /^Morning Swim/ })).toHaveCount(1);
});

test("moving one member shows everyone who has to come along", async () => {
  await view("Switch");
  await expect(page.getByRole("table", { name: "Run sheet" }).getByRole("row")).not.toHaveCount(0);
  await fine("switch");
  await page.getByRole("button", { name: "Move some people first" }).click();
  await page.getByRole("combobox", { name: "Members" }).fill("Cy Moss");
  await page.getByRole("option", { name: /Cy Moss/ }).first().click();
  const along = page.getByRole("table", { name: "Who comes along" });
  await expect(along.getByRole("row", { name: /Ada Moss/ })).toBeVisible();
  await expect(along.getByRole("button", { name: "Leave behind Ada Moss" })).toHaveCount(0);
  await fine("people");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
});

test("the sheet has names, and desk staff are listed", async () => {
  await page.getByRole("button", { name: "Tell staff when to stop" }).click();
  await page.getByRole("dialog").getByLabel("Who").fill("Lee Marsh");
  await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("row", { name: /Tell staff when to stop/ })).toContainText("Lee Marsh");
  await page.getByRole("heading", { name: "Run sheet for the switch" }).scrollIntoViewIfNeeded();
  await page.screenshot({ path: join(pictures, "sheet.png") });
  await page.getByRole("button", { name: "Add somebody" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("Grace Lin");
  await page.getByRole("dialog").getByLabel("Email").fill("grace@example.com");
  await page.getByRole("dialog").getByRole("button", { name: "Add" }).click();
  await page.getByRole("checkbox", { name: "Grace Lin is trained" }).check();
  await expect(page.getByRole("row", { name: /Desk staff are trained/ })).toContainText("Yes");
});

const rename = async (name: string, to: string) => {
  await page.goto(`/members?search=${encodeURIComponent(name)}`);
  // Another invented member, Chidi Ito, has this name in theirs, and Harbor runs that club already.
  await page.getByRole("link", { name, exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Edit" }).click();
  await page.getByRole("dialog").getByLabel("Goes by").fill(to);
  await page.getByRole("dialog").getByRole("button", { name: "Save changes" }).click();
};

test("before the switch a member is read only, and the page says who runs them", async () => {
  await rename("Di Ito", "Dee");
  await expect(page.getByRole("dialog").getByRole("alert")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  const leave = page.getByRole("button", { name: "Leave", exact: true });
  if (await leave.count()) await leave.click();
  await expect(page.getByRole("heading", { name: "Run by your current system" })).toBeVisible();
  await fine("member");
});

test("a rehearsal goes there and back, and lists the change made in it", async () => {
  await signIn();
  await page.goto(`${move}/switch`);
  await page.getByRole("button", { name: "Rehearse", exact: true }).click();
  await page.getByRole("button", { name: "Start the rehearsal" }).click();
  await expect(page.getByRole("heading", { name: "The rehearsal is on" })).toBeVisible({ timeout: 20_000 });
  await rename("Di Ito", "Dee");
  await expect(page.getByText("Goes by Dee")).toBeVisible();
  await page.goto(`${move}/switch`);
  await page.getByRole("link", { name: "Go on with it" }).click();
  await page.getByRole("button", { name: "Go back", exact: true }).click();
  await say("Rehearsal", "Go back");
  await expect(page.getByRole("table", { name: "Changed in Harbor" })).toContainText("Dee", { timeout: 20_000 });
  await fine("back");
});

test("the club switches once every question is answered, and nobody is charged before somebody confirms", async () => {
  await signIn();
  await page.goto(`${move}/switch`);
  await expect(page.getByRole("button", { name: "Switch", exact: true })).toBeDisabled();
  const without = page.getByRole("button", { name: /^Go without/ });
  while (await without.count()) {
    const left = await without.count();
    await without.first().click();
    await say("An invented club, so nothing can go wrong.", "Go without it");
    await expect(without).toHaveCount(left - 1);
  }
  const unpaid = page.getByRole("button", { name: /^Say why nobody pays/ });
  await expect(unpaid.first()).toBeVisible();
  await fine("nobody-bills");
  while (await unpaid.count()) {
    const left = await unpaid.count();
    await unpaid.first().click();
    await say("It was given up long ago in the old system.", "Nobody pays");
    await expect(unpaid).toHaveCount(left - 1);
  }
  // Nobody can pass this one over.
  await expect(page.getByText("No file says who shares a bill.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Switch", exact: true })).toBeDisabled();
  const here = page.url();
  await page.getByRole("link", { name: "Open the last import" }).click();
  await page.getByRole("button", { name: "Nobody shares a bill" }).click();
  await fine("nobody-shares");
  await page.getByLabel("Your name").fill("Noor Hale");
  await page.getByRole("dialog").getByRole("button", { name: "Nobody shares a bill" }).click();
  await expect(page.getByText("Noor Hale wrote that nobody shares a bill")).toBeVisible();
  await page.goto(here);
  await page.getByRole("button", { name: "Switch", exact: true }).click();
  await page.getByRole("button", { name: "Switch now" }).click();
  await expect(page.getByRole("heading", { name: "Harbor runs this club, and charges nobody yet" })).toBeVisible({ timeout: 20_000 });
  await page.getByRole("link", { name: "Take them off the old billing" }).click();
  await expect(page.getByRole("table", { name: "Take them off the old billing" }).getByRole("row", { name: /Ada Moss/ })).toContainText("Family");
  await fine("off");

  // The example has nobody with a payment on its way, so the answers say so for three of them.
  const one = /\/v1\/moves\/[0-9a-f-]+$/, payers = /\/turns\/[0-9a-f-]+\/payers$/;
  await page.route(one, async (route) => {
    const answer = await route.fetch(), json = await answer.json();
    for (const t of json.turns) if (t.state === "switched" && t.what === "club" && !t.rehearsal) Object.assign(t, { confirmed_at: t.switched_at, confirmed_by: "Noor Hale" });
    await route.fulfill({ response: answer, json });
  });
  await page.route(payers, async (route) => {
    const answer = await route.fetch(), json = await answer.json();
    json.forEach((p: object, i: number) => Object.assign(p, { held: i < 3, held_minor: i < 3 ? 8900 : 0, last_charge: i < 3 ? "open" : "settled", pays_by: "bank", until: i === 1 ? "2030-02-04" : null, reason: i === 1 ? "Collected on Friday" : null }));
    await route.fulfill({ response: answer, json });
  });
  await page.reload();
  await expect(page.getByText("3 payers are billed nothing yet")).toContainText("$267.00");
  await fine("held");
  await page.getByRole("button", { name: "Choose all 3" }).click();
  await page.getByRole("button", { name: "Still on its way" }).click();
  await expect(page.getByRole("dialog").getByLabel("It will have ended on")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "It has ended" }).click();
  await expect(page.getByRole("dialog").getByText("that person pays twice")).toBeVisible();
  await expect(page.getByRole("dialog").getByRole("button", { name: "It has ended" })).toBeDisabled();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await page.unroute(one);
  await page.unroute(payers);
  await page.reload();
  await view("After");
  await expect(page.getByRole("table", { name: "Every day since the switch" }).getByRole("row")).toHaveCount(2);
  await fine("after");
});
