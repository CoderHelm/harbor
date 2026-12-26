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
  await says(page, /^\/v1\/desk\/find$/, () => ({ people: [{ person_id: child.id, name: child.name, birth_date: null, state: "active", home_club: null, photo: null, matched: null, same: false, here_today: false, ...no }], total: 1, more: false, guests: [], items: [] }));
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

/** An import with 1,240 rights to confirm and 11 to look at one by one. Those below it are the 11. */
async function imported(page: Page, post: (sent: { ready: number }) => { status: number; body: unknown }) {
  await world(page, { role: "administrator" });
  const why = (n: number) => (n < 1_240 ? "ready" : n < 1_249 ? "email" : "club"), sent: { ready: number }[] = [], keys: string[] = [];
  const row = (n: number) => ({ id: `tie-${n}`, holder_id: person(2 * n).id, holder: person(2 * n).name, person_id: person(7 * n + 400_000).id, person: person(7 * n + 400_000).name, rights: ["sign_for", "pay_for"], ends_on: null, club: person(2 * n).club, why: why(n) });
  const state = { confirmed: 0 };
  await says(page, /^\/v1\/emails-to-confirm$/, () => Array.from({ length: 11 }, (_, i) => row(1_240 + i)).map((r) => ({
    person_id: r.holder_id, name: r.holder, birth_date: "1985-04-02", emails: r.why === "email" ? [`${r.holder.split(" ")[0]!.toLowerCase()}@example.com`] : [], acts_for: [r.person], pays_for: [], from_a_program: false,
    rights: [{ id: r.id, version: 1, person_id: r.person_id, name: r.person, rights: r.rights, ends_on: null, why: r.why }],
  })));
  await says(page, /^\/v1\/rights-to-confirm$/, () => [{ id: "import-1", name: "Members and families", by: "Grace Lin", finished_at: "2026-12-20T15:00:00Z", ready: 1_240 - state.confirmed, left_out: 11 }]);
  await page.route((url) => url.pathname === "/v1/rights-to-confirm/page", (route) => {
    const q = new URL(route.request().url()).searchParams, where = q.getAll("where"), wanted = where.find((w) => w.startsWith("why:any:"))?.slice(8).split(",");
    expect(where).toContain("import_id:any:import-1");
    const fits = Array.from({ length: 1_251 }, (_, n) => n).slice(state.confirmed).filter((n) => !wanted || wanted.includes(why(n))).map(row).filter((r) => `${r.holder} ${r.person}`.toLowerCase().includes((q.get("search") ?? "").toLowerCase()));
    const at = Number(q.get("after") ?? 0), end = at + 100;
    return route.fulfill({ json: { rows: fits.slice(at, end), next: end < fits.length ? String(end) : null, prev: null, total: { count: fits.length, exact: true }, sums: null } });
  });
  await says(page, /^\/v1\/rights-to-confirm\/marks$/, () => ({ exact: true, marks: [{ position: 0, value: "", after: null }] }));
  await page.route((url) => url.pathname === "/v1/rights-to-confirm/import-1", (route) => {
    const r = route.request();
    if (r.method() === "GET") return route.fulfill({ json: { name: "Members and families", ready: 1_240 - state.confirmed, as_of: "2026-12-26T22:52:00Z", confirmed: state.confirmed, email_undecided: 9, other_clubs: 2, too_young: 0 } });
    const body = r.postDataJSON() as { ready: number };
    sent.push(body); keys.push(r.headers()["idempotency-key"]!);
    const said = post(body);
    if (said.status === 200) state.confirmed += (said.body as { confirmed: number }).confirmed;
    return route.fulfill({ status: said.status, json: said.body });
  });
  return { sent, keys };
}
const part = ({ ready }: { ready: number }) => ({ status: 200, body: { confirmed: Math.min(ready, 1000), left: Math.max(0, ready - 1000) } });
const confirm = async (page: Page) => {
  await page.getByRole("button", { name: "Confirm 1,240" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  return dialog;
};

test("the rights of an import are looked through in a table and confirmed together", async ({ page }) => {
  const { sent, keys } = await imported(page, part);
  await page.goto("/emails-to-confirm");
  await expect(page.getByText("1,240 to confirm, 11 to look at one by one")).toBeVisible();
  await expect(page.getByText("Everything is confirmed")).toHaveCount(0);
  await expect(page.getByText("Another club has a say.")).toHaveCount(2);
  await expect(page.getByText("Nobody has confirmed the email.")).toHaveCount(9);
  await look(page, "rights-imports");
  expect(await problems(page)).toEqual([]);
  await page.getByRole("link", { name: "Members and families" }).click();
  await expect(page.locator(".how-many")).toContainText("1,240 rights");
  await expect(page.getByRole("columnheader")).toContainText(["Person", "May", "For", "Club"]);
  await expect(page.locator(".row:not(.wait)").first()).toContainText("sign and pay");
  await look(page, "rights-of-an-import");
  expect(await problems(page)).toEqual([]);
  await page.getByRole("searchbox").fill(person(20).name);
  await expect(page.locator(".how-many")).not.toContainText("1,240");
  await page.getByRole("link", { name: /^One by one/ }).click();
  await expect(page.locator(".how-many")).toContainText("11 rights");
  await expect(page.locator(".row:not(.wait)").first()).toContainText("Nobody has confirmed the email");
  await look(page, "rights-one-by-one");
  const dialog = await confirm(page);
  await look(page, "rights-confirm");
  await dialog.getByRole("button", { name: "Confirm 1,240" }).click();
  await expect(page.getByText("1,240 rights confirmed.")).toBeVisible();
  await expect(page).toHaveURL(/\/emails-to-confirm$/);
  expect(sent.map((a) => a.ready)).toEqual([1240, 240]);
  expect(new Set(keys).size).toBe(2);
});

test("an import that is confirmed half way says how far it came, and goes on from there", async ({ page }) => {
  let broken = true;
  const { sent, keys } = await imported(page, (body) => (body.ready === 240 && broken ? { status: 503, body: { type: "busy", detail: "Harbor is busy right now. Try again in a moment." } } : part(body)));
  await page.goto("/emails-to-confirm/import-1");
  const dialog = await confirm(page);
  await dialog.getByRole("button", { name: "Confirm 1,240" }).click();
  await expect(dialog.getByRole("status")).toHaveText("1,000 confirmed, 240 left. Press Confirm to go on.");
  await look(page, "rights-half-way");
  expect(await problems(page)).toEqual([]);
  // The page says it too, for whoever comes later.
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("1,000 confirmed, 240 to confirm, 11 to look at one by one")).toBeVisible();
  broken = false;
  await page.getByRole("button", { name: "Confirm 240" }).click();
  await page.getByRole("dialog").getByLabel("How do you know?").fill("Compared with the signed forms");
  await page.getByRole("dialog").getByRole("button", { name: "Confirm 240" }).click();
  await expect(page.getByText("240 rights confirmed.")).toBeVisible();
  expect(sent.map((a) => a.ready)).toEqual([1240, 240, 240]);
  expect(keys.length).toBe(3);
});
