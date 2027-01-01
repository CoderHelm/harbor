import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { portrait } from "./portrait";
import { harbor, link } from "./sign-in";

// A club works in Harbor while an invented system still decides, and switches in the middle of what people do.
const other = process.env.OLD_SYSTEM_BIN ?? "../target/debug/examples/old_system";
const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const starts = `${day(1)}T15:00:00Z`;
const people = [["L1", "Lena", "Fox"], ["L2", "Omar", "Reed"], ["L3", "Ivy", "Nolan"], ["L4", "Theo", "Marsh"]] as const;
const files: Record<string, string> = {
  "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source: "east" }),
  "clubs.csv": "id,name,time_zone,currency,country\nE1,Tidewater East,America/New_York,USD,US\n",
  "people.csv": `id,first_name,last_name,birth_date,home_club_id\n${people.map(([id, a, b]) => `${id},${a},${b},1988-04-0${id[1]},E1`).join("\n")}\n`,
  "plans.csv": "id,name,billing_cadence\nmonthly,East Club,monthly\n",
  "memberships.csv": `id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\n${people.map(([id]) => `M${id},${id},E1,monthly,active,2024-01-01,80.00,USD,2030-05-31`).join("\n")}\n`,
  "membership_people.csv": `id,membership_id,person_id,role\n${people.map(([id]) => `X${id},M${id},${id},holder`).join("\n")}\n`,
  "class_types.csv": "id,name,minutes,capacity\nR,East Rowing,45,10\n",
  "class_sessions.csv": `id,class_type_id,club_id,starts_at,capacity\nS1,R,E1,${starts},10\n`,
};
let context: BrowserContext;
let page: Page;
let system: ChildProcess;
let there = "";
let club = "";
let session = "";
let move = "";
const ids: Record<string, string> = {};

