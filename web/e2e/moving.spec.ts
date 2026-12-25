import { execFile, execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { picture, type Shows } from "./guide";
import { problems } from "./readable";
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

/** Usable at any width and by everyone, and pictured for the guide where a page of it shows this. */
async function fine(name: string, shows?: Shows) {
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    expect.soft(await page.evaluate(tooWide), `${name} at ${width} is too wide`).toEqual([]);
    expect((await problems(page)).map((v) => `${name} at ${width}: ${v}`)).toEqual([]);
    await page.screenshot({ path: `shots/moving-${name}-${width}.png`, fullPage: !(await page.getByRole("dialog").count()), scale: "css" });
  }
  await page.setViewportSize({ width: 1200, height: 860 });
  if (shows) await picture(page, pictures, name, shows);
}
const section = (name: string) => (on: Page) => on.locator("section").filter({ has: on.getByRole("heading", { name, exact: true }) }).last();
const dialog = (on: Page) => on.getByRole("dialog").last();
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
/** Four stand side by side, and the others behind one button. */
const view = async (name: string) => {
  const tabs = page.getByRole("navigation", { name: "Move", exact: true }), tab = tabs.getByRole("link", { name, exact: true });
  await expect(tabs).toBeVisible();
  if (await tab.count()) return tab.click();
  await tabs.getByRole("button", { name: /^More/ }).click();
  await page.getByRole("menuitemradio", { name, exact: true }).click();
};

test.describe.configure({ mode: "serial" });
test.setTimeout(120_000);
test.beforeAll(async ({ browser }) => {
  execFileSync(harbor, ["import", "example", folder]);
  context = await browser.newContext({ reducedMotion: "reduce", deviceScaleFactor: 2 });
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
  await fine("ask", { high: 760 });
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
  await fine("match", { high: 900 });
  await page.getByLabel(/Prospect/).selectOption({ label: "Leave these rows out" });
  await check.click();
  await expect(page.getByRole("heading", { name: /are refused/ })).toBeVisible({ timeout: 20_000 });
  await page.getByRole("button", { name: /^Load/ }).click();
  await expect(page.getByText("Every row is accounted for and all money agrees")).toBeVisible({ timeout: 30_000 });
  await fine("trial", { high: 800 });
});

test("what stays refused gets a reason", async () => {
  await page.goto(`${move}/files`);
  const open = page.getByRole("button", { name: /^Say why/ });
  await expect(open.first()).toBeVisible();
  await fine("refused", { part: section("Refused rows") });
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
  await fine("files", { high: 900 });
});

test("a program sends a delivery with the commands of the guide", async ({ baseURL }) => {
  const guide = readFileSync("../docs/moving/by-a-program.md", "utf8");
  const [where, pack, announce, put, there, look] = [...guide.matchAll(/```sh\n(.*?)```/gs)].map((m) => m[1]!);
  expect(where).toMatch(/^export HARBOR=\S+\nexport HARBOR_KEY=\S+\n$/);
  const made = await page.request.post("/v1/keys", {
    headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data: { name: "Nightly export", permissions: ["imports.run"], expires_at: new Date(Date.now() + 90 * 864e5).toISOString() },
  });
  expect(made.status(), await made.text()).toBe(201);
  const { key } = await made.json();
  const run = async (script: string, more = {}) =>
    (await promisify(execFile)("bash", ["-euo", "pipefail", "-c", script], { cwd: folder, env: { ...process.env, HARBOR: baseURL, HARBOR_KEY: key, ...more } })).stdout;

  const ID = (await run(`{ ${pack}${announce}${put}${there}} >/dev/null\necho "$ID"`)).trim();
  await expect.poll(async () => JSON.parse(await run(look!, { ID })), { timeout: 60_000 }).toEqual({ state: "done", held_why: [], failure: null, refused: expect.any(Number) });

  let sent: { key?: unknown; size: number; method?: string } | undefined;
  const storage = createServer(async (request, reply) => {
    let size = 0;
    for await (const part of request) size += part.length;
    sent = { key: request.headers["x-api-key"], size, method: request.method };
    reply.end();
  }).listen(0, "127.0.0.1");
  await new Promise((ready) => storage.once("listening", ready));
  await run(put!, { URL: `http://127.0.0.1:${(storage.address() as AddressInfo).port}/file` });
  storage.close();
  expect(sent, "storage never gets the key").toEqual({ key: undefined, size: readFileSync(join(folder, "export.zip")).length, method: "PUT" });
});

