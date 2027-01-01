import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { portrait } from "./portrait";
import { harbor, link, needsTheInventedApp } from "./sign-in";

// One club from its key to the switch and back. The system it comes from is invented, and runs beside Harbor.
const other = process.env.OLD_SYSTEM_BIN ?? "../target/debug/examples/old_system";
const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const starts = `${day(2)}T15:00:00Z`;
const people = [["W1", "Mara", "Lind"], ["W2", "Hugo", "Frost"], ["W3", "Nell", "Ashby"]] as const;
/** What the other system exports. */
const files = (names: Record<string, string> = {}, booked: string[] = [], freezes: string[] = []): Record<string, string> => ({
  "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source: "west" }),
  "clubs.csv": "id,name,time_zone,currency,country\nWE,Tidewater West,America/New_York,USD,US\n",
  "people.csv": `id,first_name,last_name,birth_date,home_club_id\n${people.map(([id, a, b]) => `${id},${names[id] ?? a},${b},1988-04-0${id[1]},WE`).join("\n")}\n`,
  "old_ids.csv": `id,person_id,system,value\n${people.map(([id]) => `C${id},${id},card,WEST-000${id[1]}`).join("\n")}\n`,
  "plans.csv": "id,name,billing_cadence\nmonthly,West Club,monthly\n",
  "memberships.csv": `id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\n${people.map(([id]) => `M${id},${id},WE,monthly,active,2024-01-01,80.00,USD,2030-05-31`).join("\n")}\n`,
  "membership_people.csv": `id,membership_id,person_id,role\n${people.map(([id]) => `X${id},M${id},${id},holder`).join("\n")}\n`,
  "class_types.csv": "id,name,minutes,capacity\nR,West Rowing,45,1\nT,West Turns,45,9\n",
  "class_sessions.csv": `id,class_type_id,club_id,starts_at,capacity\nSW1,R,WE,${starts},1\nSW2,T,WE,${starts.replace("T15", "T17")},9\n`,
  ...(booked.length ? { "class_bookings.csv": `id,session_id,person_id,state,booked_at\n${booked.join("\n")}\n` } : {}),
  ...(freezes.length ? { "freezes.csv": `id,membership_id,starts_on,ends_on\n${freezes.join("\n")}\n` } : {}),
});
interface There {
  people: Record<string, { details: { first_name: string }; card: string | null; cards: string[] }>;
  bookings: Record<string, { person: string; session: string; state: string }>;
  memberships: Record<string, { frozen: [string, string] | null }>;
  visits: { person: string; place: string }[];
}
let context: BrowserContext;
let page: Page;
let system: ChildProcess;
let there = "", club = "", move = "", desk = "";
const ids: Record<string, string> = {}, sessions: Record<string, string> = {};

