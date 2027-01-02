import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { desk } from "./at-desk";
import { NOW } from "./world";

const PIXEL = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64"), AT = `${NOW}T22:52:00Z`;
type Kin = { id: string; name: string; age: number; reason?: string; faceless?: boolean; in_at?: string; unsigned?: string };
const kin = (first: string, age: number, more: Partial<Kin> = {}): Kin => ({ id: first.toLowerCase(), name: `${first} Harrow`, age, ...more });
const missing = { faceless: true, reason: "photo" }, june = kin("June", 41), noah = kin("Noah", 43), emil = kin("Emil", 11), ada = kin("Ada", 8), otto = kin("Otto", 5);
/** By the card that is scanned: the person it belongs to first. */
const cards: Record<string, Kin[]> = {
  "10000001": [june, { ...noah, in_at: `${NOW}T22:40:00Z` }, emil, { ...ada, reason: "unsigned", unsigned: "Waiver" }, { ...otto, reason: "blocked" }],
  "10000002": [emil, june, ada],
  "10000003": [june, { ...emil, ...missing }, { ...ada, ...missing }, { ...otto, ...missing }],
  "10000004": [{ ...emil, ...missing }, june],
  "10000005": [{ ...june, reason: "no_membership" }, emil, ada],
  "10000006": [emil, june, noah, ada, otto],
  "10000007": [{ ...june, reason: "owes" }, { ...noah, in_at: `${NOW}T22:40:00Z` }, { ...emil, reason: "owes" }, { ...kin("Maximiliana", 13), reason: "unsigned", unsigned: "Waiver for the pool" }, ada, otto, kin("Ida", 70)],
};

async function open(page: Page) {
  const sent: { path: string; body: { person_id: string; people?: { person_id: string; photo?: string }[] } }[] = [], pictures: string[] = [];
  await desk(page, 0, ["ended"]);
  const row = (k: Kin) => ({ person_id: k.id, name: k.name, age: k.age, child: k.age < 18, born: null, photo: k.faceless ? null : 1, allowed: !k.reason, reason: k.reason ?? "ok", inside: Boolean(k.in_at), in_at: k.in_at ?? null, unsigned: k.unsigned ?? null });
  const card = ([me, ...rest]: Kin[]) => ({
    person_id: me!.id, first_name: me!.name.split(" ")[0], last_name: "Harrow", goes_by: null, age: me!.age, child: me!.age < 18, born: null, photo: me!.faceless ? null : 1, photo_declined: false, home_club: null, joined_on: "2024-03-02", phone: null,
    decision: { allowed: !me!.reason, reason: me!.reason ?? "ok", words: me!.reason ? "No membership." : "Family", plan: me!.reason === "no_membership" ? null : "Family", until: null },
    classes: [], household: rest.map(row), loans: [], payers: me!.reason === "owes" ? [{ person_id: me!.id, name: me!.name, owes_minor: 12900, overdue_minor: 12900, overdue_since: "2026-11-22", credit_minor: 0, method_id: null, method: null }] : [], member_of: [], restricted: [], todos: [], guests_left: 2, visits_this_month: 0, last_in: null,
  });
  const entry = (k: Kin) => ({ id: `visit-${k.id}`, happened_at: AT, person_id: k.id, name: k.name, photo: null, point: "Front desk", let_in: !k.reason, how: "card", reason: k.reason ?? "ok", words: "Family", overruled: false, note: null, came_with: null, offline: false, undone: false, time_zone: "America/New_York" });
  const named = (id: string) => [june, noah, emil, ada, otto].find((k) => k.id === id)!;
  await page.route("**/v1/people/*/photo*", (route) => {
    if (route.request().method() !== "PUT") return route.fulfill({ contentType: "image/png", body: PIXEL });
    pictures.push(new URL(route.request().url()).pathname.split("/")[3]!);
    return route.fulfill({ status: 204 });
  });
  await page.route("**/v1/desk/scan", (route) => {
    const family = cards[(route.request().postDataJSON() as { text: string }).text]!;
    return route.fulfill({ json: { kind: "person", again: false, words: "Family", card: card(family), guest: null, item: null, entry: entry(family[0]!) } });
  });
  await page.route("**/v1/desk/people/*", (route) => {
    const me = named(new URL(route.request().url()).pathname.split("/").at(-1)!);
    return me ? route.fulfill({ json: card([me, ...[june, emil, ada].filter((k) => k !== me)]) }) : route.fallback();
  });
  await page.route("**/v1/desk/entries**", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const path = new URL(route.request().url()).pathname, body = route.request().postDataJSON() as (typeof sent)[number]["body"];
    sent.push({ path, body });
    return route.fallback();
  });
  await page.route("**/v1/desk/entries/*/instead", (route) => { sent.push({ path: "instead", body: route.request().postDataJSON() }); return route.fulfill({ json: entry(named(route.request().postDataJSON().person_id)) }); });
  await page.route("**/v1/desk/entries/family", (route) => {
    const body = route.request().postDataJSON() as (typeof sent)[number]["body"];
    sent.push({ path: "family", body });
    return route.fulfill({ json: body.people!.map((p) => ({ person_id: p.person_id, decision: { allowed: true, reason: "ok", words: "Family", plan: "Family", until: null }, entry: entry(named(p.person_id)) })) });
  });
  await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
  return { sent, pictures };
}
const scan = async (page: Page, card: string) => { await page.keyboard.type(card); await page.keyboard.press("Enter"); };
const family = (page: Page) => page.getByRole("region", { name: "Family" }), here = (page: Page, name: string) => family(page).getByRole("checkbox", { name: `${name} is here` });

