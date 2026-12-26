import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { person } from "./world";

const adult = person(40), child = person(41);
const right = { id: "right-1", version: 1, holder_id: adult.id, holder: adult.name, person_id: child.id, person: child.name, rights: ["sign_for", "pay_for"], ends_on: null };
const look = async (page: Page, name: string) => {
  for (const [width, height] of [[1728, 1000], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/${name}-${width}.png` });
  }
  await page.setViewportSize({ width: 1728, height: 1000 });
};
const says = (page: Page, path: RegExp, body: (sent?: unknown) => unknown, method = "GET") =>
  page.route((url) => path.test(url.pathname), (route) => (route.request().method() === method ? route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body(route.request().postDataJSON())) }) : route.fallback()));

/** The front desk with a child whose parent nobody has confirmed. */
async function desk(page: Page, rights: () => unknown[]) {
  await world(page, { role: "front-desk", at: "club-0-3" });
  const todo = { code: "unconfirmed", text: `Nobody has confirmed that ${adult.name} can pay for and sign for ${child.name}.`, about_id: right.id, amount_minor: null, currency: null };
  const no = { allowed: false, reason: "unsigned", words: "Waiver is not signed", plan: "Family", until: null };
  const card = () => ({
    person_id: child.id, first_name: child.name.split(" ")[0], last_name: child.name.split(" ").slice(1).join(" "), goes_by: null, age: 9, home_club: null, joined_on: child.joined, photo: null,
    decision: no, todos: [{ ...todo, code: "sign", text: "Waiver is not signed.", about_id: "paper-1" }, ...(rights().length ? [todo] : [])],
    household: [{ person_id: adult.id, name: adult.name, age: 38, photo: null, allowed: true, reason: "member", inside: false }], payers: [], last_in: null, visits_this_month: 3, guests_left: 1, phone: null, loans: [], classes: [],
  });
  await says(page, /^\/v1\/access\/points$/, () => [{ id: "desk-1", club_id: "club-0-3", name: "Front desk", kind: "desk", ended_at: null }]);
  await says(page, /^\/v1\/(stock|desk\/(guests|drawers|pay-methods))$/, () => []);
  await says(page, /^\/v1\/desk\/floor$/, () => ({ waiting: [], came_in: [], in_today: 0, card_lengths: [] }));
  await says(page, /^\/v1\/desk\/entries$/, () => ({ entries: [], next: null, in_today: 0 }));
  await says(page, /^\/v1\/desk\/find$/, () => ({ people: [{ person_id: child.id, name: child.name, birth_date: null, plan: "Family", state: "active", home_club: null, photo: null, matched: null, same: false, here_today: false, ...no }], total: 1, more: false, guests: [], items: [] }));
  await says(page, /^\/v1\/desk\/people\/[^/]+$/, card);
  await says(page, /^\/v1\/desk\/people\/[^/]+\/rights$/, rights);
}

const open = async (page: Page) => {
  await page.goto("/desk");
  await page.getByRole("combobox").fill(child.name);
  await page.keyboard.press("Enter");
  await expect(page.getByText(`Nobody has confirmed that ${adult.name} may`)).toBeVisible();
};

test("the desk confirms the right of a parent with one press", async ({ page }) => {
  let waits: unknown[] = [{ ...right, can_confirm: true, emails: ["parent@example.com"], who_can: [] }];
  await desk(page, () => waits);
  let sent: unknown;
  await says(page, /^\/v1\/emails-to-confirm$/, (body) => { sent = body; waits = []; return { confirmed: 1, refused: [] }; }, "POST");
  await open(page);
  await expect(page.getByText(`This also confirms parent@example.com as the email of ${adult.name}.`)).toBeVisible();
  await look(page, "desk-confirm");
  expect(await problems(page)).toEqual([]);
  await page.getByRole("button", { name: `Confirm that ${adult.name} may` }).click();
  await expect(page.getByText(`Nobody has confirmed that ${adult.name}`)).toHaveCount(0);
  expect(sent).toEqual({ people: [{ person_id: adult.id, emails: ["parent@example.com"], rights: [{ id: "right-1", version: 1 }] }], how: expect.stringContaining("At the front desk of") });
});

test("somebody who cannot confirm it sees who can", async ({ page }) => {
  await desk(page, () => [{ ...right, can_confirm: false, emails: [], who_can: ["Grace Lin", "Nora Whitfield"] }]);
  await open(page);
  await expect(page.getByText("Ask Grace Lin or Nora Whitfield to confirm it.")).toBeVisible();
  await expect(page.getByRole("button", { name: `Confirm that ${adult.name}` })).toHaveCount(0);
  await look(page, "desk-confirm-ask");
});

test("the rights of one import are looked at and confirmed together", async ({ page }) => {
  await world(page, { role: "administrator" });
  const all = 1_240, asked: { ready: number; as_of: string; how: string }[] = [], keys = new Set<string>();
  const rows = (from: number) => Array.from({ length: 100 }, (_, i) => ({ id: `tie-${from + i}`, holder_id: person(from + i).id, holder: person(from + i).name, person_id: person(from + i + 1).id, person: person(from + i + 1).name, rights: ["sign_for", "pay_for"], ends_on: null }));
  let done = false;
  await says(page, /^\/v1\/emails-to-confirm$/, () => []);
  await says(page, /^\/v1\/rights-to-confirm$/, () => (done ? [] : [{ id: "import-1", name: "Members and families", by: "Grace Lin", finished_at: "2026-12-20T15:00:00Z" }]));
  await page.route((url) => url.pathname === "/v1/rights-to-confirm/import-1", async (route) => {
    const r = route.request(), after = new URL(r.url()).searchParams.get("after");
    if (r.method() === "GET") return route.fulfill({ json: { ready: all, as_of: "2026-12-26T22:52:00Z", email_undecided: 9, other_clubs: 2, too_young: 0, rights: rows(after ? 200 : 100) } });
    asked.push(r.postDataJSON()); keys.add(r.headers()["idempotency-key"]!);
    done = asked.length === 2;
    return route.fulfill({ json: { confirmed: done ? all - 1000 : 1000, left: done ? 0 : all - 1000 } });
  });
  await page.goto("/emails-to-confirm");
  await page.getByRole("button", { name: "Look at the rights from Members and families" }).click();
  const dialog = page.getByRole("dialog", { name: "Confirm 1,240 rights?" });
  await expect(dialog.getByText("Left out: 9 with an email that nobody has confirmed, 2 that another club has a say in.")).toBeVisible();
  await expect(dialog.getByRole("listitem")).toHaveCount(100);
  await dialog.getByRole("button", { name: /more/i }).click();
  await expect(dialog.getByRole("listitem")).toHaveCount(200);
  await look(page, "rights-of-an-import");
  expect(await problems(page)).toEqual([]);
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  await dialog.getByRole("button", { name: "Confirm 1,240" }).click();
  await expect(page.getByText("1,240 rights confirmed.")).toBeVisible();
  await expect(dialog).toHaveCount(0);
  expect(asked.map((a) => a.ready)).toEqual([1240, 240]);
  expect(keys.size).toBe(2);
});