const headers = (more = {}) => ({ "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID(), ...more });
const get = async <T>(path: string): Promise<T> => (await page.request.get(path)).json();
const post = async <T>(path: string, data: unknown, status: number, more = {}): Promise<T> => {
  const said = await page.request.post(path, { headers: headers(more), data });
  expect(said.status(), `${path}: ${await said.text()}`).toBe(status);
  return said.json();
};
async function tell(path: string, method: "POST" | "PUT", body?: unknown) {
  const said = await fetch(`${there}/clubs/${club}/${path}`, { method, headers: { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
  expect(said.ok, `${path}: ${said.status}`).toBe(true);
}
const inside = async () => (await (await fetch(`${there}/clubs/${club}/system`)).json()).system as There;
const states = async (session: string) => Object.values((await inside()).bookings).filter((b) => b.session === session).map((b) => `${b.person} ${b.state}`);
/** What the other system has now, brought over as its export. */
function arrive(all: Record<string, string>) {
  const folder = mkdtempSync(join(tmpdir(), "harbor-west-"));
  for (const [name, text] of Object.entries(all)) writeFileSync(join(folder, name), text);
  execFileSync(harbor, ["import", "run", folder]);
}
/** At the front desk: let in or not, and why. */
const scan = async (text: string) => {
  const said = await post<{ entry: { let_in: boolean; reason: string }; said?: { by: string } }>("/v1/desk/scan", { club_id: club, point_id: desk, text }, 200);
  return `${said.entry.let_in ? "in" : said.entry.reason}, ${said.said?.by ?? "no answer"}`;
};
const book = (person: string, session: string, status = 201) => post<{ id: string; state: string }>("/v1/bookings", { session_id: sessions[session], person_id: ids[person], or_wait: true }, status);
async function picture(name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1728, 390]) {
    await page.setViewportSize({ width, height: 1000 });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/whole-way-${name}-${width}.png`, fullPage: !(await page.getByRole("dialog").count()) });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}
/** With a photo the desk checks them in at once. */
let face: Buffer;
const photograph = async (person: string) => expect((await page.request.put(`/v1/people/${ids[person]}/photo`, { headers: { ...headers(), "content-type": "image/png" }, data: face })).status()).toBe(204);
const signIn = async () => {
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
};
async function shown(value: string) {
  await page.goto("/desk");
  await page.getByRole("combobox", { name: "Scan a card or type a name" }).fill(value);
  await page.keyboard.press("Enter");
}

test.describe.configure({ mode: "serial" });
test.setTimeout(150_000);
test.beforeAll(async ({ browser }) => {
  face = await portrait(browser);
  arrive(files());
  system = spawn(other, { stdio: ["ignore", "pipe", "inherit"] });
  there = await new Promise<string>((ready, no) => { system.stdout!.once("data", (d) => ready(String(d).trim())); system.once("error", no); });
  context = await browser.newContext({ reducedMotion: "reduce" });
  page = await context.newPage();
  await signIn();
  await needsTheInventedApp(page);
  club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater West")!.id;
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  for (const [id, first, last] of people) ids[id] = (await get<{ people: { id: string }[] }>(`/v1/people?search=${first}%20${last}`)).people[0]!.id;
  for (const [id] of people) await photograph(id);
  const all = await get<{ sessions: { id: string; name: string }[] }>(`/v1/schedule?club_id=${club}&from=${day(1)}&to=${day(4)}`);
  for (const [id, name] of [["SW1", "West Rowing"], ["SW2", "West Turns"]] as const) sessions[id] = all.sessions.find((s) => s.name === name)!.id;
  desk = (await post<{ id: string }>("/v1/access/points", { club_id: club, name: "West desk", kind: "desk" }, 201)).id;
  move = (await post<{ id: string }>("/v1/moves", { name: "Tidewater West", club_id: club, source: "west", size: "small", switch_on: day(20), billing_day: 1, lead: "Noor Hale" }, 201)).id;
});
test.afterAll(async () => { system?.kill(); await context?.close(); });

test("a key connects the system, and the page names the desk that has no ID there", async () => {
  await page.goto(`/move/club/${move}/files/app`);
  await page.getByRole("link", { name: "Harbour Cloud" }).click();
  await page.getByLabel("Account name").fill("tidewater");
  await page.getByLabel("Currency you charge in").selectOption("USD");
  await page.getByLabel("Country of your clubs").selectOption("US");
  await page.getByLabel("API key").fill("harbour-key");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("table", { name: "What we found" }).getByRole("row", { name: /^People \d/ })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("Tidewater West, West desk")).toBeVisible();
  await picture("1-key");

  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByText("West desk has no ID from Harbour Cloud.")).toBeVisible();
  await page.getByRole("button", { name: "Change", exact: true }).first().click();
  const dialog = page.getByRole("dialog");
  for (const box of await dialog.locator('input[name="area"]').all()) await box.check();
  await dialog.getByLabel("ID of West desk in Harbour Cloud").fill("4r2");
  await picture("2-choose");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("heading", { name: "Connected to Harbour Cloud" })).toBeVisible();
  await expect(page.getByRole("table", { name: "Doors and desks" }).getByRole("row", { name: /West desk/ })).toContainText("4r2");
  await picture("3-connected");

  const own = Object.fromEntries(people.map(([id, first_name, last_name]) => [id, { details: { first_name, last_name }, card: `WEST-000${id[1]}` }]));
  const plans = Object.fromEntries(people.map(([id]) => [`M${id}`, { person: id, plan: "monthly", starts_on: "2024-01-01", ends_on: null, frozen: null, mark: null }]));
  await tell("system", "PUT", { people: own, memberships: plans, sessions: { SW1: { places: 1, line: 5, starts_at: starts }, SW2: { places: 9, line: 0, starts_at: starts.replace("T15", "T17") } } });
});

test("their card and Harbor's code open the desk, and a card of Harbor works there too", async () => {
  await shown("WEST-0001");
  await expect(page.getByRole("heading", { name: "Mara Lind" })).toBeVisible();
  await expect(page.locator(".answer-said")).toHaveText(/^Checked in\d/);
  await picture("4-their-card");
  await expect.poll(async () => (await inside()).visits, { timeout: 30_000 }).toMatchObject([{ person: "W1", place: "4r2" }]);

  const { code } = await get<{ code: string }>(`/v1/people/${ids.W2}/entry-code`);
  expect(await scan(code)).toBe("in, current_system");

  await post(`/v1/people/${ids.W3}/cards`, { kind: "band", value: "HARBOR-77" }, 201);
  await expect.poll(async () => (await inside()).people.W3!.cards, { timeout: 30_000 }).toEqual(["HARBOR-77"]);
  expect(await scan("HARBOR-77")).toBe("in, current_system");
  await post(`/v1/people/${ids.W3}/cards/end`, { value: "HARBOR-77", reason: "Lost" }, 200);
  await expect.poll(async () => (await inside()).people.W3!.cards, { timeout: 30_000 }).toEqual([]);
  expect(await scan("HARBOR-77")).toContain("card_ended");
});

test("a card that ended there is refused, though its holder is a member", async () => {
  await tell("staff/cards/end", "POST", { person: "W3", text: "WEST-0003" });
  await shown("WEST-0003");
  await expect(page.getByText("This card is no longer valid in Harbour Cloud.")).toBeVisible();
  await picture("5-ended-card");
  // An exception takes a reason here as everywhere.
  await page.getByRole("button", { name: /^Check in anyway/ }).click();
  const sheet = page.getByRole("dialog"), go = sheet.getByRole("button", { name: "Check in anyway" });
  await expect(go).toBeDisabled();
  await sheet.getByRole("radio", { name: "Agreed with a manager" }).check();
  await expect(go).toBeEnabled();
  await sheet.getByRole("button", { name: "Cancel" }).click();
});

test("bookings, the line, a freeze and new details are made there", async () => {
  const first = await book("W1", "SW1");
  expect((await book("W2", "SW1")).state).toBe("waiting");
  expect(await states("SW1")).toEqual(["W1 booked", "W2 waiting"]);
  await post(`/v1/bookings/${first.id}/cancel`, {}, 200);
  expect(await states("SW1")).toEqual(["W1 cancelled", "W2 booked"]);

  const person = await page.request.get(`/v1/people/${ids.W1}`);
  const renamed = await page.request.patch(`/v1/people/${ids.W1}`, { headers: headers({ "If-Match": person.headers().etag }), data: { first_name: "Marla" } });
  expect(renamed.ok(), await renamed.text()).toBe(true);
  expect((await inside()).people.W1!.details.first_name).toBe("Marla");

  const theirs = (await get<{ id: string; version: number }[]>(`/v1/people/${ids.W2}/memberships`))[0]!;
  await post(`/v1/memberships/${theirs.id}/changes`, { kind: "freeze", freeze_kind: "medical", on: day(5), until: day(20), reason: "Asked at the desk" }, 202, { "If-Match": `"${theirs.version}"` });
  expect((await inside()).memberships.MW2!.frozen).toEqual([day(5), day(20)]);
});

test("a change made there arrives in Harbor", async () => {
  await tell("staff/people/change", "POST", { person: "W3", details: { first_name: "Nella" } });
  await tell("staff/bookings/new", "POST", { person: "W3", session: "SW2" });
  const booked = Object.entries((await inside()).bookings).map(([id, b]) => `${id},${b.session},${b.person},${b.state},${new Date().toISOString()}`);
  const frozen = (id: string) => get<{ freezes: { from: string; to: string | null }[] }>(`/v1/memberships/${id}`).then((m) => m.freezes);
  const theirs = (await get<{ id: string }[]>(`/v1/people/${ids.W2}/memberships`))[0]!;
  expect(await frozen(theirs.id), "a freeze comes with the update, since only the other system knows its id").toEqual([]);
  arrive(files({ W1: "Marla", W3: "Nella" }, booked, [`F1,MW2,${day(5)},${day(20)}`]));
  expect(await frozen(theirs.id)).toMatchObject([{ from: day(5), to: day(20) }]);
  expect(await get("/v1/requests?open=true"), "nothing waits for an update any more").toEqual([]);
  expect((await get<{ first_name: string }>(`/v1/people/${ids.W3}`)).first_name).toBe("Nella");
  expect((await get<{ upcoming: unknown[] }>(`/v1/people/${ids.W3}/bookings`)).upcoming).toHaveLength(1);
});

/** Turns the connected data on or off. The doors stay as they are. */
async function connect(on: boolean) {
  await page.goto(`/move/club/${move}/front`);
  await page.getByRole("button", { name: "Change", exact: true }).first().click();
  const dialog = page.getByRole("dialog");
  for (const box of await dialog.locator('input[name="area"]').all()) await box.setChecked(on);
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("heading", { name: on ? "Connected to Harbour Cloud" : "Imports from Harbour Cloud" })).toBeVisible();
}

test("the way there and back is rehearsed with the connected data turned off", async () => {
  await signIn();
  await connect(false);
  await page.goto(`/move/club/${move}/switch`);
  await page.getByRole("button", { name: "Rehearse", exact: true }).click();
  await page.getByRole("button", { name: "Start the rehearsal" }).click();
  await expect(page.getByRole("heading", { name: "The rehearsal is on" })).toBeVisible({ timeout: 30_000 });
  await picture("6-rehearsal");
  await page.getByRole("link", { name: "Continue" }).click();
  await back("Rehearsal");
  await connect(true);
  await expect(page.getByRole("table", { name: "Doors and desks" })).toContainText("4r2");
});

/** Gives the club back to the system it came from. */
async function back(why: string) {
  await page.getByRole("button", { name: "Go back", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").fill(why);
  await dialog.getByRole("button", { name: "Go back", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect.poll(async () => (await get<{ turns: { state: string }[] }>(`/v1/moves/${move}`)).turns.every((t) => t.state === "back"), { timeout: 60_000 }).toBe(true);
}

test("after the switch both kinds of card work and nothing goes there, and one button goes back", async () => {
  await signIn();
  const run = (await get<{ id: string; source: string }[]>("/v1/imports")).find((i) => i.source === "west")!.id;
  await post(`/v1/imports/${run}/nobody-shares`, { name: "Noor Hale" }, 200);
  for (const { id } of (await get<{ open: { id: string }[] }>(`/v1/clubs/${club}/front/compared`)).open) await post(`/v1/clubs/${club}/front/compared/${id}/look`, { note: "Looked at" }, 200);
  for (const gate of ["data", "billing", "payments", "staff", "back"]) {
    const passed = await page.request.put(`/v1/moves/${move}/gates/${gate}/pass`, { headers: headers(), data: { reason: "An invented club, so nothing can go wrong." } });
    expect(passed.ok(), `${gate}: ${await passed.text()}`).toBe(true);
  }
  await page.goto(`/move/club/${move}/switch`);
  await page.getByRole("button", { name: "Switch", exact: true }).click();
  await page.getByRole("button", { name: "Switch now" }).click();
  await expect(page.getByRole("heading", { name: "Switched to Harbor. Billing is not active yet." })).toBeVisible({ timeout: 60_000 });
  await picture("7-switched");

  const before = await inside();
  expect(await scan("WEST-0001")).toMatch(/^in/);
  await post(`/v1/people/${ids.W2}/cards`, { kind: "card", value: "HARBOR-88" }, 201);
  expect(await scan("HARBOR-88")).toMatch(/^in/);
  const { code } = await get<{ code: string }>(`/v1/people/${ids.W3}/entry-code`);
  expect(await scan(code)).toMatch(/^in/);
  await book("W1", "SW2");
  await page.waitForTimeout(1_500);
  expect(await inside(), "the other system heard of nothing").toEqual(before);

  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByRole("heading", { name: "Harbor is the system of record" })).toBeVisible();
  await page.getByRole("link", { name: "Go back" }).click();
  await back("An invented club, so nothing can go wrong.");
  await page.goto(`/move/club/${move}/front`);
  await expect(page.getByRole("heading", { name: "Connected to Harbour Cloud" })).toBeVisible();
  await picture("8-back");
});