test("with six relatives every name, answer and date can be read, also after the turn of the year", async ({ page }) => {
  await open(page);
  await page.clock.setFixedTime(new Date("2027-01-01T22:52:00Z"));
  const before = ["2026-12-31T22:40:00Z", "2026-02-03T01:05:00Z", "2025-12-09T23:58:00Z"];
  await page.route("**/v1/desk/entries?person_id=*", (route) => route.fulfill({ json: { next: null, in_today: 0, entries: before.map((happened_at, n) => ({ id: `before-${n}`, happened_at, person_id: "june", name: "June Harrow", photo: null, point: "Front desk", let_in: true, how: "card", reason: "ok", words: "Family", overruled: false, note: null, offline: false, undone: false, time_zone: "America/New_York" })) } }));
  for (const [width, height] of [[1344, 960], [1024, 960]] as const) {
    await page.setViewportSize({ width, height });
    await scan(page, "10000007");
    const why = page.getByText("Payment overdue, $129.00 since Nov 22.", { exact: true }), times = page.getByRole("region", { name: "Recent check-ins" }).locator("time");
    await expect(why).toBeVisible();
    await expect(times).toHaveText([/^Dec 31, 5:40\sPM$/, /^Feb 2, 8:05\sPM$/, /^Dec 9, 2025, 6:58\sPM$/]);
    await page.screenshot({ path: `shots/family-six-${width}.png` });
    expect(await why.evaluate((e) => { const all = document.createRange(); all.selectNodeContents(e); return new Set([...all.getClientRects()].map((r) => Math.round(r.top))).size; }), `lines at ${width}`).toBe(1);
    const cut = await page.locator(".kin strong, .kin small, .desk-last time").evaluateAll((all) => all.filter((e) => {
      const words = document.createRange(), box = e.closest("button, li")!.getBoundingClientRect();
      words.selectNodeContents(e);
      const r = words.getBoundingClientRect(), next = e.matches("time") ? e.nextElementSibling!.getBoundingClientRect().left : box.right;
      return r.right > next + 1 || e.scrollWidth > e.clientWidth + 1;
    }).map((e) => e.textContent));
    expect(cut, `cut at ${width}`).toEqual([]);
    // The name stands in a line of its own, and what is known about them below it.
    expect(await family(page).locator(".kin").evaluateAll((all) => all.every((k) => { const [name, ...rest] = [...k.querySelectorAll("strong, small")].map((e) => e.getBoundingClientRect()); return rest.every((r) => r.top >= name!.bottom - 1 && Math.abs(r.left - name!.left) < 1); }))).toBe(true);
    await expect(family(page).locator(".kin")).toHaveCount(6);
  }
});

test("one card and several people: whoever is ticked is checked in, and one who cannot holds up nobody", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000001");
  await expect(family(page)).toContainText("Waiver not signed");
  // A guest at the counter can read the row, so a restriction is not named.
  await expect(family(page)).toContainText("Ask a manager");
  await expect(family(page)).not.toContainText(/restrict/i);
  for (const name of ["Ada", "Otto", "Noah"]) await expect(here(page, name)).toHaveCount(0);
  await expect(family(page)).toContainText("Checked in 5:40 PM");
  await here(page, "Emil").check();
  expect(await problems(page)).toEqual([]);
  await family(page).getByRole("button", { name: "Check in Emil" }).click();
  await expect(page.getByText("Emil is checked in.")).toBeVisible();
  expect(sent).toEqual([{ path: "family", body: expect.objectContaining({ person_id: "june", people: [{ person_id: "emil" }] }) }]);
});

test("the card of a sister ends with one visit, of the right person", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000002");
  await family(page).getByRole("button", { name: /^Ada/ }).click();
  await expect(page.getByRole("heading", { name: "Ada Harrow" })).toBeVisible();
  await expect(page.getByText("Emil’s check-in was taken back.")).toBeVisible();
  expect(sent).toEqual([{ path: "instead", body: { person_id: "ada" } }]);
  // Both are there after all.
  await page.getByRole("button", { name: "Emil is here too" }).click();
  await expect(page.getByText("Emil is checked in.")).toBeVisible();
  expect(sent[1]).toEqual({ path: "family", body: expect.objectContaining({ person_id: "ada", people: [{ person_id: "emil" }] }) });
});

