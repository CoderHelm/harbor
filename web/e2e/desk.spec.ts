import AxeBuilder from "@axe-core/playwright";
import { type Browser, type BrowserContext, expect, type Page, type Request, type Response, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { createServer, request as forward } from "node:http";
import type { AddressInfo } from "node:net";
import { link, signIn } from "./sign-in";

type Card = { person_id: string; first_name: string; last_name: string; age: number; decision: { allowed: boolean; reason: string } };
let context: BrowserContext;
let page: Page;
let club: string;
let member: Card;
let child: Card;
const trouble: string[] = [];
const get = async <T>(path: string): Promise<T> => (await page.request.get(path)).json();
const field = () => page.getByRole("combobox", { name: "Scan a card or type a name" });
const nameOf = (c: Card) => `${c.first_name} ${c.last_name}`;

async function axe(where = page) {
  // Rows are pale while newer ones are on their way.
  await expect(where.locator(".table-body.old")).toHaveCount(0);
  const { violations } = await new AxeBuilder({ page: where }).analyze();
  expect(violations.map((v) => `${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
}
const looks = [["light", 1440, 900], ["light", 1024, 768], ["light", 390, 844], ["dark", 1440, 900], ["dark", 390, 844]] as const;
async function openDesk() {
  await page.goto("/desk");
  await expect(field()).toBeFocused();
}
/** Keeps pictures of what is open, in every size and in the dark. */
async function pictures(name: string, of = page, sizes: readonly (readonly ["light" | "dark", number, number])[] = looks) {
  const was = of.viewportSize()!;
  for (const [colorScheme, width, height] of sizes) {
    await of.setViewportSize({ width, height });
    await of.emulateMedia({ colorScheme });
    // The pages of an area find their new room one picture after the window has changed.
    await expect.configure({ soft: true }).poll(() => of.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), { message: `${name} moves sideways at ${width}` }).toBeLessThanOrEqual(0);
    await of.screenshot({ path: `shots/${name}-${width}-${colorScheme}.png`, fullPage: width === 390 });
  }
  await of.emulateMedia({ colorScheme: "light" });
  await of.setViewportSize(was);
}
/** A scanner is a keyboard that types very fast and ends with Enter. */
async function scan(text: string) {
  await page.keyboard.type(text);
  await page.keyboard.press("Enter");
}

/** The digits of a card, 8 ms apart by the clock of the scanner, however busy the computer is that hears them. */
async function digits(text: string, enter = true) {
  const scanner = await context.newCDPSession(page), from = Date.now(), keys = [...text].map((c) => ({ key: c, code: `Digit${c}`, windowsVirtualKeyCode: c.charCodeAt(0), text: c }));
  if (enter) keys.push({ key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  await Promise.all(keys.flatMap((k, i) => [
    scanner.send("Input.dispatchKeyEvent", { type: "keyDown", ...k, timestamp: (from + 8 * i) / 1000 }),
    scanner.send("Input.dispatchKeyEvent", { type: "keyUp", ...k, text: undefined, timestamp: (from + 8 * i + 4) / 1000 }),
  ]));
  await page.waitForTimeout(Math.max(0, from + 8 * keys.length - Date.now()));
  await scanner.detach();
}

async function start(browser: Browser) {
  context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
  await signIn(page);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

test.describe.configure({ timeout: 90_000 });
test.beforeAll(async ({ browser }) => {
  await start(browser);
  club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater Foundry")!.id;
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  const seen = new Set<string>();
  for (const e of (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&let_in=true&limit=100`)).entries) {
    if (!e.person_id || seen.has(e.person_id) || member) continue;
    seen.add(e.person_id);
    const card = await get<Card>(`/v1/desk/people/${e.person_id}?club_id=${club}`);
    if (card.decision.allowed) member = card;
  }
  for (const p of (await get<{ people: { person_id: string }[] }>(`/v1/documents/unsigned?club_id=${club}`)).people) {
    const card = await get<Card>(`/v1/desk/people/${p.person_id}?club_id=${club}`);
    const { relationships } = await get<{ relationships: { rights: string[]; holds: boolean }[] }>(`/v1/people/${p.person_id}`);
    if (card.decision.reason === "unsigned" && relationships.some((r) => !r.holds && r.rights.includes("sign_for"))) { child = card; break; }
  }
  expect(member, "the demo has a member who may come in").toBeTruthy();
});
test.afterAll(async () => {
  // Leaving the page lets go of whoever stands there. After a story that failed, the next ones would find them held.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  if (new URL(page.url()).pathname === "/desk") await page.goto("/account");
  await context.close();
  expect(trouble).toEqual([]);
});

const line = () => page.getByRole("region", { name: "At the desk" });
const cameIn = () => page.getByRole("region", { name: "Came in" });
/** The rows of a long list. */
const rows = (on = page) => on.locator(".row:not(.wait)");
const personAt = (name: string, on = page) => on.getByRole("article", { name, exact: true });
const codeOf = async (c: Card) => (await get<{ code: string }>(`/v1/people/${c.person_id}/entry-code`)).code;
/** The number of somebody who came in today. */
async function somePhone() {
  for (const { person_id: id } of (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&let_in=true&limit=100`)).entries) {
    const { phone } = id ? await get<{ phone: string | null }>(`/v1/desk/people/${id}?club_id=${club}`) : { phone: null };
    if (phone) return phone;
  }
  throw new Error("nobody in the demo has a phone number");
}
const large = [...looks, ["light", 1728, 1080], ["dark", 1728, 1080], ["light", 2560, 1300]] as const;
/** Everything the page asks the server to change, for tests of what must not happen. */
function changes() {
  const made: string[] = [], hear = (r: { method(): string; url(): string }) => { if (r.method() !== "GET") made.push(new URL(r.url()).pathname); };
  page.on("request", hear);
  return { made, stop: () => page.off("request", hear) };
}

test("a desk says which club it is in, once", async () => {
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
  await page.goto("/desk");
  await expect(page.getByRole("heading", { name: "Which club is this desk at?" })).toBeVisible();
  await page.getByRole("combobox", { name: "Club" }).fill("foundry");
  await axe();
  await pictures("desk-club");
  await page.keyboard.press("Enter");
  await expect(field()).toBeFocused();
  await expect(page.getByText("Ready to scan")).toBeVisible();
  await axe();
  await pictures("desk-ready", page, large);
  await page.reload();
  await expect(field()).toBeFocused();
});

test("a scan shows the person at once, wherever the focus is", async () => {
  await openDesk();
  const code = await codeOf(member);
  await page.getByRole("button", { name: "New member" }).focus();
  await page.keyboard.type(code);
  const before = Date.now();
  await page.keyboard.press("Enter");
  await expect(personAt(nameOf(member))).toBeVisible();
  const took = Date.now() - before;
  test.info().annotations.push({ type: "scan to name", description: `${took} ms` });
  expect(took).toBeLessThan(1_000);
  await expect(personAt(nameOf(member)).getByText(/^Checked in at /)).toBeVisible();
  await expect(cameIn().getByRole("button", { name: new RegExp(nameOf(member)) }).first()).toBeVisible();
  await axe();
  await pictures("desk-came-in", page, large);
  // What happened before is on the card: when, where and with what answer.
  const last = personAt(nameOf(member)).getByRole("region", { name: "Last entries" });
  await expect(last.getByRole("listitem").first()).toContainText("Came in");
  // The same person again a moment later is one visit.
  await scan(await codeOf(member));
  await expect(page.getByText(/^Came in at /)).toBeVisible();
});

test("a code is one code, whatever happens while it arrives, and a name typed by hand is none", async () => {
  const code = await codeOf(member), sent: string[] = [];
  const heard = (r: Request) => void (r.url().endsWith("/v1/desk/scan") && sent.push((r.postDataJSON() as { text: string }).text));
  page.on("request", heard);
  const paused = async (parts: string[], rest = 150) => {
    for (const [n, part] of parts.entries()) { if (n) await page.waitForTimeout(rest); await page.keyboard.type(part); }
    await page.waitForTimeout(100);
    await page.keyboard.press("Enter");
  };
  for (const cut of [3, 40]) {
    sent.length = 0;
    await openDesk();
    await paused([code.slice(0, cut), code.slice(cut, 80), code.slice(80)]);
    await expect(personAt(nameOf(member))).toBeVisible();
    // The same with somebody open, where the focus is in no field.
    await page.evaluate(() => (document.activeElement as HTMLElement).blur());
    await paused([code.slice(0, cut), code.slice(cut)]);
    await expect.poll(() => sent).toEqual([code, code]);
  }
  // A computer that hangs for a second in the middle of a code, also after its first letters.
  for (const cut of [2, 5, 118]) {
    sent.length = 0;
    await openDesk();
    await paused([code.slice(0, cut), code.slice(cut)], 1_100);
    await expect(personAt(nameOf(member))).toBeVisible();
    await page.evaluate(() => (document.activeElement as HTMLElement).blur());
    await paused([code.slice(0, cut), code.slice(cut)], 1_100);
    await expect.poll(() => sent, `cut after ${cut}`).toEqual([code, code]);
  }
  // The card of the one before opens in the middle of a scan and takes the focus. Or the field takes it.
  sent.length = 0;
  await openDesk();
  await page.keyboard.type(code.slice(0, 57));
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await scan(code.slice(57));
  await expect(personAt(nameOf(member))).toBeVisible();
  await expect(field()).toHaveValue("");
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.keyboard.type(code.slice(0, 57));
  await field().evaluate((f) => (f as HTMLElement).focus());
  await scan(code.slice(57));
  await expect.poll(() => sent).toEqual([code, code]);
  await expect(field()).toHaveValue("");
  sent.length = 0;
  await openDesk();
  await page.keyboard.type(member.last_name, { delay: 60 });
  await page.keyboard.press("Enter");
  await expect(field()).not.toHaveValue(code);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await openDesk();
  await page.keyboard.type("Ann", { delay: 90 });
  await scan(code);
  await expect.poll(() => sent, "what was typed before a scan is no part of it").toEqual([code]);
  page.off("request", heard);
});

/** Harbor at another address, where a scan or a sale needs a while to get there. Whoever gives up before that has not scanned. */
async function slowly(ms: number, path = "/v1/desk/scan") {
  const to = new URL(page.url()).origin;
  const server = createServer(async (asked, answer) => {
    const parts: Buffer[] = [];
    for await (const part of asked) parts.push(part);
    if (asked.url === path) await new Promise((go) => setTimeout(go, ms));
    if (answer.destroyed) return;
    const { host } = new URL(to), headers = { ...asked.headers, host, ...(asked.headers.origin && { origin: to }) };
    forward(to + asked.url, { method: asked.method, headers }, (got) => { answer.writeHead(got.statusCode!, got.headers); got.pipe(answer); }).on("error", () => answer.destroy()).end(Buffer.concat(parts));
  });
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  return { at: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, stop: () => { server.closeAllConnections(); server.close(); } };
}

test("who was scanned is in the line, also when the page is loaded again before the answer", async () => {
  const two = (await refused("ended", 14)).slice(-2), far = await slowly(1_500), desk = await context.newPage();
  expect(new Set(two.map((p) => p.name)).size).toBe(2);
  const times = async (id: string) => (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&limit=100`)).entries.filter((e) => e.person_id === id).length;
  const codes: string[] = [], before: number[] = [];
  for (const { id } of two) { codes.push((await get<{ code: string }>(`/v1/people/${id}/entry-code`)).code); before.push(await times(id)); }
  await desk.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  await desk.goto(`${far.at}/desk`);
  await expect(desk.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
  // The first is on its way and the second waits for it when the page goes.
  const first = desk.waitForRequest("**/v1/desk/scan");
  for (const c of codes) { await desk.keyboard.type(c); await desk.keyboard.press("Enter"); }
  await first;
  await desk.reload();
  for (const [n, { id, name }] of two.entries()) {
    await expect(desk.getByRole("region", { name: "At the desk" }).getByRole("button", { name: new RegExp(name) }).first()).toBeVisible({ timeout: 20_000 });
    expect(await times(id), `${name} is written down once`).toBe(before[n]! + 1);
  }
  // Whoever stands at a desk that goes away is free for another one.
  const held = async () => (await get<{ waiting: { person_id: string; taken_by: string | null }[] }>(`/v1/desk/floor?club_id=${club}`)).waiting.filter((w) => w.taken_by).map((w) => w.person_id);
  await desk.getByRole("region", { name: "At the desk" }).getByRole("button", { name: new RegExp(two[0]!.name) }).first().click();
  await expect.poll(held).toEqual([two[0]!.id]);
  await desk.reload();
  await expect.poll(held).toEqual([]);
  await desk.close();
  far.stop();
});