const headers = () => ({ "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID() });
const get = async <T>(path: string): Promise<T> => (await page.request.get(path)).json();
const post = (path: string, data: unknown) => page.request.post(path, { headers: headers(), data });
async function tell(path: string, method: "POST" | "PUT", body?: unknown) {
  const said = await fetch(`${there}/clubs/${club}/${path}`, { method, headers: { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
  expect(said.ok, `${path}: ${said.status}`).toBe(true);
}
const inside = async () => (await (await fetch(`${there}/clubs/${club}/system`)).json()).system as { bookings: Record<string, { person: string; state: string }>; payments: { person: string; amount_minor: number }[] };
const book = (person: string) => post("/v1/bookings", { session_id: session, person_id: ids[person], or_wait: true });
/** With a photo the desk checks them in at once. */
let face: Buffer;
const photograph = async (person: string) => expect((await page.request.put(`/v1/people/${ids[person]}/photo`, { headers: { ...headers(), "content-type": "image/png" }, data: face })).status()).toBe(204);
/** Everybody in the other system, with a membership for all but these. */
const theirs = (without: string[] = []) => ({
  people: Object.fromEntries(people.map(([id, first_name, last_name]) => [id, { details: { first_name, last_name }, owes_minor: 8000 }])),
  memberships: Object.fromEntries(people.filter(([id]) => !without.includes(id)).map(([id]) => [`M${id}`, { person: id, plan: "monthly", starts_on: "2024-01-01", ends_on: null, frozen: null, mark: null }])),
  sessions: { S1: { places: 10, line: 0, starts_at: starts } },
});
const signIn = async () => {
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
};

/** Usable at any width, in the dark and by everyone. */
async function fine(name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const [colorScheme, width] of [["light", 1728], ["light", 1440], ["light", 1024], ["light", 390], ["dark", 1440], ["dark", 390]] as const) {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${name} at ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    expect.soft(await page.locator(".views .here").evaluateAll((all) => all.filter((x) => { const r = x.getBoundingClientRect(); return r.left < 0 || r.right > window.innerWidth; }).length), `${name}: the open tab is in sight at ${width}`).toBe(0);
    const whole = !(await page.getByRole("dialog").count());
    // The head of the page stays in sight, so a whole page is drawn from its top.
    if (whole) await page.evaluate(() => window.scrollTo(0, 0));
    await page.screenshot({ path: `shots/front-${name}-${width}-${colorScheme}.png`, fullPage: whole });
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1200, height: 860 });
}

test.describe.configure({ mode: "serial" });
test.setTimeout(150_000);
test.beforeAll(async ({ browser }) => {
  face = await portrait(browser);
  const folder = mkdtempSync(join(tmpdir(), "harbor-east-"));
  for (const [name, text] of Object.entries(files)) writeFileSync(join(folder, name), text);
  execFileSync(harbor, ["import", "run", folder]);
  system = spawn(other, { stdio: ["ignore", "pipe", "inherit"] });
  there = await new Promise<string>((ready, no) => { system.stdout!.once("data", (d) => ready(String(d).trim())); system.once("error", no); });
  context = await browser.newContext({ reducedMotion: "reduce" });
  page = await context.newPage();
  await signIn();
  club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater East")!.id;
  for (const [id, first, last] of people) ids[id] = (await get<{ people: { id: string }[] }>(`/v1/people?search=${first}%20${last}`)).people[0]!.id;
  const made = await post("/v1/moves", { name: "Tidewater East", club_id: club, source: "east", size: "small", switch_on: day(20), billing_day: 1, lead: "Noor Hale" });
  expect(made.status(), await made.text()).toBe(201);
  move = (await made.json()).id;
  await tell("known", "POST");
  const { sessions } = await get<{ sessions: { id: string; name: string }[] }>(`/v1/schedule?club_id=${club}&from=${day(0)}&to=${day(3)}`);
  session = sessions.find((s) => s.name === "East Rowing")!.id;
});
test.afterAll(async () => { system?.kill(); await context?.close(); });

test("a club chooses which data is connected", async () => {
  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByRole("heading", { name: /^Imports from/ })).toBeVisible();
  await page.getByRole("button", { name: "Change", exact: true }).click();
  const dialog = page.getByRole("dialog");
  for (const box of await dialog.locator('input[name="area"]').all()) await box.check();
  await fine("choose");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("heading", { name: /^Connected to/ })).toBeVisible();
  await tell("system", "PUT", theirs());
  const open = page.getByRole("table", { name: "Before you can switch" });
  for (const item of ["Billing not compared", "4 payers without a confirmed payment method", "Desk staff not listed", "Return not rehearsed"]) await expect(open.getByRole("row", { name: new RegExp(`^${item}`) })).toBeVisible();
  await fine("connected");
});

test("the other system is asked first, and a photo only after its yes", async () => {
  for (const id of ["L2", "L3", "L4"]) await photograph(id);
  const { code } = await get<{ code: string }>(`/v1/people/${ids.L1}/entry-code`);
  const desk = await context.newPage(), said = desk.locator(".answer-said"), skip = desk.getByRole("button", { name: /^Skip for today/ });
  await desk.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  await desk.goto("/desk");
  const field = desk.getByRole("combobox", { name: "Scan a card or type a name" });
  await expect(field).toBeFocused();
  // It says no. Nobody hears of a photo, and skipping one opens nothing.
  await tell("system", "PUT", theirs(["L1"]));
  await desk.keyboard.type(code);
  await desk.keyboard.press("Enter");
  await expect(desk.getByRole("heading", { name: "Lena Fox" })).toBeVisible();
  await expect(said).toContainText("Can’t check in");
  await expect(said).not.toContainText("Photo");
  await expect(skip).toHaveCount(0);
  const past = await post("/v1/desk/entries", { club_id: club, person_id: ids.L1, let_in: true, photo: "skipped" });
  expect([403, 409, 422], await past.text()).toContain(past.status());
  // It says yes, and only now the photo is what is missing.
  await tell("system", "PUT", theirs());
  await desk.reload();
  await expect(field).toBeFocused();
  await desk.keyboard.type((await get<{ code: string }>(`/v1/people/${ids.L1}/entry-code`)).code);
  await desk.keyboard.press("Enter");
  await expect(said).toContainText("Photo needed");
  await skip.click();
  await expect(said).toHaveText(/^Checked in\d/);
  await desk.close();
});

/** What the rules of the club say about a door without a connection. */
const offline = async () => {
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  await page.goto("/access");
  return page.locator(".facts, dl").filter({ hasText: "Offline" }).first();
};
const hours = async (allow_list_hours: number) => {
  const now = await get<{ version: number }>(`/v1/access/rules?club_id=${club}`);
  const saved = await page.request.put("/v1/access/rules", { headers: headers(), data: { ...now, allow_list_hours } });
  expect(saved.ok(), await saved.text()).toBe(true);
};

test("the rules say how long a door goes on alone, and never more than is true now", async () => {
  await hours(8);
  await expect(await offline()).toContainText("Doors keep working for 8 hours by the list they have");
  await hours(72);
  const rules = await offline();
  await expect(rules).toContainText("24 hours, while your current system decides who can come in");
  await expect(rules).not.toContainText("72");
  // The number stays saved for after the switch.
  await page.getByRole("button", { name: "Change", exact: true }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Hours doors keep working offline")).toHaveValue("72");
  await expect(dialog).toContainText("While your current system decides who can come in, that is 24 hours at most.");
  await fine("rules");
  await dialog.getByRole("button", { name: "Cancel" }).click();
});

test("a booking in Harbor is made in the other system, and both know it", async () => {
  const made = await book("L1");
  expect(made.status(), await made.text()).toBe(201);
  expect(Object.values((await inside()).bookings).map((b) => [b.person, b.state])).toEqual([["L1", "booked"]]);
  expect((await get<{ upcoming: unknown[] }>(`/v1/people/${ids.L1}/bookings`)).upcoming).toHaveLength(1);
});

test("an answer that got lost is looked up, and nobody books twice", async () => {
  await tell("next", "PUT", ["answer_lost"]);
  const made = await book("L2");
  expect(made.status(), await made.text()).toBe(202);
  expect((await made.json()).detail).toContain("Please do not do it again yet");
  await page.goto(`/move/club/${move}/front`);
  const needs = page.getByRole("table", { name: "Needs attention" });
  await expect(needs.getByRole("row", { name: /Omar Reed/ })).toContainText("Checking");
  await fine("checking");
  expect((await book("L2")).status()).not.toBe(201);
  await expect(page.getByRole("heading", { name: "Needs attention" })).toHaveCount(0, { timeout: 60_000 });
  expect(Object.values((await inside()).bookings).filter((b) => b.person === "L2")).toHaveLength(1);
});

test("no switch in the middle of a payment, and it is taken once", async () => {
  await signIn();
  const run = (await get<{ last_import_id: string }>(`/v1/moves/${move}`)).last_import_id ?? (await get<{ id: string; source: string }[]>("/v1/imports")).find((i) => i.source === "east")!.id;
  expect((await post(`/v1/imports/${run}/nobody-shares`, { name: "Noor Hale" })).ok()).toBe(true);
  for (const gate of ["data", "billing", "payments", "staff", "back"]) {
    const passed = await page.request.put(`/v1/moves/${move}/gates/${gate}/pass`, { headers: headers(), data: { reason: "An invented club, so nothing can go wrong." } });
    expect(passed.ok(), `${gate}: ${await passed.text()}`).toBe(true);
  }
  const account = (await get<{ id: string }[]>(`/v1/billing/accounts?person_id=${ids.L3}`))[0]!.id;
  // Harbor first asks for the payments and the memberships that are there already. The payment itself is slow.
  await tell("next", "PUT", [{ slow: 0 }, { slow: 0 }, { slow: 20 }]);
  const paying = await post("/v1/payments", { account_id: account, amount_minor: 8000, how: "stored" });
  expect(paying.status(), await paying.text()).toBe(202);
  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByRole("table", { name: "Needs attention" }).getByRole("row", { name: "Payment, Ivy Nolan" })).toContainText("Checking");
  await expect(page.getByRole("table", { name: "Before you can switch" }).getByRole("row", { name: /^Open request for Ivy Nolan/ })).toContainText("A payment or membership request has no confirmed result.");
  await page.goto(`/move/club/${move}/switch`);
  await page.getByRole("button", { name: "Switch", exact: true }).click();
  await page.getByRole("button", { name: "Switch now" }).click();
  await expect(page.getByRole("dialog").getByRole("alert")).toContainText("A payment or membership request for Ivy Nolan has no confirmed result in the current system, or a membership still has to be ended there. Nothing was switched.");
  await fine("payment-open");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await expect.poll(async () => (await get<unknown[]>(`/v1/requests?club_id=${club}&open=true`)).length, { timeout: 60_000 }).toBe(0);
  expect((await inside()).payments.map((p) => [p.person, p.amount_minor])).toEqual([["L3", 8000]]);
});

test("the switch comes in the middle of a booking and a scan, and nothing is lost", async () => {
  const { code } = await get<{ code: string }>(`/v1/people/${ids.L4}/entry-code`);
  const desk = await context.newPage();
  await desk.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  await desk.goto("/desk");
  await expect(desk.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
  await page.goto(`/move/club/${move}/switch`);
  await page.getByRole("button", { name: "Switch", exact: true }).click();
  await tell("next", "PUT", [{ slow: 9 }]);
  const booking = book("L4");
  await page.waitForTimeout(500);
  await page.getByRole("button", { name: "Switch now" }).click();
  await desk.bringToFront();
  await desk.keyboard.type(code);
  await desk.keyboard.press("Enter");
  await expect(desk.getByRole("heading", { name: "Theo Marsh" })).toBeVisible();
  await expect(desk.locator(".answer-said")).toHaveText(/^Checked in\d/);
  await page.bringToFront();
  await expect(page.getByRole("heading", { name: "Switched to Harbor. Billing is not active yet." })).toBeVisible({ timeout: 60_000 });
  expect([201, 202]).toContain((await booking).status());
  expect((await get<{ upcoming: unknown[] }>(`/v1/people/${ids.L4}/bookings`)).upcoming).toHaveLength(1);
  // From here Harbor decides. The other system hears of nothing.
  const before = Object.keys((await inside()).bookings).length;
  expect((await book("L3")).status()).toBe(201);
  expect(Object.keys((await inside()).bookings)).toHaveLength(before);
  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByRole("heading", { name: "Harbor is the system of record" })).toBeVisible();
  await expect(page.getByRole("table", { name: "System of record" })).toBeVisible();
  await fine("switched");
  await expect(await offline()).toContainText("Doors keep working for 72 hours by the list they have");
  await desk.close();
});