test("staff compare members and say what is wrong", async () => {
  await view("Look");
  await page.getByRole("button", { name: "Pick members" }).click();
  await page.getByRole("button", { name: "Look at the next" }).click();
  await expect(page.getByRole("button", { name: "Right", exact: true })).toBeVisible();
  await fine("look", { part: (on) => on.locator(".drawer"), tall: 780 });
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
  await fine("billing", { high: 900 });
  await page.getByRole("button", { name: /^Explain it Everyone on Student/ }).click();
  await say("Students keep the price of last year until August.", "Explain");
  await expect(page.getByText(/Explained by .*Students keep/)).toBeVisible();
  await view("Steps");
  await expect(page.getByRole("row", { name: /Keep current/ })).toContainText(/The newest data is from [A-Z][a-z]{2} \d{1,2}, \d{1,2}:\d{2}\s[AP]M\./);
  await expect(page.getByRole("row", { name: /1\. Collect/ })).toContainText(/[A-Z][a-z]{2} \d{1,2}(, \d{4})? to ([A-Z][a-z]{2} )?\d{1,2}/);
  await fine("steps", { high: 900 });
});

test("classes say who runs them, and Harbor takes one type over", async () => {
  await view("Classes");
  await page.getByRole("checkbox", { name: "Morning Swim" }).check();
  await fine("classes", { high: 520 });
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
  await fine("switch", { high: 860 });
  await page.getByRole("button", { name: "Move some people first" }).click();
  await page.getByRole("combobox", { name: "Members" }).fill("Cy Moss");
  await page.getByRole("option", { name: /Cy Moss/ }).first().click();
  const along = page.getByRole("table", { name: "Who comes along" });
  await expect(along.getByRole("row", { name: /Ada Moss/ })).toBeVisible();
  await expect(along.getByRole("button", { name: "Leave behind Ada Moss" })).toHaveCount(0);
  await fine("people", { part: dialog, high: 900 });
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
});

test("the sheet has names, and desk staff are listed", async () => {
  const lines = page.getByRole("table", { name: "Run sheet" }).locator("tbody").getByRole("row");
  for (let n = 0; n < await lines.count(); n++) {
    const who = ["Lee Marsh", "Noor Hale", "Grace Lin"][n % 3]!;
    await lines.nth(n).getByRole("button").first().click();
    await page.getByRole("dialog").getByLabel("Who").fill(who);
    await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
    await expect(lines.nth(n)).toContainText(who);
  }
  await picture(page, pictures, "sheet", { part: section("Run sheet for the switch"), high: 900 });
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
  await page.getByRole("grid", { name: "Members" }).getByRole("link", { name, exact: true }).click();
  await page.getByRole("link", { name: "Open the full page" }).click();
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
  await fine("back", { part: section("Changed in Harbor") });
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
  await page.getByRole("button", { name: "Switch", exact: true }).click();
  await page.getByRole("button", { name: "Switch now" }).click();
  await expect(page.getByRole("heading", { name: "Harbor runs this club, and charges nobody yet" })).toBeVisible({ timeout: 20_000 });
  await page.getByRole("link", { name: "Take them off the old billing" }).click();
  await expect(page.getByRole("table", { name: "Take them off the old billing" }).getByRole("row", { name: /Ada Moss/ })).toContainText("Family");
  await fine("off", { part: section("Take them off the old billing"), high: 560 });
  await view("After");
  await expect(page.getByRole("table", { name: "Every day since the switch" }).getByRole("row")).toHaveCount(2);
  await fine("after", { high: 640 });
});