test("what is done before the desks are known names the desk all the same, and no scan is lost when the page goes", async () => {
  const two = (await refused("ended", 14)).slice(-4, -2), codes: string[] = [];
  const desks = (await get<{ id: string; kind: string }[]>(`/v1/access/points?club_id=${club}`)).filter((p) => p.kind === "desk").map((p) => p.id);
  for (const { id } of two) codes.push((await get<{ code: string }>(`/v1/people/${id}/entry-code`)).code);
  const named = (r: Request) => (r.postDataJSON() as { point_id?: string }).point_id;
  const held: (() => void)[] = [], known = () => { for (const go of held.splice(0)) go(); };
  await page.route("**/v1/access/points?*", async (route) => { await new Promise<void>((go) => { held.push(go); }); await route.continue().catch(() => undefined); });
  const heard = changes();
  await openDesk();
  await scan(codes[0]!);
  await page.waitForTimeout(400);
  expect(heard.made.filter((p) => p.endsWith("/scan"))).toEqual([]);
  const sent = page.waitForRequest("**/v1/desk/scan");
  known();
  expect(desks).toContain(named(await sent));
  await expect(personAt(two[0]!.name)).toBeVisible();
  heard.stop();

  // The desks never come and the page is loaded again. Whoever was scanned is written down once.
  const times = async () => (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&limit=100`)).entries.filter((e) => e.person_id === two[1]!.id).length;
  const before = await times();
  await openDesk();
  await scan(codes[1]!);
  await page.waitForTimeout(400);
  await page.reload();
  await expect.poll(times).toBe(before + 1);

  // What is pressed waits for its desk as well. Here it is not written down.
  await page.route("**/v1/desk/entries", (route) => (route.request().method() === "POST" ? route.abort() : route.continue()));
  await expect(field()).toBeFocused();
  await field().fill(two[1]!.name);
  await page.getByRole("option", { name: new RegExp(two[1]!.name) }).first().click();
  await personAt(two[1]!.name).getByRole("button", { name: "Let in anyway" }).click();
  await page.getByRole("dialog").getByRole("radio").first().check();
  const entry = page.waitForRequest((r) => r.url().endsWith("/v1/desk/entries") && r.method() === "POST");
  await page.getByRole("dialog").getByRole("button", { name: "Let in" }).click();
  await page.waitForTimeout(200);
  known();
  expect(desks).toContain(named(await entry));
  await page.unroute("**/v1/desk/entries");
  await page.unroute("**/v1/access/points?*");
});

test("one person with two windows is two desks", async () => {
  const two = (await refused("ended", 14)).slice(-2), at = (p: { name: string }, on: Page) => on.getByRole("article", { name: p.name, exact: true });
  const held = async () => (await get<{ waiting: { person_id: string; taken_by: string | null }[] }>(`/v1/desk/floor?club_id=${club}`)).waiting.filter((w) => w.taken_by).map((w) => w.person_id).sort();
  const codes = await Promise.all(two.map(async (p) => (await get<{ code: string }>(`/v1/people/${p.id}/entry-code`)).code)), both = two.map((p) => p.id).sort();
  await openDesk();
  await scan(codes[0]!);
  await expect(at(two[0]!, page)).toBeVisible();
  await expect.poll(held).toEqual([two[0]!.id]);
  // A window that is opened from another one starts with a copy of what that one has stored.
  const [other] = await Promise.all([context.waitForEvent("page"), page.evaluate(() => void window.open("/desk"))]);
  await expect(other.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
  await other.keyboard.type(codes[1]!);
  await other.keyboard.press("Enter");
  await expect(at(two[1]!, other)).toBeVisible();
  await expect.poll(held).toEqual(both);
  // Loading one again frees its own person, and never the one the other desk is with.
  await other.reload();
  await expect.poll(held).toEqual([two[0]!.id]);
  await expect(other.getByRole("region", { name: "At the desk" }).getByText(/^With /)).toBeVisible();
  await expect(at(two[0]!, page)).toBeVisible();
  await other.close();
  await page.reload();
  await expect.poll(held).toEqual([]);
});

/** Whoever some desk of this club has now. */
const heldNow = async () => (await get<{ waiting: { person_id: string; taken_by: string | null }[] }>(`/v1/desk/floor?club_id=${club}`)).waiting.filter((w) => w.taken_by).map((w) => w.person_id);
const twoInLine = async () => {
  const two = (await refused("ended", 14)).slice(-2);
  await openDesk();
  for (const p of two) { await scan((await get<{ code: string }>(`/v1/people/${p.id}/entry-code`)).code); await expect(personAt(p.name)).toBeVisible(); }
  await expect.poll(heldNow).toEqual([two[1]!.id]);
  return two;
};

test("somebody is let go of again when the first time did not arrive", async () => {
  await twoInLine();
  let lost = 0;
  await page.route("**/v1/desk/waiting/leave", (route) => (lost++ < 2 ? route.abort() : route.continue()));
  await page.keyboard.press("Escape");
  await expect(field()).toBeFocused();
  await expect.poll(heldNow, { timeout: 30_000 }).toEqual([]);
  expect(lost).toBeGreaterThan(2);
  await page.unroute("**/v1/desk/waiting/leave");
});

test("somebody taken late, after the next one was called, is let go of", async () => {
  const [, last] = await twoInLine();
  await page.keyboard.press("Escape");
  await expect.poll(heldNow).toEqual([]);
  let called = () => {}, taken = () => {}, late = 0;
  const wasCalled = new Promise<void>((is) => { called = is; }), wasTaken = new Promise<void>((is) => { taken = is; });
  // Harbor hears that the next one is called first, and the page hears about the late one first.
  await page.route("**/v1/desk/waiting/take", async (route) => {
    const { person_id: id } = route.request().postDataJSON() as { person_id?: string };
    if (id === last!.id && !late++) {
      await wasCalled;
      await route.fulfill({ response: await route.fetch() });
      taken();
    } else if (!id) {
      const answer = await route.fetch();
      called();
      await wasTaken;
      await page.waitForTimeout(300);
      await route.fulfill({ response: answer });
    } else await route.continue();
  });
  await scan((await get<{ code: string }>(`/v1/people/${last!.id}/entry-code`)).code);
  await expect(personAt(last!.name)).toBeVisible();
  await expect.poll(() => late).toBeGreaterThan(0);
  const answer = page.waitForResponse((r) => r.url().endsWith("/v1/desk/waiting/take") && !(r.request().postDataJSON() as { person_id?: string }).person_id);
  await page.getByRole("button", { name: /^Next in line/ }).click();
  const { person: next } = (await (await answer).json()) as { person: { person_id: string; name: string } };
  expect(next.person_id).not.toBe(last!.id);
  await expect(personAt(next.name)).toBeVisible();
  await expect.poll(heldNow, { timeout: 15_000 }).toEqual([next.person_id]);
  await page.unrouteAll({ behavior: "wait" });
  await page.keyboard.press("Escape");
  await expect.poll(heldNow).toEqual([]);
});

test("somebody who was called and never opened is let go of, and a refusal is not asked again at once", async () => {
  await twoInLine();
  await page.keyboard.press("Escape");
  await expect.poll(heldNow).toEqual([]);
  await page.route("**/v1/desk/people/*", async (route) => { await new Promise((go) => setTimeout(go, 1_500)); await route.continue(); });
  const answer = page.waitForResponse("**/v1/desk/waiting/take");
  await page.getByRole("button", { name: /^Next in line/ }).click();
  await answer;
  await expect(page.locator(".desk-opening")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(field()).toBeFocused();
  await expect.poll(heldNow, { timeout: 15_000 }).toEqual([]);
  await page.unrouteAll({ behavior: "wait" });

  let asked = 0;
  await page.route("**/v1/desk/waiting/take", (route) => { asked++; return route.fulfill({ status: 500, contentType: "application/problem+json", body: JSON.stringify({ type: "internal", title: "Error", status: 500, detail: "Something went wrong." }) }); });
  await line().getByRole("button").first().click();
  await expect.poll(() => asked).toBeGreaterThan(0);
  await page.waitForTimeout(2_000);
  expect(asked).toBeLessThan(4);
  await page.unroute("**/v1/desk/waiting/take");
  await page.keyboard.press("Escape");
});

test("what is typed or scanned while an answer is on its way keeps its first letters", async () => {
  const two = (await refused("ended", 14)).slice(-2), sent: string[] = [];
  const code = async (n: number) => (await get<{ code: string }>(`/v1/people/${two[n]!.id}/entry-code`)).code;
  const heard = (r: Request) => void (r.url().endsWith("/v1/desk/scan") && sent.push((r.postDataJSON() as { text: string }).text));
  page.on("request", heard);
  await page.route("**/v1/desk/scan", async (route) => { await new Promise((go) => setTimeout(go, 1_000)); await route.continue(); });
  // This computer hears each letter of the second code later than those of a scanner come.
  await openDesk();
  const codes = [await code(0), await code(1)];
  await scan(codes[0]!);
  await page.keyboard.type(codes[1]!, { delay: 90 });
  await page.keyboard.press("Enter");
  await expect.poll(() => sent).toEqual(codes);
  await expect(personAt(two[1]!.name)).toBeVisible();

  await openDesk();
  const answer = page.waitForResponse("**/v1/desk/scan");
  await scan(await code(0));
  await page.keyboard.type("Okaf", { delay: 100 });
  await answer;
  await page.waitForTimeout(200);
  await page.keyboard.type("or", { delay: 100 });
  await expect(field()).toHaveValue("Okafor");
  page.off("request", heard);
  await page.unroute("**/v1/desk/scan");
  await page.keyboard.press("Escape");
});

test("ten scanned one behind the other all arrive whole, also with slow answers and while something is filled in", async () => {
  test.setTimeout(300_000);
  const who = [...(await refused("no_membership", 10)), ...(await refused("ended", 10))].slice(0, 10);
  expect(who).toHaveLength(10);
  const sent: string[] = [], known: (string | null)[] = [];
  const heard = (r: Request) => void (r.url().endsWith("/v1/desk/scan") && sent.push((r.postDataJSON() as { text: string }).text));
  const answered = async (r: Response) => { if (r.url().endsWith("/v1/desk/scan")) known.push(((await r.json()) as { entry: { person_id: string | null } }).entry.person_id); };
  page.on("request", heard);
  page.on("response", answered);
  const all = async (note: string) => {
    // A code is good for a minute, so every round reads its own.
    const codes: string[] = [];
    for (const p of who) codes.push((await get<{ code: string }>(`/v1/people/${p.id}/entry-code`)).code);
    sent.length = known.length = 0;
    for (const c of codes) await scan(c);
    await expect.poll(() => sent, { message: note, timeout: 30_000 }).toEqual(codes);
    await expect.poll(() => known, { message: `${note}, each answer is about its own person`, timeout: 30_000 }).toEqual(who.map((p) => p.id));
  };
  for (let n = 1; n <= 10; n++) { await openDesk(); await all(`round ${n}`); }

  // Each answer takes another while, so the cards open at any place in a later code.
  let turn = 0;
  await page.route("**/v1/desk/scan", async (route) => { await new Promise((go) => setTimeout(go, [40, 700, 5, 260, 1_500][turn++ % 5])); await route.continue(); });
  for (let n = 1; n <= 3; n++) { await openDesk(); await all(`round ${n} with slow answers`); }

  // What somebody is filling in keeps its words, and the scan goes past it.
  await openDesk();
  await page.getByRole("button", { name: "Add a guest" }).click();
  const name = page.getByRole("dialog").getByLabel("Name", { exact: true });
  await name.fill("Bram");
  await all("with a dialog open");
  await expect(name).toHaveValue("Bram");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).focus();
  await all("with a button of the dialog in focus");
  await expect(name).toHaveValue("Bram");
  await page.unrouteAll({ behavior: "wait" });
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  page.off("request", heard);
  page.off("response", answered);
  const { waiting } = await get<{ waiting: { person_id: string }[] }>(`/v1/desk/floor?club_id=${club}`);
  expect(waiting.map((w) => w.person_id)).toEqual(expect.arrayContaining(who.map((p) => p.id)));
});

test("a code made of the letters of the buttons opens its person and presses nothing", async () => {
  const letters = "PLBGNFSV";
  const given = await page.request.post(`/v1/people/${member.person_id}/cards`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID() }, data: { value: letters, kind: "card" } });
  expect(given.ok(), await given.text()).toBe(true);
  await openDesk();
  await scan(await codeOf(child));
  await expect(personAt(nameOf(child))).toBeVisible();
  const heard = changes();
  await scan(letters);
  await expect(personAt(nameOf(member))).toBeVisible();
  await page.waitForTimeout(300);
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(page.getByRole("article", { name: "New member" })).toHaveCount(0);
  expect(heard.made.filter((p) => !p.startsWith("/v1/desk/waiting/"))).toEqual(["/v1/desk/scan"]);
  heard.stop();
  // One letter by itself is the button that names it, and what stands in a field survives a scan.
  await page.keyboard.press("g");
  const guest = page.getByRole("dialog");
  await guest.getByLabel("Name", { exact: true }).fill("Wren Osei");
  await scan(letters);
  await expect(page.getByText(`${nameOf(member)} is checked in.`)).toBeVisible();
  await expect(guest.getByLabel("Name", { exact: true })).toHaveValue("Wren Osei");
  await guest.getByRole("button", { name: "Cancel" }).click();
});

test("the desk keeps the clock and the day of its club, wherever the device is", async ({ browser }) => {
  const away = await browser.newContext({ storageState: await context.storageState(), timezoneId: "Pacific/Auckland", viewport: { width: 1440, height: 900 } });
  const desk = await away.newPage();
  await desk.goto("/desk");
  const zone = (await get<{ id: string; time_zone: string }[]>("/v1/clubs")).find((c) => c.id === club)!.time_zone;
  const first = desk.getByRole("region", { name: "Came in" }).locator("time").first();
  await expect(first).toBeVisible();
  const { came_in } = await get<{ came_in: { happened_at: string }[] }>(`/v1/desk/floor?club_id=${club}`);
  const there = await desk.evaluate(([at, timeZone]) => new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone }).format(new Date(at!)), [came_in[0]!.happened_at, zone] as const);
  await expect(first).toHaveText(there);
  await expect(desk.getByRole("region", { name: "Came in" }).getByText(/^[1-9]\d* today$/)).toBeVisible();
  await away.close();
});

test("a screen at the entrance is paired and lets a member in, with nobody signed in there", async ({ browser }) => {
  const key = () => ({ "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() });
  const point = (await get<{ id: string; kind: string }[]>(`/v1/access/points?club_id=${club}`)).find((p) => p.kind === "desk")!.id;
  const { code, machine_id: id } = await (await page.request.post("/v1/access/machines", { headers: key(), data: { point_id: point, name: "Tablet at the entrance", kind: "screen" } })).json() as { code: string; machine_id: string };
  const hall = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" }), screen = await hall.newPage();
  await screen.goto("/screen");
  await screen.getByLabel("Code").fill(code.toLowerCase());
  await screen.getByRole("button", { name: "Pair", exact: true }).click();
  const word = screen.locator(".scan-says strong");
  await expect(word).toHaveText("Scan your card or phone");
  await screen.keyboard.type(await codeOf(member));
  await screen.keyboard.press("Enter");
  await expect(word).toHaveText("Come in");
  expect(await hall.cookies()).toEqual([]);
  // Its key reads nothing about anybody.
  const its = await screen.evaluate(() => (JSON.parse(localStorage.getItem("harbor-entrance")!) as { key: string }).key);
  for (const path of ["/v1/machine/allow-list", `/v1/desk/floor?club_id=${club}`, `/v1/people/${member.person_id}`]) expect((await hall.request.get(path, { headers: { "x-harbor-machine": its } })).status(), path).toBe(401);
  expect((await page.request.post(`/v1/access/machines/${id}/switch-off`, { headers: key(), data: { reason: "Replaced" } })).ok()).toBe(true);
  await screen.keyboard.type(await codeOf(member));
  await screen.keyboard.press("Enter");
  await expect(screen.getByRole("heading", { name: "Pair this screen" })).toBeVisible();
  await hall.close();
});

test("a visit written by mistake is taken back", async () => {
  await openDesk();
  await cameIn().getByRole("button", { name: new RegExp(nameOf(member)) }).first().click();
  await expect(page.getByText(/^Checked in at /)).toBeVisible();
  await personAt(nameOf(member)).getByRole("button", { name: "Undo" }).click();
  await expect(personAt(nameOf(member)).getByRole("button", { name: "Check in", exact: true })).toBeVisible();
});

test("somebody without a card is found by name and let in with the keyboard alone", async () => {
  expect(child, "the demo has a child without a waiver").toBeTruthy();
  await openDesk();
  await field().fill(nameOf(child));
  const found = page.getByRole("option", { name: new RegExp(nameOf(child)) }).filter({ hasText: "Not signed" }).first();
  await expect(found).toBeVisible();
  for (let n = 0; n < 8 && (await found.getAttribute("aria-selected")) !== "true"; n++) await page.keyboard.press("ArrowDown");
  await axe();
  await pictures("desk-found");
  await page.keyboard.press("Enter");
  const now = personAt(nameOf(child));
  await expect(now.getByText("Don’t let in yet")).toBeVisible();
  // Signing is what puts it right, so that is the one main button, and the paper is named once.
  await expect(now.locator(".button.main")).toHaveText([/^Sign here/]);
  await expect(now.getByRole("button", { name: "Send by email" })).toBeVisible();
  await expect(now.getByText(/is not signed\./)).toHaveCount(1);
  await axe();
  await pictures("desk-check-first", page, large);
  await page.keyboard.press("l");
  const why = page.getByRole("dialog");
  await expect(why.getByRole("button", { name: "Let in" })).toBeDisabled();
  await page.keyboard.press("Space");
  await expect(why.getByRole("radio").first()).toBeChecked();
  await axe();
  await pictures("desk-let-in");
  await page.keyboard.press("Enter");
  await expect(now.getByText("Let in", { exact: true })).toBeVisible();
  await expect(cameIn()).toContainText("Let in: A parent is on the way");
  // Coming in changes nothing about the paper, so it is still there to do.
  await expect(now.getByRole("button", { name: "Sign here" })).toBeVisible();
});

test("an answer that comes late puts nobody back at the desk who has left it", async () => {
  await openDesk();
  const callChild = async () => { await field().fill(nameOf(child)); await page.getByRole("option", { name: new RegExp(nameOf(child)) }).filter({ hasText: "Not signed" }).first().click(); await expect(personAt(nameOf(child))).toBeVisible(); };
  const held = async (route: string) => {
    let go = () => {};
    const wait = new Promise<void>((done) => { go = done; });
    await page.route(`**${route}`, async (r) => { if (r.request().method() === "POST") await wait; await r.continue(); });
    return async () => { go(); await page.waitForResponse((r) => r.request().method() === "POST" && new URL(r.url()).pathname.endsWith(route.replace(/.*\*/, ""))); await page.unroute(`**${route}`); };
  };
  const code = await codeOf(member);
  await callChild();
  const signs = await held("/v1/people/*/sign-links");
  await personAt(nameOf(child)).getByRole("button", { name: "Sign here" }).click();
  await scan(code);
  await expect(personAt(nameOf(member))).toBeVisible();
  await signs();
  await expect(page.getByText(`Nothing was signed for ${nameOf(child)}.`)).toBeVisible();
  await expect(page).toHaveURL(/\/desk$/);
  await expect(personAt(nameOf(member))).toBeVisible();

  // The scan let the member in. It is taken back, and the member is checked in by hand while the line is slow.
  await personAt(nameOf(member)).getByRole("button", { name: "Undo" }).click();
  await expect(personAt(nameOf(member)).getByRole("button", { name: "Check in", exact: true })).toBeVisible();
  const enters = await held("/v1/desk/entries");
  await personAt(nameOf(member)).getByRole("button", { name: /^Check in/ }).click();
  await callChild();
  await enters();
  await expect(page.getByText(`${nameOf(member)} is checked in.`).last()).toBeVisible();
  await expect(cameIn()).toContainText(nameOf(member));
  await expect(personAt(nameOf(child))).toBeVisible();
  await expect(personAt(nameOf(member))).toHaveCount(0);
  await cameIn().getByRole("button", { name: new RegExp(nameOf(member)) }).first().click();
  await personAt(nameOf(member)).getByRole("button", { name: "Undo" }).click();
  await expect(personAt(nameOf(member)).getByRole("button", { name: "Check in", exact: true })).toBeVisible();

  // A payment whose window was closed before the card answered.
  const id = member.person_id, card = await get<Card & { payers: object[] }>(`/v1/desk/people/${id}?club_id=${club}`);
  const payer = { person_id: id, name: nameOf(member), owes_minor: 12_900, overdue_minor: 12_900, overdue_since: null, method_id: crypto.randomUUID(), method: "Visa 4417", declined_on: null, declined_why: null, hold: null };
  await page.route(`**/v1/desk/people/${id}*`, (route) => route.fulfill({ json: { ...card, todos: [], payers: [payer], decision: { ...card.decision, allowed: false, reason: "owes", words: "Overdue: 129.00 USD." } } }));
  let answers = () => {};
  const slow = new Promise<void>((done) => { answers = done; });
  await page.route("**/v1/desk/charges", async (route) => { await slow; await route.fulfill({ status: 201, json: { state: "paid", amount_minor: 12_900 } }); });
  await callChild();
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  await personAt(nameOf(member)).getByRole("button", { name: /^Charge Visa 4417/ }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Charge Visa 4417, $129.00" }).click();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await callChild();
  answers();
  await expect(page.getByText("$129.00 taken from Visa 4417.")).toBeVisible();
  await expect(personAt(nameOf(child))).toBeVisible();
  await expect(personAt(nameOf(member))).toHaveCount(0);
  await page.unroute("**/v1/desk/charges");
  await page.unroute(`**/v1/desk/people/${id}*`);
});

test("somebody another desk has is not taken by accident, and can be taken over", async () => {
  await openDesk();
  const [over] = await refused("ended", 1);
  await scan((await get<{ code: string }>(`/v1/people/${over!.id}/entry-code`)).code);
  await expect(line().getByRole("button", { name: new RegExp(over!.name) }).first()).toBeVisible();
  const { waiting } = await get<{ waiting: { person_id: string; name: string }[] }>(`/v1/desk/floor?club_id=${club}`);
  expect(waiting.length, "somebody was refused before").toBeGreaterThan(0);
  const [first] = waiting;
  await page.route("**/v1/desk/floor?*", async (route) => {
    const answer = await route.fetch(), body = await answer.json();
    await route.fulfill({ response: answer, json: { ...body, waiting: body.waiting.map((w: { person_id: string }) => (w.person_id === first!.person_id ? { ...w, taken_by: "Priya Santoro", mine: false } : w)) } });
  });
  await page.reload();
  await expect(line().getByText("With Priya")).toBeVisible();
  await line().getByRole("button", { name: new RegExp(first!.name) }).first().click();
  await expect(page.getByText("With Priya Santoro.")).toBeVisible();
  const [taken] = await Promise.all([page.waitForRequest("**/v1/desk/waiting/take"), page.getByRole("button", { name: "Take over" }).click()]);
  expect(taken.postDataJSON()).toMatchObject({ person_id: first!.person_id, over: true });
  await page.unrouteAll({ behavior: "wait" });
});

test("forty in line are grouped by what is in the way", async () => {
  const reasons = ["owes", "unsigned", "frozen", "ended"];
  const waiting = Array.from({ length: 40 }, (_, n) => ({ person_id: crypto.randomUUID(), name: `Member ${n + 1}`, photo: null, reason: reasons[n % 4], words: "", since: new Date(Date.now() - (40 - n) * 20_000).toISOString(), taken_by: null, mine: false }));
  await page.route("**/v1/desk/floor?*", (route) => route.fulfill({ json: { waiting, came_in: [], in_today: 0, card_lengths: [], machines: 0, not_working: [] } }));
  await openDesk();
  await expect(line().getByRole("heading", { name: /^Overdue ?10$/ })).toBeVisible();
  await expect(line().getByRole("button")).toHaveCount(40);
  // The list moves by itself, and the page stays where it is.
  expect(await page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight)).toBeLessThanOrEqual(0);
  await axe();
  await pictures("desk-forty", page, large);
  await page.unroute("**/v1/desk/floor?*");
});

test("one line says what does not work, and nothing is said while all is well", async () => {
  const bar = page.locator(".desk-bar"), told = page.locator(".desk-wrong");
  let wrong: object[] = [], machines = 2, lost = false;
  await page.route("**/v1/desk/floor?*", async (route) => {
    if (lost) return route.abort();
    const answer = await route.fetch();
    return route.fulfill({ response: answer, json: { ...(await answer.json()), machines, not_working: wrong } });
  });
  await openDesk();
  await expect(bar.getByText("Doors and machines work")).toBeAttached();
  await expect(told).toBeEmpty();
  const last_seen_at = new Date(Date.now() - 600_000).toISOString();
  wrong = [{ machine_id: crypto.randomUUID(), name: "Door 2", why: "quiet", last_seen_at }];
  await expect(told).toHaveText(/^Door 2 has not been heard since .*\d{1,2}:\d{2}.*\.$/, { timeout: 15_000 });
  await expect(bar.getByText("Doors and machines work")).toHaveCount(0);
  wrong = [...wrong, { machine_id: crypto.randomUUID(), name: "Pool door", why: "broken", last_seen_at }];
  await told.getByRole("button", { name: "1 more" }).click({ timeout: 15_000 });
  await expect(page.getByRole("dialog").getByText("Pool door does not work.")).toBeVisible();
  await axe();
  await page.keyboard.press("Escape");
  await pictures("desk-not-working", page, large);
  // One answer that is lost is no news. Harbor is only silent once a second one is missed.
  wrong = []; machines = 0;
  await expect(told).toBeEmpty({ timeout: 15_000 });
  lost = true;
  await expect(told).toHaveText(/^Harbor has not answered since .+\.$/, { timeout: 40_000 });
  lost = false;
  await expect(told).toBeEmpty({ timeout: 20_000 });
  await expect(bar.getByText("Doors and machines work")).toHaveCount(0);
  await page.unrouteAll({ behavior: "wait" });
});

test("the one main button is what puts it right, and there is none when nothing here does", async () => {
  const id = member.person_id, card = await get<Card & { todos: unknown[]; payers: object[] }>(`/v1/desk/people/${id}?club_id=${club}`);
  const past = new Date(Date.now() - 20 * 86_400_000).toISOString().slice(0, 10);
  const hold = "There is news about an earlier payment that somebody has to look at first. Take nothing for what they owe until then. Billing is looking at it.";
  const cases = [
    ["desk-owes", "owes", `Overdue: 129.00 USD since ${past}.`, "Don’t let in yet", [/^Charge Visa 4417, \$129\.00/]],
    ["desk-news", "owes", `Overdue: 129.00 USD since ${past}.`, "Don’t let in yet", []],
    ["desk-hours", "outside_hours", "Off peak starts at 14:00 today.", "Don’t let in yet", []],
    ["desk-paused", "frozen", "The membership is frozen.", "Don’t let in yet", [/^End the freeze/]],
    ["desk-blocked", "blocked", "Blocked from coming in. Unpaid damage.", "Don’t let in", []],
    ["desk-no-plan", "no_membership", "No membership.", "Don’t let in", [/^Sell a membership/]],
    ["desk-ended", "ended", `The membership ended on ${past}.`, "Don’t let in", [/^Renew/]],
  ] as const;
  for (const [name, reason, words, word, black] of cases) {
    const payer = { person_id: id, name: nameOf(member), owes_minor: reason === "owes" ? 12_900 : 0, overdue_minor: reason === "owes" ? 12_900 : 0, overdue_since: null, method_id: crypto.randomUUID(), method: "Visa 4417", declined_on: null, declined_why: null, hold: name === "desk-news" ? hold : null };
    await page.route(`**/v1/desk/people/${id}*`, (route) => route.fulfill({ json: { ...card, todos: [], payers: [payer], decision: { ...card.decision, allowed: false, reason, words } } }));
    await openDesk();
    await field().fill(nameOf(member));
    await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
    const now = personAt(nameOf(member));
    await expect(now.getByText(word, { exact: true })).toBeVisible();
    await expect(now.locator(".button.main")).toHaveText([...black]);
    await expect(now.getByRole("button", { name: "Let in anyway" })).toHaveCount(reason === "blocked" ? 0 : 1);
    await axe();
    await pictures(name);
    if (name === "desk-news") {
      await expect(now.getByText(hold)).toBeVisible();
      await page.keyboard.press("p");
      await expect(page.getByRole("dialog")).toHaveCount(0);
      await expect(now.getByRole("button", { name: /^(Charge|Take) .*\$/ })).toHaveCount(0);
    }
    if (name === "desk-owes") {
      // Enter never takes money. A press on the button that names the card and the sum does, and two presses do it once.
      const heard = changes(), asked: unknown[] = [];
      await page.route("**/v1/desk/charges", async (route) => { asked.push(route.request().postDataJSON()); await new Promise((r) => setTimeout(r, 200)); await route.fulfill({ status: 201, json: { state: "declined", amount_minor: 12_900, decline_text: "The card has expired." } }); });
      await page.keyboard.press("p");
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByRole("radio", { name: "Visa 4417, on file" })).toBeChecked();
      await page.keyboard.press("Enter");
      await page.waitForTimeout(200);
      expect(heard.made.filter((p) => p.includes("charges") || p.includes("payments"))).toEqual([]);
      await axe();
      await pictures("desk-pay");
      await dialog.getByRole("button", { name: "Charge Visa 4417, $129.00" }).dblclick();
      await expect(dialog.getByText("The card has expired. Nothing was taken.")).toBeVisible();
      expect(asked).toEqual([expect.objectContaining({ amount_minor: 12_900, owed_minor: 12_900, person_id: id })]);
      await dialog.getByRole("button", { name: "Close" }).last().click();
      heard.stop();
      await page.unroute("**/v1/desk/charges");
      // The same is being charged somewhere else at this moment. The desk says so and takes nothing beside it.
      const detail = "The card or bank account is being charged for this right now. Nothing was written down. Look again in a minute, and before you take other money.";
      let refusals = 0;
      await page.route("**/v1/desk/payments", (route) => { refusals++; return route.fulfill({ status: 409, contentType: "application/problem+json", body: JSON.stringify({ type: "being_asked", status: 409, detail }) }); });
      await page.keyboard.press("p");
      await dialog.getByRole("radio", { name: "Other way" }).check();
      await dialog.getByRole("radio", { name: "Cash" }).check();
      await dialog.getByRole("button", { name: "Take $129.00" }).click();
      await expect(dialog.getByRole("alert").getByText(detail)).toBeVisible();
      await axe();
      await pictures("desk-being-charged");
      expect(refusals).toBe(1);
      await dialog.getByRole("button", { name: "Cancel" }).click();
      await page.unroute("**/v1/desk/payments");
    }
    await page.unroute(`**/v1/desk/people/${id}*`);
  }
});

test("with the length of its cards known, a scan that pauses is waited for and one that lost its end is not taken for a stranger", async () => {
  const value = "71330482";
  const given = await page.request.post(`/v1/people/${member.person_id}/cards`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID() }, data: { value, kind: "card" } });
  expect(given.ok(), await given.text()).toBe(true);
  const say = async (lengths: string) => {
    await page.goto("/access");
    await page.getByRole("region", { name: "Tidewater Foundry" }).or(page.locator(".section").filter({ hasText: "Tidewater Foundry" })).first().getByRole("button", { name: "Change" }).click();
    await page.getByLabel("Letters and digits on a card").fill(lengths);
    await page.getByRole("button", { name: "Save rules" }).click();
    await expect(page.getByText("Rules saved.")).toBeVisible();
  };
  await say("8");
  await expect(page.getByText("8 letters or digits")).toBeVisible();
  const floor = page.waitForResponse((r) => r.url().includes("/v1/desk/floor"));
  await openDesk();
  await floor;
  await digits(value.slice(0, 5), false);
  await page.waitForTimeout(1_100);
  await digits(value.slice(5));
  await expect(personAt(nameOf(member))).toBeVisible();
  await page.keyboard.press("Escape");
  await digits(value.slice(0, 6));
  await expect(page.getByText("This card was not read completely. It says nothing about the person.")).toBeVisible();
  await say("");
  await page.goto("/entries?view=unread");
  await expect(rows().first()).toContainText("Card not read");
  await page.goto("/entries?show=readers");
  await expect(rows().first()).toBeVisible();
  await axe();
  await pictures("entries-readers");
});

test("a card nobody has is said, stays in the field, and can be given to somebody", async () => {
  await openDesk();
  await digits("9990001112223");
  await expect(page.getByText("Scan again", { exact: true })).toBeVisible();
  await expect(page.getByText("It says nothing about the person.")).toBeVisible();
  await expect(field()).toHaveValue("");
  await expect(page.getByRole("region", { name: "Not let in" }).getByText("Card not read").first()).toBeVisible();
  await axe();
  await pictures("desk-not-read");
  await digits("9990001112223");
  await expect(page.getByText("Nothing matches that code.")).toBeVisible();
  await expect(field()).toHaveValue("9990001112223");
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  await page.getByRole("button", { name: `Give it to ${member.first_name}` }).click();
  await expect(page.getByText(`The card is ${member.first_name}'s now.`)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(field()).toBeFocused();
});

test("something lent is given back", async () => {
  await openDesk();
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  const now = personAt(nameOf(member));
  await now.getByRole("button", { name: "Lend" }).click();
  await page.getByRole("dialog").getByLabel("What they take along").fill("Lock 14");
  await page.getByRole("dialog").getByRole("button", { name: "Lend" }).click();
  await expect(now.getByText("Lock 14")).toBeVisible();
  await now.getByRole("button", { name: "Give back" }).click();
  await expect(now.getByText("Lock 14")).toHaveCount(0);
});

test("a new member is asked for once, on one page, and is not taken for somebody else", async () => {
  await openDesk();
  await page.getByRole("button", { name: "New member" }).click();
  const form = page.getByRole("article", { name: "New member" });
  await form.getByLabel("First name").fill(member.first_name);
  await form.getByLabel("Last name").fill(member.last_name);
  const here = form.getByRole("region", { name: "Already here?" });
  await expect(here.getByRole("button", { name: "Open" }).first()).toBeVisible();
  await axe();
  await pictures("desk-new-member", page, large);
  await form.getByLabel("First name").fill("Wilhelmina");
  await form.getByLabel("Last name").fill("Ashdown");
  await expect(here).toHaveCount(0);
  // The same phone number is the same person until somebody says otherwise.
  const phone = await somePhone();
  await form.getByLabel("Phone").fill(phone);
  await expect(form.getByRole("region").filter({ hasText: "has this phone number already" })).toBeVisible();
  const heard = changes();
  await form.getByRole("button", { name: "Add as a second person" }).click();
  await expect(page.getByRole("dialog", { name: "Add Wilhelmina Ashdown as a second person?" })).toBeVisible();
  expect(heard.made).toEqual([]);
  heard.stop();
  await axe();
  await pictures("desk-second-person");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await form.getByLabel("Phone").fill("");
  await form.getByRole("button", { name: "Add Wilhelmina" }).click();
  await form.getByRole("radio").first().check();
  await expect(form.getByRole("region", { name: "First bill" })).toBeVisible();
  await axe();
  await pictures("desk-new-plan");
  await form.getByRole("button", { name: "Start the membership" }).click();
  await expect(personAt("Wilhelmina Ashdown")).toBeVisible();
  // From the card, a freeze is a reason and a press.
  await page.keyboard.press("f");
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("group", { name: "Reason" }).getByRole("radio").first()).toBeVisible();
  await axe();
  await pictures("desk-freeze");
  await dialog.getByRole("button", { name: "Cancel" }).click();
});

