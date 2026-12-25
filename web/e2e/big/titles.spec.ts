import { expect, type Page, test } from "@playwright/test";
import { world } from "./open";
import { NOW, person } from "./world";

const id = "0190a000-0000-7000-8000-000000000001", at = `${NOW}T15:00:00Z`, club = { club_id: "club-0-3", club: "Tidewater Harbour" };
const who = { id, name: "Maren Quill", email: "maren.quill@tidewater.example.com", state: "active", version: 1, added_at: at, open_sessions: 1, last_seen_at: at, last_sign_in_at: at, group_roles: [], roles: [], ways: [] };
const member = Array.from({ length: 200 }, (_, n) => person(n + 100)).find((p) => p.age > 30 && p.status === "active")!;

/** The pages with a link, an address or several values under the title, with how that line starts. */
const pages: Record<string, { path: string; starts: string; says?: Record<string, unknown> }> = {
  "an import": { path: `/move/${id}`, starts: "Grace Lin, ", says: {
    [`imports/${id}`]: { id, name: "Autumn copy", state: "receiving", mapped: true, whole: true, overwrite: false, source: null, started_by: "Grace Lin", created_at: at, counts: [], charged_there: [], held_why: [], rows_done: 0, rows_total: 0, warnings: 0 },
  } },
  "who pays": { path: `/billing/share/${id}`, starts: "Maren Quill, One Club at Tidewater Harbour. ", says: {
    [`memberships/${id}/shares`]: { ...club, account_id: "acc-1", agreements: [], bills: [], cadence: "monthly", changes: [], currency: "USD", member: "Maren Quill", membership_id: id, opens_on: "2027-01-01", parts: [], payer: "Maren Quill", payer_id: id, person_id: id, plan: "One Club", price_minor: 12900 },
  } },
  "an open invoice": { path: `/invoices/${id}`, starts: "$79.00 of $129.00 is not paid, due ", says: {
    [`invoices/${id}`]: { ...club, id, account_id: "acc-1", number: "TH-2027-000412", kind: "invoice", state: "open", currency: "USD", payer: "Maren Quill", person_id: id, issued_on: NOW, due_on: NOW, net_minor: 12900, total_minor: 12900, open_minor: 7900, credited_minor: 0, bill_from: {}, bill_to: {}, lines: [], taxes: [], settlements: [], installments: [], credit_notes: [] },
  } },
  "the usual week": { path: "/weekly", starts: "1 class comes back every week at ", says: {
    "schedule/patterns": [{ id, club_id: club.club_id, activity_id: "a", group_id: "g", name: "Morning Flow", at_time: "07:00", minutes: 60, capacity: 20, weekdays: [1, 3], weeks_ahead: 6, starts_on: "2026-01-05", staff: [], gaps: [], makes: true, needs_coach: false, publishes: true, version: 1 }],
  } },
  "someone on the staff": { path: `/settings/staff/${id}`, starts: who.email, says: { [`staff/${id}`]: who, roles: { permissions: [], roles: [] }, "session/options": { links: false, ways: [] } } },
  "your account": { path: "/account", starts: who.email, says: { "session/profile": { ...who, sessions: [], add_passkey_url: null }, "session/options": { links: false, ways: [] } } },
  "a member": { path: `/members/${member.id}`, starts: "Active" },
};

/** How far the words under the title stand to the left of the title, on the line where it is most. */
const out = (page: Page) => page.locator(".top").evaluate((top) => {
  const left = (e: Element) => {
    const texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT), range = document.createRange(), found: number[] = [];
    while (texts.nextNode()) { range.selectNodeContents(texts.currentNode); found.push(...[...range.getClientRects()].filter((r) => r.width > 0).map((r) => r.left)); }
    return Math.min(...found);
  };
  return left(top.querySelector("h1")!) - left(top.querySelector("h1 + *")!);
});

for (const [name, { path, starts, says = {} }] of Object.entries(pages)) test(`the line under the title is whole on ${name}`, async ({ page }) => {
  await world(page, { role: "administrator", at: club.club_id });
  for (const [route, json] of Object.entries(says)) await page.route((url) => url.pathname === `/v1/${route}`, (r) => r.fulfill({ json }));
  await page.goto(path);
  const line = page.locator(".top h1 + *");
  await expect(line).toContainText(starts, { timeout: 30_000 });
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    expect.soft(await out(page), `left of the title at ${width}`).toBeLessThanOrEqual(0.5);
  }
});
