import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { desk, someone } from "./at-desk";
import { NOW } from "./world";

const who = (n: number) => someone(50 + n), needed = { reason: "photo", words: "Photo needed." };
type Case = { reason?: string; words?: string; card?: object };
const cards: Record<string, Case> = {
  "10000001": needed,
  "10000002": { card: { photo_declined: true } },
  "10000003": { reason: "owes", words: "Overdue: 129.00 USD since 2026-11-18.", card: { payers: [{ person_id: who(3).id, name: who(3).name, owes_minor: 12900, overdue_minor: 12900, overdue_since: "2026-11-18", credit_minor: 0, method_id: "m1", method: "Mastercard ending 7212" }] } },
  "10000004": { ...needed, card: { age: 9, child: true, household: [{ person_id: who(8).id, name: who(8).name, age: 38, photo: null, allowed: true, reason: "ok", inside: true }] } },
  "10000005": { ...needed, card: { age: 9, child: true } },
  "10000006": { card: { photo_declined: true, age: 9, child: true, born: "2017-03-02" } },
  "10000007": { card: { photo_declined: true, age: null, child: true } },
  "10000011": { reason: "refused_there", words: "Harbour Cloud says: Membership ended." },
  "10000010": { reason: "not_asked", words: "Harbour Cloud is asked when they check in." },
  "10000009": {},
};
/** The desk with these cards. `sent` is what was asked of Harbor to check somebody in. */
async function open(page: Page) {
  const sent: { person_id: string; let_in: boolean; photo?: string }[] = [], state = { photo: 0, yes: false };
  await desk(page, 3);
  await page.route("**/v1/people/*/photo*", (r) => {
    if (r.request().method() === "PUT") { state.photo = 1; return r.fulfill({ status: 204 }); }
    return r.fulfill({ contentType: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#8fa3ad"/></svg>' });
  });
  const answer = (text: string) => {
    const { reason = "ok", words = "One Club", card } = cards[text]!, p = who(Number(text.slice(-2))), [first, ...last] = p.name.split(" ");
    const decision = { allowed: reason === "ok", reason, words, plan: "One Club", until: null };
    const whole = { person_id: p.id, first_name: first, last_name: last.join(" "), goes_by: null, age: 34, child: false, born: null, photo: null, photo_declined: false, home_club: null, joined_on: "2024-03-02", phone: null, decision, classes: [], household: [], loans: [], payers: [], member_of: [], restricted: [], todos: [], guests_left: 2, visits_this_month: 9, last_in: null, ...card };
    const entry = { id: `scan-${text}`, happened_at: `${NOW}T22:52:00Z`, person_id: p.id, name: p.name, photo: null, point: "Front desk", let_in: decision.allowed, how: "card", reason, words, overruled: false, note: null, offline: false, undone: false, time_zone: "America/New_York" };
    return { whole, entry };
  };
  await page.route("**/v1/desk/scan", (route) => {
    const { whole, entry } = answer((route.request().postDataJSON() as { text: string }).text);
    return route.fulfill({ json: { kind: "person", again: false, words: whole.decision.words, card: whole, guest: null, item: null, entry } });
  });
  await page.route("**/v1/desk/entries", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const body = route.request().postDataJSON() as (typeof sent)[number], text = Object.keys(cards).find((t) => who(Number(t.slice(-2))).id === body.person_id)!;
    // The system that decides says yes at this moment, and then only the photo is missing.
    if (text === "10000010" && !body.photo && !state.photo) { state.yes = true; return route.fulfill({ status: 422, json: { type: "invalid", title: "Check this", status: 422, detail: "Take a photo first, or skip it for today.", field: "photo" } }); }
    sent.push(body);
    return route.fulfill({ status: 201, json: { ...answer(text).entry, id: "checked-in", let_in: true, how: "by_hand", reason: "ok", words: "One Club" } });
  });
  await page.route("**/v1/desk/people/*", (route) => {
    const id = new URL(route.request().url()).pathname.split("/").at(-1)!, text = Object.keys(cards).find((t) => who(Number(t.slice(-2))).id === id)!, { whole } = answer(text), last = sent.at(-1);
    return route.fulfill({ json: { ...whole, photo: state.photo || null, photo_declined: whole.photo_declined || last?.photo === "declined", decision: last || state.photo ? { ...whole.decision, allowed: true, reason: "ok", words: "One Club" } : state.yes ? { ...whole.decision, ...needed } : whole.decision } });
  });
  await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
  return { sent };
}
const scan = async (page: Page, text: string) => { await page.keyboard.type(text); await page.keyboard.press("Enter"); await expect(page.locator(".answer-said")).toBeVisible(); };
const said = (page: Page) => page.locator(".answer-said"), press = (page: Page, name: string | RegExp) => page.getByRole("button", { name }).first();

test("somebody without a photo is asked for one, and one press skips it", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000001");
  await expect(said(page)).toContainText("Photo needed");
  await expect(said(page)).toContainText("Take a photo to finish checking in.");
  expect(sent).toEqual([]);
  expect(await problems(page)).toEqual([]);
  await press(page, /^Skip for today/).click();
  await expect(said(page)).toContainText("Checked in");
  expect(sent.map(({ person_id, let_in, photo }) => ({ person_id, let_in, photo }))).toEqual([{ person_id: who(1).id, let_in: true, photo: "skipped" }]);
});