test("a guest is added and checked in", async () => {
  await openDesk();
  await page.getByRole("button", { name: "Add a guest" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name", { exact: true }).fill("Wren Osei");
  await dialog.getByLabel("Reason for an extra guest").fill("Looking around");
  await axe();
  await pictures("desk-guest");
  await dialog.getByRole("button", { name: "Add guest" }).click();
  await expect(personAt("Wren Osei")).toBeVisible();
  await personAt("Wren Osei").getByRole("button", { name: "Check in" }).click();
  await expect(page.getByText(/^Checked in at /)).toBeVisible();
});

test("a class is booked for whoever stands there, and the basket stays with one person", async () => {
  await openDesk();
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  const book = personAt(nameOf(member)).getByRole("region", { name: "Next classes" }).getByRole("button", { name: /^Book / }).first();
  if (await book.isVisible().catch(() => false)) {
    await book.click();
    const anyway = page.getByRole("dialog");
    await expect(anyway.or(page.getByText(/is booked into/)).first()).toBeVisible();
    if (await anyway.isVisible()) await anyway.getByRole("button", { name: /Close|Cancel/ }).last().click();
  }
  await digits("0850001000061");
  await expect(page.getByRole("region", { name: "Basket" }).getByText("Swim goggles", { exact: true })).toBeVisible();
  // Somebody else is scanned, and the sale stays. Enter does nothing to it either.
  const basket = page.getByRole("region", { name: "Basket" });
  await scan(await codeOf(child));
  await expect(page.getByText(new RegExp(`^${nameOf(child)}(:| is checked in)`))).toBeVisible();
  await expect(personAt(nameOf(member))).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(basket).toBeVisible();
  await page.getByRole("button", { name: "Next in line" }).click();
  const leaving = page.getByRole("dialog", { name: "Leave this sale?" });
  await axe();
  await pictures("desk-leave-sale");
  await leaving.getByRole("button", { name: "Keep selling" }).click();
  await expect(basket).toBeVisible();
  await page.keyboard.press("Escape");
  await leaving.getByRole("button", { name: "Leave the sale" }).click();
  await expect(basket).toHaveCount(0);
  await expect(field()).toBeFocused();
});

test("scanned items are sold for cash, and one comes back", async () => {
  await openDesk();
  await digits("0850001000061");
  await digits("0850001000061");
  const basket = page.getByRole("region", { name: "Basket" });
  await expect(basket.getByText("Swim goggles", { exact: true })).toBeVisible();
  await expect(basket.getByText("$52.26", { exact: true })).toBeVisible();
  await axe();
  await pictures("desk-sell");
  await basket.getByRole("button", { name: "Take $52.26" }).click();
  const paying = page.getByRole("dialog");
  await paying.getByRole("radio", { name: "Cash" }).check();
  await paying.getByLabel(/Cash received/).fill("60");
  await expect(paying.getByText("$7.74")).toBeVisible();
  await axe();
  await pictures("desk-cash");
  await paying.getByRole("button", { name: "Take $52.26" }).click();
  await expect(page.getByRole("status").getByText("Change $7.74")).toBeVisible();

  await page.goto("/sales");
  await rows().first().click();
  await page.getByRole("button", { name: "Return items" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How many of Swim goggles").selectOption("1");
  await dialog.getByLabel("Reason").fill("Too small");
  await pictures("sale-return");
  await dialog.getByRole("button", { name: "Give back $26.13" }).click();
  await expect(page.getByText("$26.13 given back.")).toBeVisible();
  // The list and the panel say the same sum, and the return leads to its sale.
  const row = rows().filter({ hasText: "Return" }).first();
  await expect(row).toContainText("-$26.13");
  await row.click();
  await expect(page.getByRole("complementary").getByText("Given back", { exact: true })).toBeVisible();
  await pictures("sale-returned");
  await page.getByRole("complementary").getByRole("link", { name: /^Receipt \d+$/ }).click();
  await expect(page.getByRole("heading", { name: /^Sale \d+$/ })).toBeVisible();
  await axe();
});

/** Different people of the demo who are refused for this reason at this club, read from the search of the desk. */
async function refused(reason: string, most: number, fits = (_: { here_today: boolean }) => true) {
  const out = new Map<string, string>();
  for (const a of "abcdefghijklmnoprstvwz") {
    for (const b of "aeiou") {
      const { people } = await get<{ people: { person_id: string; name: string; reason: string; here_today: boolean }[] }>(`/v1/desk/find?club_id=${club}&text=${a}${b}`);
      for (const p of people) if (p.reason === reason && fits(p)) out.set(p.person_id, p.name);
      if (out.size >= most) return [...out].slice(0, most).map(([id, name]) => ({ id, name }));
    }
  }
  return [...out].map(([id, name]) => ({ id, name }));
}

test("things come back from the desk, the damaged one not to the shelf", async () => {
  const left = async (name: string) => (await get<{ name: string; on_hand: number }[]>(`/v1/stock?club_id=${club}`)).find((i) => i.name === name)!.on_hand;
  await openDesk();
  await digits("0850001000061");
  await digits("0850001000078");
  const basket = page.getByRole("region", { name: "Basket" });
  await expect(basket.getByText("Swim cap", { exact: true })).toBeVisible();
  await basket.getByRole("button", { name: /^Take / }).click();
  await page.getByRole("dialog").getByRole("radio", { name: "Cash" }).check();
  await page.getByRole("dialog").getByRole("button", { name: /^Take / }).click();
  await expect(basket).toHaveCount(0);
  const before = [await left("Swim goggles"), await left("Swim cap")];
  await page.getByRole("banner").or(page.locator(".desk-bar")).last().getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Return items" }).click();
  const find = page.getByRole("dialog", { name: "Return items" });
  await expect(find.getByRole("searchbox", { name: "Receipt" })).toBeFocused();
  await expect(find.getByRole("button", { name: /^Choose receipt/ }).first()).toBeVisible();
  await axe();
  await pictures("desk-return-find");
  await find.getByRole("button", { name: /^Choose receipt/ }).first().click();
  const dialog = page.getByRole("dialog", { name: /^Return from receipt/ });
  await dialog.getByLabel("How many of Swim goggles").selectOption("1");
  await dialog.getByLabel("How many of Swim cap").selectOption("1");
  await dialog.getByRole("checkbox", { name: /Swim cap$/ }).check();
  await dialog.getByLabel("Reason", { exact: true }).fill("The strap broke");
  await axe();
  await pictures("desk-return");
  await dialog.getByRole("button", { name: /^Give back / }).click();
  await expect(page.getByText(/given back\.$/)).toBeVisible();
  expect([await left("Swim goggles"), await left("Swim cap")]).toEqual([before[0]! + 1, before[1]!]);
});

/** The sales of this club that were not there at first. */
async function newSales() {
  const ids = async () => (await get<{ id: string }[]>(`/v1/desk/sales?club_id=${club}&limit=200`)).map((s) => s.id), were = new Set(await ids());
  return async () => (await ids()).filter((id) => !were.has(id)).length;
}
const SALES = "**/v1/desk/sales", basketOn = (at: Page) => at.getByRole("region", { name: "Basket" });
/** Goggles for $26.13, paid by check. */
async function sellGoggles(at = page) {
  await at.getByRole("searchbox", { name: "Find an item" }).fill("Swim goggles");
  await at.getByRole("button", { name: /^Swim goggles/ }).click();
  await basketOn(at).getByRole("button", { name: "Take $26.13" }).click();
  const paying = at.getByRole("dialog", { name: "Take $26.13" });
  await paying.getByRole("radio", { name: "Check" }).check();
  await paying.getByRole("textbox").last().fill("1182");
  await paying.getByRole("button", { name: "Take $26.13" }).click();
}

test("a sale is made once when the page is loaded again before the answer", async () => {
  const sold = await newSales();
  await openDesk();
  const far = await slowly(1_500, "/v1/desk/sales"), desk = await context.newPage();
  await desk.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  await desk.goto(`${far.at}/desk`);
  const sent = desk.waitForRequest((r) => r.method() === "POST" && r.url().endsWith("/v1/desk/sales"));
  await sellGoggles(desk);
  await sent;
  await desk.reload();
  await expect(desk.getByText("Sold for $26.13")).toBeVisible({ timeout: 30_000 });
  await expect.poll(sold).toBe(1);
  // Said once. Loaded again, there is nothing left to ask.
  await desk.reload();
  await expect(desk.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused();
  await expect(desk.getByText("Sold for $26.13")).toHaveCount(0);
  expect(await sold()).toBe(1);
  await desk.close();
  far.stop();
});

test("a sale whose answer is lost is asked for with its own key until Harbor says how it ended", async () => {
  const sold = await newSales(), keys: string[] = [], problem = (status: number, type: string) => ({ status, contentType: "application/problem+json", body: JSON.stringify({ type, status, detail: "Not now." }) });
  await openDesk();
  // It is made, and the connection is cut before the answer. What comes after that says nothing about it.
  await page.route(SALES, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    const key = route.request().headers()["idempotency-key"]!;
    keys.push(key);
    if (key !== keys[0]) return route.continue();
    const turn = keys.filter((k) => k === key).length;
    if (turn === 1) { await route.fetch(); return route.abort("connectionreset"); }
    if (turn === 2) return route.fulfill(problem(503, "busy"));
    if (turn === 3) return route.fulfill(problem(429, "too_many"));
    if (turn === 4) return route.fulfill({ status: 200, contentType: "text/html", body: "<p>One moment</p>" });
    if (turn === 5) return route.fulfill(problem(403, "forbidden"));
    return route.continue();
  });
  await sellGoggles();
  const unknown = page.getByRole("status").filter({ hasText: /^Harbor has not said yet whether the sale of \$26\.13/ });
  await expect(unknown).toBeVisible();
  await expect(basketOn(page)).toHaveCount(0);
  await axe();
  await pictures("desk-unanswered");
  // The next person takes the same. That is a sale of its own.
  await sellGoggles();
  await expect.poll(sold).toBe(2);
  await expect(unknown).toHaveCount(0, { timeout: 60_000 });
  await expect(page.getByText("Sold for $26.13").first()).toBeVisible();
  expect(keys.filter((k) => k === keys[0]).length).toBe(6);
  expect(new Set(keys).size).toBe(2);
  expect(await sold()).toBe(2);
  await page.unroute(SALES);

  // One that never arrived is made when Harbor answers again.
  let cut = 2;
  await page.route(SALES, (route) => (route.request().method() === "POST" && cut-- > 0 ? route.abort("connectionrefused") : route.continue()));
  await openDesk();
  await sellGoggles();
  await expect(unknown).toBeVisible();
  await expect(unknown).toHaveCount(0, { timeout: 30_000 });
  await expect(page.getByText("Sold for $26.13")).toBeVisible();
  expect(await sold()).toBe(3);
  await page.unroute(SALES);
});

test("a sale that Harbor refused is not asked for again", async () => {
  const sold = await newSales(), changed = (body: string) => body.replace(/"unit_minor":\d+/, '"unit_minor":1');
  let sent = 0, cut = 0;
  await page.route(SALES, (route) => {
    if (route.request().method() !== "POST") return route.continue();
    sent++;
    return cut-- > 0 ? route.abort("connectionreset") : route.continue({ postData: changed(route.request().postData()!) });
  });
  await openDesk();
  await sellGoggles();
  await expect(page.getByRole("dialog").getByText(/now costs/)).toBeVisible();
  await page.reload();
  await expect(field()).toBeFocused();
  await page.waitForTimeout(3_000);
  expect(sent).toBe(1);
  await expect(page.getByText(/sale of \$26\.13/)).toHaveCount(0);

  // The answer is lost first, and then it is a refusal.
  cut = 1;
  await sellGoggles();
  const unsold = page.getByRole("alert").filter({ hasText: /^The sale of \$26\.13 at .* was not made/ });
  await expect(unsold.getByText(/now costs/)).toBeVisible({ timeout: 20_000 });
  await axe();
  await pictures("desk-unsold");
  await unsold.getByRole("button", { name: "Put it back in the basket" }).click();
  await expect(basketOn(page).getByRole("button", { name: "Take $26.13" })).toBeVisible();
  await expect(unsold).toHaveCount(0);
  await page.unroute(SALES);
  await page.reload();
  await expect(field()).toBeFocused();
  await page.waitForTimeout(3_000);
  expect(sent).toBe(3);
  await expect(page.getByText(/sale of \$26\.13/)).toHaveCount(0);
  expect(await sold()).toBe(0);
});

test("asking about a sale on account charges nobody", async () => {
  const sold = await newSales(), lines = basketOn(page), sent: string[] = [];
  let arrives = true;
  await page.route(SALES, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    sent.push(route.request().headers()["idempotency-key"]!);
    if (arrives) await route.fetch();
    return route.abort("connectionreset");
  });
  const onAccount = async () => {
    await openDesk();
    await field().fill(nameOf(member));
    await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
    await expect(personAt(nameOf(member))).toBeVisible();
    await page.getByRole("searchbox", { name: "Find an item" }).fill("Swim goggles");
    await page.getByRole("button", { name: /^Swim goggles/ }).click();
    await lines.getByRole("button", { name: /^On account/ }).click();
  };
  // It arrived, and only the answer was lost.
  await onAccount();
  await expect(page.getByText("Sold for $26.13")).toBeVisible({ timeout: 20_000 });
  expect(await sold()).toBe(1);
  // It never arrived. It is not made by asking, and the desk says so.
  arrives = false;
  await onAccount();
  const unsold = page.getByRole("alert").filter({ hasText: /^The sale of \$26\.13 at .* was not made/ });
  await expect(unsold.getByText("It never reached Harbor, so nothing was charged.")).toBeVisible({ timeout: 20_000 });
  expect(await sold()).toBe(1);
  expect(sent.length, "neither was sent a second time").toBe(2);
  await unsold.getByRole("button", { name: "Put it back in the basket" }).click();
  await expect(lines.getByRole("button", { name: /^On account/ })).toBeVisible();
  // Part of it was cash. That is on the counter, so the desk says to give it back.
  await lines.getByRole("button", { name: "Take $26.13" }).click();
  const paying = page.getByRole("dialog", { name: "Take $26.13" });
  await paying.getByRole("radio", { name: "Cash" }).check();
  await paying.getByLabel(/Cash received/).fill("20");
  await paying.getByRole("button", { name: "Pay the rest another way" }).click();
  await paying.getByRole("radio", { name: "On account" }).check();
  await paying.getByRole("button", { name: "Take $6.13" }).click();
  await expect(unsold.getByText("Give back any cash or check you were given, or sell it again.")).toBeVisible({ timeout: 20_000 });
  expect(sent.length, "it was not sent again by itself").toBe(3);
  expect(await sold()).toBe(1);
  await unsold.getByRole("button", { name: "Close" }).click();
  await page.unroute(SALES);
  // The goggles come back, so nothing is left to pay for whoever comes in later.
  type Sold = { id: string; lines: { id: string }[]; payments: { method: string; amount_minor: number; payer_id: string }[] };
  const [{ id }] = await get<[Sold]>(`/v1/desk/sales?club_id=${club}&limit=1`), whole = await get<Sold>(`/v1/desk/sales/${id}`);
  const [{ method, amount_minor, payer_id }] = whole.payments as [Sold["payments"][number]];
  expect([method, amount_minor]).toEqual(["on_account", 2613]);
  const back = await page.request.post(`/v1/desk/sales/${id}/returns`, { headers: { "x-harbor-request": "1", "idempotency-key": `goggles back ${Date.now()}` }, data: { reason: "Not opened", lines: [{ line_id: whole.lines[0]!.id, quantity: 1, to_shelf: true }], payments: [{ method, amount_minor, payer_id }] } });
  expect(back.status()).toBe(201);
});

test("what was just bought on account stops nobody, and the same balance does once the days of grace are over", async () => {
  // This club asks about everything that is overdue, and its days of grace are none.
  const found = await refused("ok", 60, (p) => !p.here_today);
  type Paying = Card & { payers: { owes_minor: number }[] };
  let buyer: Paying | undefined;
  for (const { id } of found) {
    const card = await get<Paying>(`/v1/desk/people/${id}?club_id=${club}`);
    // Two people may share a name, and the story opens them by it.
    const { people } = await get<{ people: object[] }>(`/v1/desk/find?club_id=${club}&text=${encodeURIComponent(nameOf(card))}`);
    if (people.length === 1 && card.age >= 18 && card.payers.every((p) => p.owes_minor === 0)) { buyer = card; break; }
  }
  expect(buyer, "the demo has somebody who owes nothing and has not come in today").toBeTruthy();
  const name = nameOf(buyer!), now = personAt(name), lines = basketOn(page);
  await openDesk();
  await field().fill(name);
  await page.getByRole("option", { name: new RegExp(name) }).first().click();
  await expect(now.getByRole("button", { name: "Check in", exact: true })).toBeVisible();
  await page.getByRole("searchbox", { name: "Find an item" }).fill("Swim goggles");
  await page.getByRole("button", { name: /^Swim goggles/ }).click();
  await lines.getByRole("button", { name: /^On account/ }).click();
  await expect(page.getByText("Sold for $26.13")).toBeVisible();

  await scan(await codeOf(buyer!));
  await expect(now.getByText(/^Checked in at /)).toBeVisible();
  await expect(now.getByText("$26.13", { exact: true })).toBeVisible();
  await expect(now.getByText("Don’t let in yet")).toHaveCount(0);
  await axe();
  await pictures("desk-bought-on-account");
  await now.getByRole("button", { name: "Undo" }).click();
  await expect(now.getByRole("button", { name: "Check in", exact: true })).toBeVisible();

  // The next day. The books are only ever added to, so the day of this one sale is moved past that rule.
  const [{ id }] = await get<[{ id: string }]>(`/v1/desk/sales?club_id=${club}&limit=1`);
  const moved = execFileSync("psql", [process.env.DATABASE_URL ?? "postgres://harbor:harbor@127.0.0.1:5432/harbor", "-qAtc", `SET session_replication_role = replica; UPDATE billing.ledger_entry SET entry_date = entry_date - 1 WHERE txn_id = (SELECT id FROM billing.ledger_txn WHERE source_id = '${id}') RETURNING 1`]);
  expect(moved.toString().trim()).toMatch(/^1/);
  await scan(await codeOf(buyer!));
  // The band says it, and the last entries below repeat it.
  await expect(now.locator(".answer-said")).toHaveText(/^Don’t let in yetOverdue: \$26\.13 since .+\.$/);
  await expect(now.locator(".button.main")).toHaveText([/\$26\.13/]);
  await axe();
  await pictures("desk-overdue-on-account");

  // The goggles come back, and nothing stands in the way any more.
  const whole = await get<{ lines: { id: string }[]; payments: { method: string; amount_minor: number; payer_id: string }[] }>(`/v1/desk/sales/${id}`);
  const back = await page.request.post(`/v1/desk/sales/${id}/returns`, { headers: { "x-harbor-request": "1", "idempotency-key": `goggles back ${Date.now()}` }, data: { reason: "Not opened", lines: [{ line_id: whole.lines[0]!.id, quantity: 1, to_shelf: true }], payments: whole.payments.map(({ method, amount_minor, payer_id }) => ({ method, amount_minor, payer_id })) } });
  expect(back.status()).toBe(201);
  await scan(await codeOf(buyer!));
  await expect(now.getByText(/^Checked in at /)).toBeVisible();
});

test("a return whose answer is lost gives the money back once", async () => {
  const made = await newSales(), RETURNS = "**/v1/desk/sales/*/returns", keys: string[] = [];
  const goggles = (await get<{ id: string; name: string; price_minor: number }[]>(`/v1/stock?club_id=${club}`)).find((i) => i.name === "Swim goggles")!;
  const sold = await page.request.post("/v1/desk/sales", { headers: { "x-harbor-request": "1", "idempotency-key": `two goggles ${Date.now()}` }, data: { club_id: club, lines: [{ item_id: goggles.id, quantity: 2, unit_minor: goggles.price_minor }], payments: [{ method: "check", amount_minor: 5226, reference: "1183" }] } });
  expect(sold.status()).toBe(201);
  const { id } = (await sold.json()) as { id: string };
  await page.route(RETURNS, async (route) => {
    keys.push(route.request().headers()["idempotency-key"]!);
    if (keys.length === 1) { await route.fetch(); return route.abort("connectionreset"); }
    return keys.length < 4 ? route.abort("connectionrefused") : route.continue();
  });
  await page.goto(`/sales?open=${id}`);
  await page.getByRole("button", { name: "Return items" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How many of Swim goggles").selectOption("1");
  await dialog.getByLabel("Reason").fill("Too small");
  await dialog.getByRole("button", { name: "Give back $26.13" }).click();
  const unknown = page.getByRole("status").filter({ hasText: /^Harbor has not said yet whether the return of \$26\.13/ });
  await expect(unknown.getByText("Do not give the money back a second time.")).toBeVisible();
  await axe();
  await pictures("sale-return-unanswered");
  // The next page goes on asking.
  await page.goto("/sales");
  await expect(page.getByRole("status").getByText("$26.13 given back")).toBeVisible({ timeout: 30_000 });
  expect(new Set(keys).size).toBe(1);
  expect(await made(), "the sale and one return").toBe(2);
  const { lines } = await get<{ lines: { returned: number }[] }>(`/v1/desk/sales/${id}`);
  expect(lines[0]!.returned).toBe(1);
  await page.unroute(RETURNS);
});

test("a gift card pays what is on it, and gets that back when the things come back", async () => {
  const send = (path: string, data: object, method = "POST") => page.request.fetch(path, { method, headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data });
  const methods = (await get<{ code: string; switched_on: boolean }[]>(`/v1/desk/pay-methods?club_id=${club}`)).filter((m) => m.switched_on).map((m) => m.code);
  expect((await send("/v1/desk/pay-methods", { club_id: club, methods: [...new Set([...methods, "gift_card", "check"])] }, "PUT")).status()).toBe(200);
  const opened = await send("/v1/billing/accounts", { club_id: club, person_id: member.person_id });
  const made = await send("/v1/billing/gift-cards", { account_id: ((await opened.json()) as { id: string }).id, amount_minor: 1000, how: "check", reference: "1190" });
  expect(made.status(), await made.text()).toBe(201);
  const { code, ends_with: end } = (await made.json()) as { code: string; ends_with: string };
  const look = async () => { const r = await send("/v1/desk/gift-cards/look", { club_id: club, code }); return r.ok() ? ((await r.json()) as { left_minor: number }).left_minor : ((await r.json()) as { detail: string }).detail; };
  expect(await look()).toBe(1000);

  // Ten dollars of the goggles are on the card, and a check pays the rest.
  const goggles = async () => {
    await openDesk();
    await page.getByRole("searchbox", { name: "Find an item" }).fill("Swim goggles");
    await page.getByRole("button", { name: /^Swim goggles/ }).click();
    await basketOn(page).getByRole("button", { name: "Take $26.13" }).click();
    await paying.getByRole("radio", { name: "Gift card" }).check();
    await paying.getByLabel("Code on the card").fill(code.toLowerCase());
  };
  const paying = page.getByRole("dialog"), sold = await newSales();
  await goggles();
  await expect(paying.getByText(`The card ending in ${end} has $10.00.`)).toBeVisible();
  await paying.getByRole("button", { name: "Add $10.00" }).click();
  await expect(paying.getByRole("region", { name: "Paid so far" })).toContainText(`Gift card, ${end}`);
  await paying.getByRole("radio", { name: "Check" }).check();
  await paying.getByRole("textbox").last().fill("1191");
  await axe();
  await pictures("desk-gift-card-real");
  await paying.getByRole("button", { name: "Take $16.13" }).click();
  await expect(page.getByText("Sold for $26.13")).toBeVisible();
  expect(await sold()).toBe(1);
  const [{ id }] = await get<[{ id: string }]>(`/v1/desk/sales?club_id=${club}&limit=1`);
  const receipt = await (await page.request.get(`/v1/desk/sales/${id}`)).text();
  expect((JSON.parse(receipt) as { payments: { method: string; amount_minor: number; reference: string }[] }).payments.map((p) => [p.method, p.amount_minor, p.reference])).toEqual([["gift_card", 1000, end], ["check", 1613, "1191"]]);
  expect(receipt.toUpperCase(), "the code is not on the receipt").not.toContain(code.toUpperCase());

  // The card is empty, and says so before anything is sold.
  expect(await look()).toBe("Nothing is left on this gift card.");
  await goggles();
  await expect(paying.getByText("Nothing is left on this gift card.")).toBeVisible();
  await expect(paying.getByRole("button", { name: "Take $26.13" })).toBeDisabled();
  await paying.getByRole("button", { name: "Cancel" }).click();
  expect(await sold()).toBe(1);

  // Each part goes back where it came from.
  await page.goto(`/sales?open=${id}`);
  await expect(page.getByText(`Gift card ${end}, $10.00`, { exact: true })).toBeVisible();
  await expect(page.getByText(/^Check \d+, \$16\.13$/)).toBeVisible();
  await pictures("sale-gift-card");
  await page.getByRole("button", { name: "Return items" }).click();
  await paying.getByLabel("How many of Swim goggles").selectOption("1");
  await paying.getByLabel("Reason").fill("Too small");
  await expect(paying.getByText(`Card ending in ${end}`)).toBeVisible();
  await axe();
  await pictures("sale-return-gift-card");
  await paying.getByRole("button", { name: "Give back $26.13" }).click();
  await expect(page.getByText("$26.13 given back").first()).toBeVisible();
  expect(await look()).toBe(1000);
  expect((await send("/v1/desk/pay-methods", { club_id: club, methods }, "PUT")).status()).toBe(200);
});

test("whoever signs in next hears that a sale has no answer, and nothing more", async () => {
  await page.route(SALES, (route) => (route.request().method() === "POST" ? route.abort("connectionreset") : route.continue()));
  const sold = await newSales(), asked = changes();
  await openDesk();
  await sellGoggles();
  await expect(page.getByRole("status").filter({ hasText: /^Harbor has not said yet/ })).toBeVisible();
  // Somebody else is signed in now.
  const session = await get<Record<string, unknown>>("/v1/session");
  await page.route("**/v1/session", (route) => (route.request().method() === "GET" ? route.fulfill({ json: { ...session, id: "0190a000-0000-7000-8000-000000000001", name: "Ada Brandt" } }) : route.continue()));
  await page.reload();
  const told = page.getByRole("status").filter({ hasText: /^A sale by whoever was signed in before, at .*, has no answer yet/ });
  await expect(told).toBeVisible({ timeout: 20_000 });
  await expect(told.getByText("Look in Sales before you do it again.")).toBeVisible();
  await expect(told).not.toContainText("$");
  await axe();
  await pictures("desk-unanswered-other");
  asked.made.length = 0;
  await page.waitForTimeout(4_000);
  expect(asked.made.filter((p) => p.startsWith("/v1/desk/sales"))).toEqual([]);
  expect(await sold()).toBe(0);
  // Back again, the one who sold it is asked for, and it is made once.
  await page.unroute("**/v1/session");
  await page.unroute(SALES);
  await page.reload();
  await expect(page.getByText("Sold for $26.13")).toBeVisible({ timeout: 20_000 });
  expect(await sold()).toBe(1);
  asked.stop();
});

test("a sale at a member's price that is sent again keeps the price that was on the screen", async () => {
  const sold = await newSales(), sent: { key: string; body: { lines: { unit_minor: number }[]; payments: { amount_minor: number }[] } }[] = [];
  type Item = { id: string; name: string; version: number; price_minor: number; rates: { plan_id?: string; price_minor: number }[] };
  const water = async () => (await get<Item[]>(`/v1/stock?club_id=${club}`)).find((i) => i.name === "Water, half litre")!, was = await water();
  const priced = async (rates: Item["rates"]) => {
    const now = await water(), headers = { "x-harbor-request": "1", "idempotency-key": `water ${now.version} ${Date.now()}`, "if-match": `"${now.version}"` };
    expect((await page.request.put(`/v1/stock/${now.id}`, { headers, data: { ...now, club_id: club, on_hand: undefined, rates } })).status()).toBe(200);
  };
  await page.route(SALES, async (route) => {
    const r = route.request();
    if (r.method() !== "POST") return route.continue();
    sent.push({ key: r.headers()["idempotency-key"]!, body: r.postDataJSON() });
    if (sent.length > 1) return route.continue();
    // It is made and the answer is lost. Before it is asked for again, members pay less.
    await route.fetch();
    await priced([{ price_minor: 150 }]);
    return route.abort("connectionreset");
  });
  await openDesk();
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  await expect(personAt(nameOf(member))).toBeVisible();
  await digits("0850001000016");
  await basketOn(page).getByRole("button", { name: "Take $2.00" }).click();
  const paying = page.getByRole("dialog");
  await paying.getByRole("radio", { name: "Cash" }).check();
  await paying.getByRole("button", { name: "Take $2.00" }).click();
  await expect(page.getByText("Sold for $2.00")).toBeVisible({ timeout: 30_000 });
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
  expect(sent[0]!.body.lines[0]!.unit_minor).toBe(200);
  expect(await sold()).toBe(1);
  expect((await get<{ total_minor: number }[]>(`/v1/desk/sales?club_id=${club}&limit=1`))[0]!.total_minor).toBe(200);
  await page.unroute(SALES);
  await priced(was.rates);
});

test("a sale is paid in two ways, or not at all", async () => {
  const sold = await newSales();
  await openDesk();
  const start = async () => {
    await page.getByRole("searchbox", { name: "Find an item" }).fill("Swim goggles");
    await page.getByRole("button", { name: /^Swim goggles/ }).click();
    await basketOn(page).getByRole("button", { name: "Take $26.13" }).click();
    const paying = page.getByRole("dialog", { name: "Take $26.13" });
    await paying.getByRole("radio", { name: "Cash" }).check();
    await paying.getByLabel(/Cash received/).fill("20");
    await expect(paying.getByRole("button", { name: "Take $26.13" })).toBeDisabled();
    await paying.getByRole("button", { name: "Pay the rest another way" }).click();
    await expect(paying.getByRole("region", { name: "Paid so far" }).getByText("$6.13")).toBeVisible();
    return paying;
  };
  const paying = await start();
  await axe();
  // A tablet turned upright in the middle of a payment keeps it open, with what was taken.
  const was = page.viewportSize()!;
  await page.setViewportSize({ width: 820, height: 1180 });
  await expect(paying.getByRole("region", { name: "Paid so far" }).getByText("$6.13")).toBeVisible();
  await page.setViewportSize(was);
  await pictures("desk-two-ways");
  // Stopped before the end, nothing is sold, and the desk says what to give back.
  await paying.getByRole("button", { name: "Cancel" }).click();
  const stop = page.getByRole("dialog", { name: "Stop this payment?" });
  await expect(stop.getByText("$20.00")).toBeVisible();
  await axe();
  await stop.getByRole("button", { name: "Go on" }).click();
  await expect(paying.getByRole("region", { name: "Paid so far" }).getByText("$20.00")).toBeVisible();
  // The page goes with the cash on the counter. Nothing was written down.
  await page.reload();
  await expect(basketOn(page)).toHaveCount(0);
  expect(await sold()).toBe(0);

  await start();
  await paying.getByRole("radio", { name: "Check" }).check();
  await paying.getByRole("textbox").last().fill("1182");
  await paying.getByRole("button", { name: "Take $6.13" }).click();
  await expect(page.getByText("Sold for $26.13")).toBeVisible();
  expect(await sold()).toBe(1);
});

test("a member pays the member's price, and a price for one membership is set", async () => {
  await openDesk();
  const basket = page.getByRole("region", { name: "Basket" });
  await digits("0850001000016");
  await expect(basket.getByRole("button", { name: "Take $2.50" })).toBeVisible();
  // The basket was begun before anybody stood there. It gets their price once they do.
  await field().fill(nameOf(member));
  await page.getByRole("option", { name: new RegExp(nameOf(member)) }).first().click();
  await expect(personAt(nameOf(member))).toBeVisible();
  await expect(basket.getByText("Member price, usually $2.50")).toBeVisible();
  await axe();
  await pictures("desk-member-price");
  await basket.getByRole("button", { name: "Take $2.00" }).click();
  const paying = page.getByRole("dialog");
  await paying.getByRole("radio", { name: "Cash" }).check();
  await paying.getByRole("button", { name: "Take $2.00" }).click();
  await expect(basket).toHaveCount(0);
  await page.goto("/sales");
  await rows().first().click();
  await expect(page.getByRole("complementary").getByText("Member price, usually $2.50")).toBeVisible();

  await page.goto("/stock");
  await rows().filter({ hasText: "Water, half litre" }).first().click();
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Edit Water, half litre" });
  await dialog.getByRole("button", { name: "A price for one membership" }).click();
  await dialog.getByRole("button", { name: /^Membership/ }).click();
  await page.getByRole("option").first().click();
  await dialog.getByLabel("Price", { exact: true }).last().fill("1.50");
  await axe();
  await pictures("stock-member-price");
  await dialog.getByRole("button", { name: "Save changes" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("complementary").getByText(/^\$1\.50 with /)).toBeVisible();
});

test("a whole morning at the desk, from the first scan to a line of ten", async () => {
  test.setTimeout(240_000);
  await openDesk();
  const next = page.getByRole("dialog"), basket = page.getByRole("region", { name: "Basket" });
  const code = async (id: string) => (await get<{ code: string }>(`/v1/people/${id}/entry-code`)).code;

  // A member comes in.
  await scan(await codeOf(member));
  await expect(page.getByText(/^(Already c|C)hecked in, /)).toBeVisible();

  // The next one owes something, pays it in cash and comes in.
  const [owes] = await refused("owes", 1);
  expect(owes, "the demo has somebody at this club with a bill that is due").toBeTruthy();
  await scan(await code(owes!.id));
  const debtor = personAt(owes!.name);
  await expect(debtor.getByText("Don’t let in yet")).toBeVisible();
  await debtor.locator(".button.main").click();
  const other = next.getByRole("radio", { name: "Other way" });
  if (await other.isVisible()) await other.check();
  await next.getByRole("radio", { name: "Cash" }).check();
  const take = next.getByRole("button", { name: /^Take / }), sum = (await take.textContent())!.replace("Take ", "");
  await take.dblclick();
  await expect(page.getByText(`${sum} taken. Receipt`)).toHaveCount(1);
  await expect(debtor.getByText("Don’t let in yet")).toHaveCount(0);
  const paid = await get<{ payers: { owes_minor: number }[] }>(`/v1/desk/people/${owes!.id}?club_id=${club}`);
  expect(Math.max(...paid.payers.map((p) => p.owes_minor))).toBe(0);
  await expect(line().getByText("May come in")).toBeVisible();
  await debtor.getByRole("button", { name: "Check in" }).click();
  await expect(line().getByRole("button", { name: new RegExp(owes!.name) })).toHaveCount(0);

  // A waiver is missing. The parent is on the way.
  const young = (await refused("unsigned", 2)).find((p) => p.id !== child.person_id);
  await scan(await code(young!.id));
  await expect(personAt(young!.name).getByText("Don’t let in yet")).toBeVisible();
  await page.keyboard.press("l");
  await next.getByRole("radio").first().check();
  await next.getByRole("button", { name: "Let in" }).click();
  await expect(personAt(young!.name).getByText("Let in", { exact: true })).toBeVisible();

  // Somebody new joins, and freezes before the first month is over.
  await page.getByRole("button", { name: "New member", exact: true }).click();
  const form = page.getByRole("article", { name: "New member" });
  await form.getByLabel("First name").fill("Ottilie");
  await form.getByLabel("Last name").fill("Langmere");
  await form.getByRole("button", { name: "Add Ottilie" }).click();
  await form.getByRole("radio").first().check();
  const bill = form.getByRole("region", { name: "First bill" });
  await expect(bill).toBeVisible();
  const parts = (await bill.locator("dd").allTextContents()).map((t) => Math.round(Number(t.replace(/[^0-9.]/g, "")) * 100));
  expect(parts.slice(0, -1).reduce((a, b) => a + b, 0), "the lines add up to the sum").toBe(parts.at(-1));
  await form.getByRole("button", { name: "Start the membership" }).click();
  const fresh = personAt("Ottilie Langmere");
  await expect(fresh).toBeVisible();

  // Two things from the shelf, for cash.
  await digits("0850001000061");
  await digits("0850001000061");
  await expect(basket.getByRole("button", { name: /^Take / })).toHaveCount(1);
  await expect(page.locator(".desk-now .button.main").first()).not.toHaveCSS("background-color", await basket.getByRole("button", { name: /^Take / }).evaluate((e) => getComputedStyle(e).backgroundColor));
  await basket.getByRole("button", { name: /^Take / }).click();
  await next.getByRole("radio", { name: "Cash" }).check();
  await next.getByRole("button", { name: /^Take / }).dblclick();
  await expect(basket).toHaveCount(0);
  await expect(fresh).toBeVisible();

  // A freeze is a reason and a press, and says until when.
  await fresh.getByRole("button", { name: "Freeze" }).click();
  await next.getByRole("group", { name: "Reason" }).getByRole("radio").first().check();
  await expect(next.getByRole("button", { name: /^Freeze to / })).toBeVisible();
  await next.getByRole("button", { name: "Cancel" }).click();

  // A guest looks around.
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Add a guest" }).click();
  await next.getByLabel("Name", { exact: true }).fill("Bram Okafor");
  await next.getByLabel("Reason for an extra guest").fill("Looking around");
  await next.getByRole("button", { name: "Add guest" }).click();
  await personAt("Bram Okafor").getByRole("button", { name: "Check in" }).click();
  await expect(cameIn().getByText("Bram Okafor")).toBeVisible();

  // Ten are refused at once. Enter goes from one to the next, each once, and takes nothing from anybody.
  await page.keyboard.press("Escape");
  const ten = [...(await refused("no_membership", 10)), ...(await refused("ended", 10))].slice(0, 10);
  expect(ten).toHaveLength(10);
  // Some of them may stand in the line from before, so it is the answers that say all ten were heard.
  let heardOf = 0;
  const answered = (r: Response) => void (r.url().endsWith("/v1/desk/scan") && r.ok() && heardOf++);
  page.on("response", answered);
  for (const p of ten) await scan(await code(p.id));
  await expect.poll(() => heardOf, { timeout: 30_000 }).toBe(10);
  page.off("response", answered);
  for (const p of ten) await expect(line().getByRole("button", { name: new RegExp(p.name) }).first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(field()).toBeFocused();
  // Nobody who was passed over stays with this desk, or another one would leave them standing.
  await expect.poll(async () => (await get<{ waiting: { taken_by: string | null }[] }>(`/v1/desk/floor?club_id=${club}`)).waiting.filter((w) => w.taken_by).length).toBe(0);
  await axe();
  await pictures("desk-line-of-ten", page, large);
  const heard = changes(), seen = new Set<string>();
  const { waiting } = await get<{ waiting: unknown[] }>(`/v1/desk/floor?club_id=${club}`);
  // The desk also marks whoever stands open as its own. That names the person, and calling the next one does not.
  const called = (r: Response) => r.url().includes("/v1/desk/waiting/take") && r.ok() && !(r.request().postDataJSON() as { person_id?: string }).person_id;
  for (let n = 0; n < waiting.length; n++) {
    // Two people can have the same name, so they are told apart by who they are.
    const cards: string[] = [], read = (r: Response) => void (r.url().includes("/v1/desk/people/") && r.ok() && cards.push(r.url()));
    page.on("response", read);
    const [took] = await Promise.all([page.waitForResponse(called), page.keyboard.press("Enter")]);
    const { person } = (await took.json()) as { person: { person_id: string; name: string } };
    // The card of the person before may be read again in the same moment, so this waits for the right one.
    await expect.poll(() => cards.some((url) => url.includes(person.person_id)), { message: `the card of ${person.name} is read` }).toBe(true);
    page.off("response", read);
    expect(seen).not.toContain(person.person_id);
    await expect(personAt(person.name)).toBeVisible();
    seen.add(person.person_id);
  }
  for (const p of ten) expect(seen).toContain(p.id);
  expect(heard.made.filter((p) => !p.startsWith("/v1/desk/waiting/"))).toEqual([]);
  heard.stop();
  await page.keyboard.press("Escape");
});

test("a drawer that does not add up asks what happened", async () => {
  await page.goto("/sales?show=drawers");
  await page.getByRole("button", { name: "Count and close" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Total cash in the drawer").fill("1");
  // What should be in it is not said before the count, nor how much is missing.
  await expect(dialog).not.toContainText(/short|over|taken/i);
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(dialog.getByText("This is not what should be in the drawer.")).toBeVisible();
  await expect(dialog).not.toContainText(/short|\d\.\d\d/i);
  await pictures("drawer-count");
  await dialog.getByLabel("What happened").fill("Banked at noon");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(page.getByRole("dialog", { name: "The drawer is closed" }).getByText("Short", { exact: true })).toBeVisible();
  await pictures("drawer-counted");
  await page.getByRole("dialog").getByRole("button", { name: "Close", exact: true }).last().click();
  await expect(page.getByRole("table", { name: "Counted drawers" })).toContainText("short");
});

test("a parent signs for a child on a phone, with nobody to help", async ({ browser }) => {
  expect(child, "the demo has a child without a waiver").toBeTruthy();
  const made = await page.request.post(`/v1/people/${child.person_id}/sign-links`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID() }, data: { address: new URL(page.url()).origin, club_id: club } });
  expect(made.status(), await made.text()).toBe(201);
  const { url } = (await made.json()) as { url: string };
  const mobile = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, reducedMotion: "reduce" });
  const phone = await mobile.newPage();
  await phone.goto(url);
  await expect(phone.getByRole("heading", { level: 1 })).toBeVisible();
  expect(phone.url()).not.toContain("#");
  await axe(phone);
  const onPhone = [["light", 390, 844], ["dark", 390, 844], ["light", 1024, 768]] as const;
  await pictures("sign-first", phone, onPhone);
  await phone.getByRole("button", { name: "Sign on paper instead" }).click();
  await expect(phone.getByRole("heading", { name: "Sign on paper" })).toBeVisible();
  await phone.getByRole("button", { name: "Sign here instead" }).click();
  await phone.getByRole("button", { name: "Agree and continue" }).click();
  await expect(phone.getByLabel("Your full name")).toBeVisible();
  await axe(phone);
  await pictures("sign", phone, onPhone);
  const first = (await phone.getByRole("button", { name: /^Sign for / }).textContent())!.replace("Sign for ", "");
  const sign = phone.getByRole("button", { name: `Sign for ${first}` });
  // Left empty, it says all that is missing at once and signs nothing.
  await sign.click();
  await expect(phone.locator(".wrong")).toHaveCount(5);
  await axe(phone);
  await pictures("sign-wrong", phone, onPhone);
  await phone.getByRole("radio", { name: "Several lengths" }).check();
  await phone.getByRole("radio", { name: "Yes" }).check();
  await phone.getByLabel("Your full name").fill("Robin Tidewell");
  await phone.getByRole("button", { name: "Draw your signature too" }).click();
  const box = (await phone.getByRole("img", { name: "Draw your signature here" }).boundingBox())!;
  await phone.mouse.move(box.x + 30, box.y + 90);
  await phone.mouse.down();
  await phone.mouse.move(box.x + 120, box.y + 40, { steps: 6 });
  await phone.mouse.move(box.x + 220, box.y + 110, { steps: 6 });
  await phone.mouse.up();
  await phone.getByRole("checkbox", { name: `I am ${first}'s parent or guardian` }).check();
  await phone.getByRole("checkbox", { name: "I have read this and I agree" }).check();
  // What was put right is not called wrong any more.
  await expect(phone.locator(".wrong")).toHaveCount(0);
  await pictures("sign-filled", phone, onPhone);
  await axe(phone);
  await sign.click();
  await expect(sign).toBeHidden();
  // The same link asks for the other children too, one after the other.
  const done = phone.getByRole("heading", { name: "Signed. Thank you." }), next = phone.getByRole("button", { name: /^Sign for / });
  while (await done.or(next).first().waitFor().then(() => next.isVisible())) {
    const name = (await next.textContent())!.replace("Sign for ", ""), other = phone.getByRole("button", { name: `Sign for ${name}` });
    await expect(phone.getByLabel("Your full name")).toHaveValue("");
    await phone.getByRole("radio", { name: "Several lengths" }).check();
    await phone.getByRole("radio", { name: "Yes" }).check();
    await phone.getByLabel("Your full name").fill("Robin Tidewell");
    await phone.getByRole("checkbox", { name: `I am ${name}'s parent or guardian` }).check();
    await phone.getByRole("checkbox", { name: "I have read this and I agree" }).check();
    await other.click();
    await expect(other).toBeHidden();
  }
  await expect(done).toBeVisible();
  await pictures("signed", phone, onPhone);
  const [file] = await Promise.all([phone.waitForEvent("download"), phone.getByRole("button", { name: "Save a copy" }).first().click()]);
  expect(file.suggestedFilename()).toMatch(/\.pdf$/);
  await axe(phone);
  await mobile.close();
  await page.goto(`/members/${child.person_id}/documents`);
  await expect(page.getByRole("table", { name: "Documents" })).toContainText("Robin Tidewell");
});

/** Ada, who may do everything too, and a link that signs them in. Whoever hands out a role has just signed in. */
async function colleague(browser: Browser) {
  const email = "ada.brandt@example.com", way = link(email, "Ada Brandt"), fresh = await browser.newContext(), boss = await fresh.newPage();
  await signIn(boss);
  const all = async <T>(path: string): Promise<T> => (await boss.request.get(path)).json();
  const ada = (await all<{ id: string; email: string; version: number }[]>("/v1/staff")).find((s) => s.email === email)!;
  const role = (await all<{ roles: { id: string; name: string }[] }>("/v1/roles")).roles.find((r) => r.name === "Administrator")!;
  const given = await boss.request.patch(`/v1/staff/${ada.id}`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID(), "If-Match": `"${ada.version}"` }, data: { roles: [{ role_id: role.id }] } });
  expect(given.ok(), await given.text()).toBe(true);
  await fresh.close();
  return way;
}

test("a paper says who signed it, stops counting when somebody says so, and a hold keeps it", async ({ browser }) => {
  await colleague(browser);
  // The file with everything about a person is only for whoever signed in within the last ten minutes.
  await signIn(page);
  await page.goto(`/members/${child.person_id}/documents`);
  await page.getByRole("button", { name: /^Open / }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("Robin Tidewell")).toBeVisible();
  await expect(dialog.getByText("Fingerprint")).toBeVisible();
  await axe();
  await pictures("paper");
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Why").fill("The other parent does not agree");
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await expect(page.getByText("The last signature is no longer valid")).toBeVisible();
  await page.getByRole("button", { name: "Hold", exact: true }).click();
  await dialog.getByLabel("Why").fill("Claim about a fall in the pool");
  await dialog.getByRole("button", { name: "Hold", exact: true }).click();
  await expect(page.getByText("Records are on hold", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await dialog.getByLabel("Who asked for it, and when").fill("Asked at the desk");
  await dialog.getByRole("button", { name: "Request deletion" }).click();
  await expect(dialog.getByRole("heading", { name: "Nothing can be deleted yet" })).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(page.getByText("You asked, so another person has to approve")).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Withdraw" })).toBeVisible();
  await axe();
  await pictures("member-papers");
  const [zip] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Prepare" }).click().then(() => page.getByRole("button", { name: "Download", exact: true }).click({ timeout: 30_000 }))]);
  expect(zip.suggestedFilename()).toMatch(/\.zip$/);
});

test("a club chooses how its papers are signed and how long they are kept", async () => {
  await page.goto("/documents/rules");
  await page.getByRole("heading", { name: /^Signing at/ }).locator("xpath=ancestor::section").getByRole("button", { name: "Change" }).click();
  const dialog = page.getByRole("dialog");
  await axe();
  await pictures("signing-rules");
  await dialog.getByRole("checkbox", { name: /Guardians can sign only after/ }).check();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Only after staff record proof")).toBeVisible();
  await expect(page.getByText("Waivers", { exact: true })).toBeVisible();
});

test("a new text says who has to sign again before it is published", async () => {
  await page.goto("/documents/texts");
  await page.getByRole("link", { name: "Waiver for juniors" }).click();
  await page.getByLabel("Title").fill("Waiver for juniors and their parents");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("Draft saved.")).toBeVisible();
  await pictures("editor");
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Version 2 is in use.")).toBeVisible();
  await axe();
});

const inDays = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);

test("a text begins on a day, is called off before it, and an earlier one is taken up again", async () => {
  const body = page.getByLabel("Text", { exact: true }), was = await body.inputValue();
  await body.fill(`${was}\n\n# In the pool\n\nJuniors swim **only with an adult** beside them.`);
  const reads = page.getByRole("region", { name: "Preview" });
  await expect(reads.getByRole("strong").filter({ hasText: "only with an adult" })).toBeVisible();
  await expect(reads.getByRole("heading", { name: "In the pool" })).toBeVisible();
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  const dialog = page.getByRole("dialog");
  // A day that has come somewhere is refused, and the dialog says why.
  await dialog.getByLabel("Start date").fill(inDays(-3));
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Start date").fill(inDays(10));
  await axe();
  await pictures("text-publish");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText(/Version 2 is in use since .+ Version 3 starts on /)).toBeVisible();
  await axe();
  await pictures("text-waits");
  await page.getByRole("button", { name: "Cancel version" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel version" }).click();
  await expect(page.getByText(/^Cancelled before it started/)).toBeVisible();
  await page.getByRole("button", { name: "Read version 1" }).click();
  await expect(dialog.getByRole("heading", { name: "Waiver for juniors", exact: true })).toBeVisible();
  await axe();
  await pictures("text-earlier");
  await dialog.getByRole("button", { name: "Start a draft from this version" }).click();
  await expect(page.getByLabel("Title")).toHaveValue("Waiver for juniors");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("This draft is", { exact: false })).toBeVisible();
});

test("where a club wants it, a second person reads a text before it is published", async ({ browser }) => {
  const other = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" }), second = await other.newPage();
  const way = await colleague(browser);
  await second.goto(way);
  await expect(second.getByRole("heading", { level: 1 })).toBeVisible();
  const text = page.url();
  await page.goto("/documents/texts");
  const rule = (on: Page) => on.getByRole("heading", { name: "Before a text is published" }).locator("xpath=ancestor::section");
  await rule(page).getByRole("button", { name: "Change" }).click();
  await axe();
  await pictures("second-person");
  await page.getByRole("dialog").getByRole("button", { name: "Require a second person" }).click();
  await expect(rule(page).getByText("A second person has to approve it.")).toBeVisible();
  await page.goto(text);
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Ask for approval" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(/Note for them/).fill("Back to the shorter one");
  await axe();
  await dialog.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(page.getByText("Someone else has to approve this")).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve" })).toHaveCount(0);
  await expect(page.getByText("This draft is waiting for approval.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Ask for approval" })).toHaveCount(0);
  await pictures("text-asked");
  await second.goto(text);
  await expect(second.getByText("Grace Lin asks you to approve this")).toBeVisible();
  await axe(second);
  await pictures("text-review", second);
  await second.getByRole("button", { name: "Approve" }).click();
  await expect(second.getByText("Ada Brandt approved this text")).toBeVisible();
  await page.reload();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Version 4 is in use.")).toBeVisible();
  // Switching it off asks for somebody who signed in a moment ago, and Ada just did.
  await second.goto("/documents/texts");
  await rule(second).getByRole("button", { name: "Change" }).click();
  await second.getByRole("dialog").getByRole("button", { name: "Let one person publish" }).click();
  await expect(rule(second).getByText("Anyone who can edit texts can publish them without approval.")).toBeVisible();
  await other.close();
});

test("the words of a message are changed, seen, published and brought back", async () => {
  await page.goto("/messages/texts");
  await page.getByRole("link", { name: "Booking confirmed" }).click();
  const look = page.getByRole("region", { name: "How it looks" });
  await expect(look.locator(".mailbox strong")).toBeVisible();
  await pictures("message-editor");
  const subject = page.getByLabel("Subject");
  await subject.fill("See you at {{clas}}");
  await expect(page.locator(".mail-form .wrong")).toBeVisible();
  await subject.fill("See you at ");
  await page.getByRole("button", { name: "Insert a field" }).click();
  await page.getByRole("menuitem", { name: /^Class, / }).click();
  await expect(subject).toHaveValue("See you at {{class}}");
  await expect(look.locator(".mailbox > p strong")).toHaveText(/^See you at \w/);
  await look.getByRole("button", { name: "Phone" }).click();
  await look.getByRole("button", { name: "Dark" }).click();
  await axe();
  await look.getByRole("button", { name: "Text message" }).click();
  await expect(look.locator(".sms")).toBeVisible();
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("Draft saved.")).toBeVisible();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Your own text")).toBeVisible();
  await page.getByRole("button", { name: "Go back to Harbor's standard text" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Use it" }).click();
  await expect(page.getByText("Harbor's standard text", { exact: true })).toBeVisible();
});

test("a message begins on a day, and is called off before it", async () => {
  await page.goto("/messages/texts/welcome");
  await page.getByLabel("Subject").fill("Good to have you with us");
  await page.getByRole("button", { name: "Save draft" }).click();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Start date").fill(inDays(10));
  await axe();
  await pictures("message-publish");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText(/^Starts on /)).toBeVisible();
  await expect(page.getByLabel("Subject")).not.toHaveValue("Good to have you with us");
  await expect(page.getByText("You have changes that are not saved.")).toHaveCount(0);
  await pictures("message-waits");
  await page.getByRole("button", { name: "Cancel version" }).click();
  await dialog.getByRole("button", { name: "Cancel version" }).click();
  await expect(page.getByText(/^Cancelled, published /)).toBeVisible();
  await axe();
});

test("eight finished emails, on a phone and a computer, light and dark", async () => {
  test.setTimeout(180_000);
  const shown = await context.newPage();
  for (const kind of ["welcome", "membership_started", "price_will_change", "receipt", "payment_method_finished", "booking_made", "course_starts_soon", "guardian_asked"]) {
    for (const dark of [false, true]) {
      const answer = await page.request.post(`/v1/message-kinds/${kind}/preview`, { data: { language: "en", dark }, headers: { "x-harbor-request": "1" } });
      expect(answer.ok(), `${kind}: ${answer.status()}`).toBe(true);
      const { mail, wrongs } = await answer.json() as { mail: { html: string; text: string }; wrongs: unknown[] };
      expect(wrongs).toEqual([]);
      expect(mail.text).not.toContain("{{");
      await shown.setContent(mail.html);
      for (const width of [1440, 390]) {
        await shown.setViewportSize({ width, height: 900 });
        expect(await shown.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${kind} moves sideways at ${width}`).toBeLessThanOrEqual(0);
        await shown.screenshot({ path: `shots/mail-${kind}-${width}-${dark ? "dark" : "light"}.png`, fullPage: true });
      }
    }
  }
  await shown.close();
});

test("a link that is not whole says so without signing in", async ({ browser }) => {
  const other = await browser.newContext({ viewport: { width: 390, height: 844 } });
  const phone = await other.newPage();
  await phone.goto(`${new URL(page.url()).origin}/stop#nothing`);
  await expect(phone.getByRole("heading", { name: "This link is not complete" })).toBeVisible();
  await axe(phone);
  await other.close();
});

test("what opens beside a list reads well", async () => {
  test.setTimeout(120_000);
  const open: [name: string, path: string, press: string][] = [
    ["sale-panel", "/sales", ".row:not(.wait)"], ["stock-panel", "/stock", ".row:not(.wait)"], ["entry-panel", "/entries", ".row:not(.wait)"], ["machine-panel", "/access/machines", ".opens"], ["message-panel", "/messages", ".opens"],
    ["stock-add", "/stock", ".top .button.main"], ["sign-rule", "/documents/rules", ".top .button.main"], ["message-new", "/messages/texts", ".top .button.main"], ["plan-times", "/access", ".lines .button"],
  ];
  for (const [name, path, press] of open) {
    await page.goto(path);
    await page.locator(press).first().click();
    await expect(page.locator(".drawer, .panel, dialog[open]").first()).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    await axe();
    await pictures(name);
  }
  await page.goto(`/webhooks/${(await get<{ id: string }[]>("/v1/webhooks"))[0]!.id}`);
  await page.locator(".opens").first().click();
  await expect(page.getByRole("complementary").getByText("What was sent")).toBeVisible();
  await axe();
  await pictures("delivery");
});

test("messages about prices planned before a club began to send wait for a person", async () => {
  const write = async (method: "post" | "put", path: string, data: object, more = {}) => {
    const reply = await page.request[method](path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID(), ...more }, data });
    expect(reply.ok(), `${path}: ${await reply.text()}`).toBeTruthy();
    return (await reply.json()) as { version: number };
  };
  const day = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 10);
  const { entries } = await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&limit=100`);
  let planned = 0;
  for (const id of new Set(entries.flatMap((e) => e.person_id ?? []))) {
    if (planned === 4) break;
    const own = (await get<{ id: string; club_id: string; state: string; plan: string }[]>(`/v1/people/${id}/memberships`)).find((m) => m.club_id === club && m.state === "active");
    if (!own) continue;
    const change = { kind: "price", price_minor: 9900 + planned * 1000, price_reason: "promotion", on: day(planned ? 60 : 12), reason: "New prices" };
    const seen = await page.request.post(`/v1/memberships/${own.id}/changes/preview`, { headers: { "x-harbor-request": "1" }, data: change });
    if (!seen.ok()) continue;
    await write("post", `/v1/memberships/${own.id}/changes`, change, { "If-Match": `"${((await seen.json()) as { version: number }).version}"` });
    planned++;
  }
  expect(planned).toBeGreaterThan(1);
  const rules = `/v1/message-rules?club_id=${club}`;
  await write("put", "/v1/message-rules", { ...(await get<object>(rules)), sends_from: undefined });
  await write("put", "/v1/message-rules", { ...(await get<object>(rules)), sends_from: new Date().toISOString() });

  await page.goto("/messages");
  const box = page.getByRole("region", { name: "Coming prices at Tidewater Foundry" });
  await expect(box.getByRole("heading", { name: /^\d+ messages about coming prices wait for you$/ })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await axe();
  await pictures("old-prices");
  await box.getByRole("button", { name: "Look at them" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("table", { name: "Coming prices" })).toContainText("$99.00");
  await axe();
  await pictures("old-prices-open");
  await dialog.getByRole("button", { name: "Send them" }).click();
  await expect(page.getByText("The messages are on their way.")).toBeVisible();
  await expect(box).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("table", { name: "Messages" })).toBeVisible();
  await expect(box).toHaveCount(0);
});

test("a webhook is added, and its secret is shown once", async () => {
  await page.goto("/webhooks");
  await page.getByRole("button", { name: "Add an address" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Door screen");
  await dialog.getByLabel("Address").fill("https://10.0.0.8/hook");
  await dialog.getByRole("button", { name: "Add address" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Address").fill("https://doors.example.com/hook");
  await dialog.getByRole("button", { name: "Add address" }).click();
  await expect(page.getByRole("heading", { name: "Save this secret now" })).toBeVisible();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Door screen" })).toBeVisible();
});

const pages = ["/entries", "/entries?show=readers", "/sales", "/sales?show=ways", "/stock", "/documents", "/documents/rules", "/documents/texts", "/documents/letters", "/access", "/access/doors", "/access/machines", "/messages", "/messages/texts", "/messages/texts/booking_made", "/messages/texts/receipt", "/messages/setup", "/webhooks"];
for (const colorScheme of ["light", "dark"] as const) {
  test(`every page of the desk works for everyone on any screen, ${colorScheme}`, async () => {
    test.setTimeout(240_000);
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const path of [...pages, "/desk", `/members/${member.person_id}/visits`, `/members/${member.person_id}/documents`, `/members/${member.person_id}/messages`]) {
      await page.goto(path);
      // The picture of an email has a heading of its own.
      await expect.poll(() => page.evaluate(() => document.querySelectorAll("h1").length)).toBe(1);
      await page.waitForLoadState("networkidle");
      await expect(page.locator(".loading")).toHaveCount(0);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), { message: `${path} moves sideways at ${width}` }).toBeLessThanOrEqual(0);
        await page.screenshot({ path: `shots/at${path.split("?").join("-").replace(member.person_id, "one").replaceAll(/[/=]/g, "-")}-${width}-${colorScheme}.png`, fullPage: true });
        if (width !== 1024) await axe();
      }
    }
    await page.setViewportSize({ width: 1440, height: 900 });
  });
}
