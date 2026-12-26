import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { person } from "./world";

const adult = person(40), child = person(41);
const right = { id: "right-1", version: 1, holder_id: adult.id, holder: adult.name, person_id: child.id, person: child.name, rights: ["sign_for", "pay_for"], ends_on: null };
const look = async (page: Page, name: string) => {
  for (const [width, height] of [[1728, 1000], [1440, 900], [390, 844]] as const) {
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

/** An import with 1,240 rights to confirm and 11 to look at one by one. The list of members has the 11 and 30 others. */
async function imported(page: Page) {
  await world(page, { role: "administrator" });
  const why = (n: number) => (n < 1_240 ? "ready" : n < 1_249 ? "email" : "club"), sent: { ready: number; how: string }[] = [], asked: unknown[] = [], gone = new Set<string>();
  const row = (n: number) => ({ id: `tie-${n}`, holder_id: person(2 * n).id, holder: person(2 * n).name, person_id: person(7 * n + 400_000).id, person: person(7 * n + 400_000).name, rights: ["sign_for", "pay_for"], ends_on: null, club: person(2 * n).club, why: why(n) });
  // How it goes on with nobody there.
  const state = { confirmed: 0, run: null as null | "running" | "done" };
  const waits = Array.from({ length: 41 }, (_, i) => i < 11 ? row(1_240 + i) : { ...row(2_000 + 3 * i), why: i === 13 ? "child" : "" }).map((r, i) => {
    const mail = `${i > 11 && i < 15 ? "family" : r.holder.toLowerCase().replace(/[^a-z]+/g, ".")}@example.com`, open = r.why !== "club" && i % 4 !== 3, right = open && i % 5 === 4 ? [] : [{ id: r.id, version: 1, person_id: r.person_id, name: r.person, rights: r.rights, ends_on: null, why: r.why || null }];
    return {
      id: r.holder_id, name: r.holder, birth_date: "1985-04-02", club: r.club, email: mail, emails: open ? [mail] : [], shared: mail.startsWith("family") ? [{ email: mail, people: 3 }] : [], may: r.rights, acts_for: [r.person, ...(i === 12 ? [person(77).name] : [])], pays_for: right.length ? [] : [r.person],
      from_a_program: i < 2, why: r.why === "club" || r.why === "child" ? r.why : null, rights: i === 12 ? [...right, { id: "tie-more", version: 2, person_id: person(77).id, name: person(77).name, rights: ["view", "book_for"], ends_on: "2027-06-30", why: null }] : right,
    };
  });
  await page.route((url) => url.pathname === "/v1/emails-to-confirm/page", (route) => {
    const q = new URL(route.request().url()).searchParams, where = q.getAll("where"), wanted = where.find((w) => w.startsWith("why:any:"))?.slice(8).split(",");
    expect(where).toContain("apart:is:yes");
    const fits = waits.filter((w) => !gone.has(w.id) && (!wanted || wanted.includes(w.why ?? "ready")) && `${w.name} ${w.email}`.toLowerCase().includes((q.get("search") ?? "").toLowerCase()));
    return route.fulfill({ json: { rows: fits, next: null, prev: null, total: { count: fits.length, exact: true }, sums: null } });
  });
  await says(page, /^\/v1\/emails-to-confirm\/marks$/, () => ({ exact: true, marks: [{ position: 0, value: "", after: null }] }));
  await page.route((url) => url.pathname === "/v1/emails-to-confirm", (route) => {
    const body = route.request().postDataJSON() as { people: { person_id: string }[] };
    asked.push(body);
    // Another email came to the last of them while the page was open.
    const refused = body.people.length > 1 ? [{ person_id: body.people.at(-1)!.person_id, detail: "They have second@example.com too by now. Look at them again." }] : [];
    for (const p of body.people) if (!refused.some((r) => r.person_id === p.person_id)) gone.add(p.person_id);
    return route.fulfill({ json: { confirmed: body.people.length - refused.length, refused } });
  });
  await says(page, /^\/v1\/rights-to-confirm$/, () => [{ id: "import-1", name: "Members and families", by: "Grace Lin", finished_at: "2026-12-20T15:00:00Z", ready: 1_240 - state.confirmed, left_out: 11, running: state.run === "running" }]);
  await page.route((url) => url.pathname === "/v1/rights-to-confirm/page", (route) => {
    const q = new URL(route.request().url()).searchParams, where = q.getAll("where"), wanted = where.find((w) => w.startsWith("why:any:"))?.slice(8).split(",");
    expect(where).toContain("import_id:any:import-1");
    const fits = Array.from({ length: 1_251 }, (_, n) => n).slice(state.confirmed).filter((n) => !wanted || wanted.includes(why(n))).map(row).filter((r) => `${r.holder} ${r.person}`.toLowerCase().includes((q.get("search") ?? "").toLowerCase()));
    const at = Number(q.get("after") ?? 0), end = at + 100;
    return route.fulfill({ json: { rows: fits.slice(at, end), next: end < fits.length ? String(end) : null, prev: null, total: { count: fits.length, exact: true }, sums: null } });
  });
  await says(page, /^\/v1\/rights-to-confirm\/marks$/, () => ({ exact: true, marks: [{ position: 0, value: "", after: null }] }));
  const run = () => state.run && { state: state.run, asked: 1_240, confirmed: state.confirmed, left: 1_240 - state.confirmed, by: "Grace Lin", started_at: "2026-12-26T22:52:00Z", finished_at: null };
  await page.route((url) => url.pathname === "/v1/rights-to-confirm/import-1", (route) => {
    const r = route.request();
    if (r.method() === "GET") return route.fulfill({ json: { name: "Members and families", ready: 1_240 - state.confirmed, as_of: "2026-12-26T22:52:00Z", confirmed: state.confirmed, email_undecided: 9, other_clubs: 2, too_young: 0, running: state.run === "running", run: run() } });
    sent.push(r.postDataJSON() as { ready: number; how: string });
    state.run = "running";
    return route.fulfill({ status: 202, json: run() });
  });
  return { sent, state, asked, waits };
}
const confirm = async (page: Page) => {
  await page.getByRole("button", { name: "Confirm 1,240" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  return dialog;
};

test("the rights of an import are looked through in a table and confirmed together", async ({ page }) => {
  const { sent, state } = await imported(page);
  await page.goto("/emails-to-confirm");
  await expect(page.getByText("1,240 to confirm, 11 to look at one by one")).toBeVisible();
  await page.getByRole("link", { name: "Members and families" }).click();
  await expect(page.locator(".how-many")).toContainText("1,240 rights");
  await expect(page.getByRole("columnheader")).toContainText(["Person", "May", "For", "Club"]);
  await expect(page.locator(".row:not(.wait)").first()).toContainText("Pay and sign");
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
  // It goes on by itself, and the page follows it.
  await expect(page.getByText("0 of 1,240 confirmed so far, begun by Grace Lin. You can close this page.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Confirm 1,240" })).toHaveCount(0);
  state.confirmed = 1_000;
  await expect(page.getByText("1,000 of 1,240 confirmed so far")).toBeVisible();
  await page.getByRole("link", { name: /^To confirm/ }).click();
  await look(page, "rights-running");
  expect(await problems(page)).toEqual([]);
  // Whoever closes the page and comes back later sees how far it is.
  await page.goto("/emails-to-confirm");
  await expect(page.getByText("Being confirmed, 240 left")).toBeVisible();
  await page.getByRole("link", { name: "Members and families" }).click();
  await expect(page.getByText("1,000 of 1,240 confirmed so far")).toBeVisible();
  Object.assign(state, { confirmed: 1_240, run: "done" });
  await expect(page.getByText("1,240 confirmed, 11 to look at one by one")).toBeVisible();
  await expect(page.locator(".how-many")).toContainText("11 rights");
  await expect(page.getByText("Everything is confirmed")).toHaveCount(0);
  await look(page, "rights-done");
  expect(sent).toEqual([{ ready: 1_240, as_of: "2026-12-26T22:52:00Z", how: "Compared with the signed forms" }]);
});

test("emails and rights are one table, with a panel for each member and ticks for those that can be confirmed", async ({ page }) => {
  const { asked, waits } = await imported(page);
  await page.setViewportSize({ width: 1728, height: 1000 });
  await page.goto("/emails-to-confirm");
  await expect(page.locator(".how-many")).toContainText("41 members");
  await expect(page.getByRole("columnheader")).toContainText(["", "Person", "Email", "May", "For", "Club", "Open"]);
  await expect(page.getByText("Another club has a say")).toHaveCount(2);
  await look(page, "rights-imports");
  await page.setViewportSize({ width: 1440, height: 900 });
  // As many whole rows as fit are in sight.
  const seen = await page.locator(".row:not(.wait)").evaluateAll((rows) => { const box = document.querySelector(".table")!.getBoundingClientRect(); return rows.filter((r) => { const b = r.getBoundingClientRect(); return b.top >= box.top + 32 && b.bottom <= box.bottom + 1; }).map((r) => r.getBoundingClientRect().height); });
  expect(seen.length).toBeGreaterThanOrEqual(20);
  expect(new Set(seen)).toEqual(new Set([36]));
  expect(await problems(page)).toEqual([]);

  // Whom another club has a say about cannot be ticked.
  const row = (n: number) => page.locator(`[data-row="${waits[n]!.id}"]`);
  await expect(row(9).getByRole("checkbox")).toBeDisabled();
  await page.getByRole("checkbox", { name: "Choose all that were read" }).click();
  await expect(page.getByText("38 chosen")).toBeVisible();
  await page.getByRole("button", { name: "Choose none" }).click();

  // The panel has what the row leaves out.
  await row(12).getByRole("link").click();
  const panel = page.getByRole("complementary", { name: waits[12]!.name });
  await expect(panel.getByText("Apr 2, 1985")).toBeVisible();
  await expect(panel.getByRole("link", { name: "3 people have this email" })).toHaveAttribute("href", /search=family%40example\.com/);
  await expect(panel.getByRole("button", { name: /^End it/ })).toHaveCount(2);
  await expect(panel.getByRole("button", { name: `Change the email of ${waits[12]!.name}` })).toBeVisible();
  await expect(panel.getByText("Acts for")).toHaveCount(0);
  await look(page, "rights-panel");
  // The import gives way to the views, and never the other way round.
  for (const width of [1440, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(page.getByRole("link", { name: "Members and families" })).toBeVisible({ visible: width === 1440 });
    expect(await page.locator(".view-line").evaluate((line) => line.scrollWidth - line.clientWidth), `a view is cut off at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/rights-panel-${width}.png` });
  }
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Rights from an import" }).click();
  await expect(page.getByRole("dialog").getByRole("link", { name: "Members and families" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.setViewportSize({ width: 1728, height: 1000 });
  expect(await problems(page)).toEqual([]);
  await row(13).getByRole("link").click();
  const other = page.getByRole("complementary", { name: waits[13]!.name });
  await expect(other.getByText("is under 18, so nobody can confirm")).toBeVisible();
  await expect(other.getByRole("button", { name: "Confirm" })).toHaveCount(0);
  await other.getByRole("button", { name: "Close" }).click();

  for (const n of [0, 12, 14]) await row(n).getByRole("checkbox").click();
  await look(page, "rights-chosen");
  await page.getByRole("region", { name: "Chosen rows" }).getByRole("button", { name: "Confirm" }).click();
  const dialog = page.getByRole("dialog"), said = dialog.getByRole("list", { name: "What you confirm" });
  await expect(said.getByRole("listitem")).toHaveCount(3);
  await expect(said).toContainText(`family@example.com is the email of ${waits[12]!.name}.`);
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  await look(page, "rights-confirm-some");
  await dialog.getByRole("button", { name: "This is right" }).click();
  await expect(page.getByText("2 people confirmed, 1 not.")).toBeVisible();
  await expect(page.getByRole("dialog", { name: "1 person was not confirmed" })).toContainText("They have second@example.com too by now.");
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).last().click();
  await expect(page.locator(".how-many")).toContainText("39 members");
  expect(asked).toEqual([{ how: "Compared with the signed forms", people: [0, 12, 14].map((n) => ({ person_id: waits[n]!.id, emails: waits[n]!.emails, rights: waits[n]!.rights.map((r) => ({ id: r.id, version: r.version })) })) }]);
});