test("three without a photo: the second is skipped, and each picture is of the right person", async ({ page }) => {
  const { sent, pictures } = await open(page);
  await scan(page, "10000003");
  for (const name of ["Emil", "Ada", "Otto"]) await here(page, name).check();
  await family(page).getByRole("button", { name: "Take 3 photos" }).click();
  const dialog = page.getByRole("dialog"), take = async () => {
    await dialog.locator("input[type=file]").setInputFiles({ name: "face.png", mimeType: "image/png", buffer: PIXEL });
    await expect(dialog.getByRole("button", { name: "Retake" })).toBeVisible();
    await dialog.getByRole("button", { name: "Use photo" }).click();
  };
  await expect(dialog).toContainText("Emil11 years old");
  await take();
  await expect(dialog).toContainText("Ada8 years old");
  await dialog.getByRole("button", { name: "Skip Ada" }).click();
  await expect(dialog).toContainText("Otto5 years old");
  expect(sent).toEqual([]);
  await take();
  await expect(dialog).toHaveCount(0);
  await expect.poll(() => sent.length).toBe(1);
  expect(pictures).toEqual(["emil", "otto"]);
  expect(sent[0]!.body.people).toEqual([{ person_id: "emil" }, { person_id: "ada", photo: "skipped" }, { person_id: "otto" }]);
});

test("where another system decides, a photo is asked for after its yes", async ({ page }) => {
  const { sent } = await open(page);
  let asked = false;
  await page.route("**/v1/desk/entries/family", (route) => {
    if (asked) return route.fallback();
    asked = true;
    return route.fulfill({ json: [{ person_id: "june", decision: { allowed: false, reason: "refused_there", words: "No membership there.", plan: null, until: null }, entry: null }, { person_id: "ada", decision: { allowed: false, reason: "photo", words: "Photo needed.", plan: null, until: null }, entry: null }] });
  });
  await scan(page, "10000002");
  for (const name of ["June", "Ada"]) await here(page, name).check();
  await family(page).getByRole("button", { name: "Check in 2" }).click();
  await expect(page.getByText("June was not checked in: refused in the current system.")).toBeVisible();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Ada8 years old");
  await dialog.getByRole("button", { name: "Skip Ada" }).click();
  await expect(page.getByText("Ada is checked in.")).toBeVisible();
  expect(sent.map((s) => s.body.people)).toEqual([[{ person_id: "ada", photo: "skipped" }]]);
});

test("no photo of a child who comes alone, and with a parent one press takes it", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000004");
  const answer = page.locator(".answer");
  await expect(answer).toContainText("Ask a parent for a photo next time.");
  await expect(answer.getByRole("button", { name: /^Check in without a photo/ })).toBeVisible();
  await expect(page.locator(".desk-person").getByRole("button", { name: /^Take a photo/ })).toHaveCount(0);
  await here(page, "June").check();
  await expect(answer).not.toContainText("Ask a parent");
  await expect(family(page).getByRole("button", { name: "Take a photo of Emil" })).toBeVisible();
  await family(page).getByRole("button", { name: "Skip photos for today" }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]!.body.people).toEqual([{ person_id: "emil", photo: "skipped" }, { person_id: "june" }]);
});

test("a parent who pays and is no member checks in the children", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000005");
  await expect(page.locator(".answer-said")).toContainText("Not a member");
  await expect(page.locator(".desk-person")).not.toContainText("This month");
  await expect(page.locator(".desk-person")).not.toContainText("Or ask a manager");
  await here(page, "Emil").check();
  await here(page, "Ada").check();
  await family(page).getByRole("button", { name: "Check in 2" }).click();
  await expect(page.getByText("Emil and Ada are checked in.")).toBeVisible();
  expect(sent.map((s) => s.body.people)).toEqual([[{ person_id: "emil" }, { person_id: "ada" }]]);
});

test("the family fits a phone and works by keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  await scan(page, "10000006");
  await expect(family(page).getByRole("listitem")).toHaveCount(4);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await here(page, "June").focus();
  await page.keyboard.press("Space");
  // The button stands above the bar at the bottom, however many there are.
  await expect(family(page).getByRole("button", { name: "Check in June" })).toBeInViewport({ ratio: 1 });
  const button = (await family(page).getByRole("button", { name: "Check in June" }).boundingBox())!, next = (await page.getByRole("button", { name: "Next in line" }).boundingBox())!;
  expect(button.y + button.height).toBeLessThanOrEqual(next.y);
});