test("the photo that was missing checks them in without a second press", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000001");
  await page.keyboard.press("t");
  const dialog = page.getByRole("dialog");
  await dialog.locator("input[type=file]").setInputFiles({ name: "face.png", mimeType: "image/png", buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64") });
  await dialog.getByRole("button", { name: /^(Save|Use photo)/ }).click();
  await expect(said(page)).toContainText("Checked in");
  await expect(page.locator(".answer img").first()).toBeVisible();
  expect(sent).toHaveLength(1);
  expect(sent[0]!.photo).toBeUndefined();
});

test("whoever does not want a photo says so once, and staff check their ID", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000001");
  await press(page, "No photo, their choice").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("They can still come in. Check their ID at each visit instead.");
  await expect(dialog.getByRole("textbox")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Save and check in" }).click();
  await expect(said(page)).toContainText("Checked in");
  expect(sent.map((s) => s.photo)).toEqual(["declined"]);
  await page.keyboard.press("Escape");
  // At the next visit nobody asks.
  await scan(page, "10000002");
  await expect(said(page)).toContainText("Checked in");
  await expect(page.locator(".by-choice")).toContainText("Chose not to have a photo");
  await expect(page.locator(".by-choice")).toContainText("Check their ID");
  await expect(press(page, /^Skip for today/)).toHaveCount(0);
});

test("a bill comes before the photo", async ({ page }) => {
  await open(page);
  await scan(page, "10000003");
  await expect(said(page)).toContainText("Not checked in yet");
  await expect(said(page)).not.toContainText("Photo");
  await expect(press(page, /^Skip for today/)).toHaveCount(0);
});

test("where another system says no, nobody is asked for a photo and none can be skipped", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000011");
  await expect(said(page)).toContainText("Can’t check in");
  await expect(said(page)).toContainText("Membership ended");
  await expect(said(page)).not.toContainText("Photo");
  await expect(page.locator(".answer").getByRole("button", { name: /^Skip for today|want a photo|^Check in without/ })).toHaveCount(0);
  await page.keyboard.press("k");
  expect(sent).toEqual([]);
});

test("where another system is asked at the check in, the photo comes after its yes", async ({ page }) => {
  const { sent } = await open(page);
  await scan(page, "10000010");
  await expect(said(page)).toContainText("Not asked yet");
  await expect(press(page, /^Skip for today/)).toHaveCount(0);
  await page.locator(".answer").getByRole("button", { name: /^Check in/ }).click();
  await expect(said(page)).toContainText("Photo needed");
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(sent).toEqual([]);
  expect(await problems(page)).toEqual([]);
  await press(page, /^Skip for today/).click();
  await expect(said(page)).toContainText("Checked in");
  expect(sent.map((s) => s.photo)).toEqual(["skipped"]);
});

test("a parent decides for a child, and a child who comes alone is not photographed", async ({ page }) => {
  await open(page);
  await scan(page, "10000004");
  await expect(press(page, /^Take a photo/)).toBeVisible();
  await press(page, "No photo, parent’s choice").click();
  await expect(page.getByRole("dialog")).toContainText("Ask for their birth date at each visit instead.");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await scan(page, "10000005");
  await expect(said(page)).toContainText("Ask a parent for a photo next time.");
  await expect(press(page, "No photo, parent’s choice")).toHaveCount(0);
  await expect(page.locator(".answer").getByRole("button", { name: /^Take a photo|^Skip/ })).toHaveCount(0);
  await expect(press(page, /^Check in without a photo/)).toBeVisible();
  await press(page, "A parent is here").click();
  await expect(press(page, "No photo, parent’s choice")).toBeVisible();
  await page.keyboard.press("Escape");
  // The birth date to compare stands there. Without one a parent is asked.
  await scan(page, "10000006");
  await expect(page.locator(".by-choice")).toContainText(/No photo, parent’s choice.*Ask for their birth date.*2017/);
  await page.keyboard.press("Escape");
  await scan(page, "10000007");
  await expect(page.locator(".by-choice")).toContainText("Ask a parent");
});

test("whoever a scan screen asked to stop for a photo is found at the desk, checked in", async ({ page }) => {
  const { sent } = await open(page), { id, name } = who(9);
  const came = { entry_id: "came", person_id: id, name, photo: null, happened_at: `${NOW}T22:51:00Z`, how: "card", note: null, class: null, class_starts_local: null, times: 1, fresh: true };
  await page.route("**/v1/desk/floor?*", (r) => r.fulfill({ json: { waiting: [], sent: [], came_in: [{ ...came, photo_needed: true }, { ...came, entry_id: "other", person_id: who(2).id, name: who(2).name, photo_needed: false }], in_today: 2, card_lengths: [8], machines: 0, not_working: [] } }));
  const rows = page.getByRole("region", { name: "Checked in" }).getByRole("button");
  await expect(rows.first()).toContainText("Photo needed", { timeout: 15_000 });
  await expect(rows.nth(1)).not.toContainText(/photo/i);
  await rows.first().click();
  await expect(said(page)).toContainText("Checked in");
  await expect(page.getByRole("button", { name: "Take a photo" }).first()).toBeVisible();
  expect(sent).toEqual([]);
});
