import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer, clubs, NOW, person } from "./world";

const club = clubs[3]!, sizes = [[1440, 900], [1024, 768]] as const;
const shot = async (page: Page, name: string) => {
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    await expect(page.locator(".row.wait, .loading")).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/big-${name}-${width}.png` });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
};
/** The same on a phone and in the dark. */
const everywhere = async (page: Page, name: string) => {
  await shot(page, name);
  for (const [colorScheme, width, height] of [["light", 390, 844], ["dark", 1440, 900], ["dark", 390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    await page.screenshot({ path: `shots/big-${name}-${width}-${colorScheme}.png` });
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1440, height: 900 });
};
const heads = (page: Page) => page.getByRole("columnheader");
const rows = (page: Page) => page.locator(".row:not(.wait)");

test("check-ins have a column for each fact, and are found by day, answer and reason", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.goto("/entries");
  await expect(page.locator(".how-many")).toContainText("180,000 check-ins");
  // The clubs have clocks of their own, so each time says which.
  await expect(rows(page).first()).toContainText(/\d:\d\d [AP]M (GMT|[A-Z]{2,4})/);
  await expect(heads(page)).toContainText(["Name", "When", "Answer", "Reason", "Note", "Where", "With", "Club"]);
  await shot(page, "check-ins");
  await page.getByRole("link", { name: "Not let in", exact: true }).click();
  await expect(heads(page).filter({ hasText: "Answer" })).toHaveCount(0);
  await expect(rows(page).first()).toBeVisible();
  await shot(page, "check-ins-refused");
  await page.goto(`/entries?own=1&where=${encodeURIComponent("reason:any:owes")}&where=${encodeURIComponent(`happened_at:from:${NOW}`)}`);
  await expect(rows(page).first()).toContainText("Overdue");
  await rows(page).first().click();
  await expect(page.getByRole("complementary").getByText("Overdue: $89.00", { exact: true })).toBeVisible();
  await shot(page, "check-ins-open");
  expect(await problems(page)).toEqual([]);
  // Over several days, a time of an earlier day has its day.
  await page.goto(`/entries?own=1&where=${encodeURIComponent("happened_at:from:2026-12-20")}&sort=happened_at`);
  await expect(rows(page).first()).toContainText(/Dec 2\d,\s\d+:\d\d\s[AP]M/);
});

test("sales say what kind they are, and what was given back is below zero", async ({ page }) => {
  await world(page, { role: "front-desk", at: "club-0-3" });
  await page.goto("/sales");
  await expect(heads(page)).toContainText(["Receipt", "When", "Kind", "Member", "Items", "Paid with", "By", "Amount"]);
  // A receipt has a name of digits, and one club has one clock.
  await expect(rows(page).first()).toContainText(/^\d{6}/);
  await expect(rows(page).first()).not.toContainText(/[AP]M (GMT|[A-Z]ST)/);
  // What the club took in is not for the desk.
  await expect(page.getByText("Sum of")).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Returns", exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Payments", exact: true })).toHaveCount(0);
  await shot(page, "sales");
  await page.getByRole("link", { name: "Returns", exact: true }).click();
  await expect(rows(page).first()).toContainText("-$");
  await everywhere(page, "sales-returns");
  await page.getByRole("searchbox", { name: "Search receipts" }).fill("goggles");
  await expect(rows(page).first()).toContainText("Swim goggles");
  expect(await problems(page)).toEqual([]);
});

test("the desk counts its own drawer without hearing what should be in it", async ({ page }) => {
  const drawer = (n: number, more = {}) => ({ id: `d${n}`, club_id: club.id, club: club.name, time_zone: club.time_zone, point_id: "point-1", point: "Front desk", currency: "USD", float_minor: 15_000, taken_minor: null, expected_minor: null, counted_minor: null, note: null, banked: null, banked_on: null, banked_as: null, opened_by: "Jo Ek", opened_at: `${NOW}T14:00:00Z`, closed_by: null, closed_at: null, ...more });
  const closed = { taken_minor: 21_060, expected_minor: 36_060, closed_by: "Jo Ek", closed_at: `${NOW}T22:50:00Z` };
  const before = drawer(2, { ...closed, counted_minor: 36_060, opened_at: "2026-12-21T14:00:00Z", closed_at: "2026-12-21T23:00:00Z" });
  const others = [drawer(3, { point_id: "point-2", point: "Pool desk", opened_by: "Mina Toure" }), drawer(4, { ...closed, point_id: "point-2", point: "Pool desk", counted_minor: 35_060, banked: false, note: "Two notes stuck together", opened_by: "Mina Toure", closed_by: "Ola Fenn", closed_at: "2026-12-21T22:00:00Z" })];
  const give = async (all: boolean) => {
    await page.route("**/v1/access/points?*", (r) => r.fulfill({ json: [{ id: "point-1", club_id: club.id, name: "Front desk", kind: "desk", version: 1 }, { id: "point-2", club_id: club.id, name: "Pool desk", kind: "desk", version: 1 }] }));
    await page.route("**/v1/desk/drawers?*", (r) => r.fulfill({ json: all ? [drawer(1), others[0], before, others[1]] : [drawer(1), before] }));
    await page.route("**/v1/desk/drawers/d1/count", (r) => {
      const { counted_minor, note } = r.request().postDataJSON() as { counted_minor: number; note?: string };
      return note ? r.fulfill({ json: drawer(1, { ...closed, counted_minor, note }) }) : r.fulfill({ status: 422, contentType: "application/problem+json", json: { type: "invalid", status: 422, field: "note", detail: "This is not what should be in the drawer. Count it once more. If it stays the same, write what happened." } });
    });
  };
  await world(page, { role: "front-desk", at: "club-0-3" });
  await give(false);
  await page.goto("/sales?show=drawers");
  await expect(page.getByRole("button", { name: "Count and close" })).toHaveCount(1);
  await expect(page.getByText("Mina Toure")).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Ways to pay" })).toHaveCount(0);
  await expect(page.getByRole("table", { name: "Counted drawers" })).not.toContainText("Jo Ek");
  await shot(page, "drawers-front-desk");
  await page.getByRole("button", { name: "Count and close" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Total cash in the drawer").fill("350.60");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(dialog.getByText("This is not what should be in the drawer.")).toBeVisible();
  await expect(dialog).not.toContainText(/\d\.\d\d|short/i);
  await shot(page, "drawer-differs");
  await dialog.getByLabel("What happened").fill("Gave too much change");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(dialog.getByText("Short", { exact: true })).toBeVisible();
  await shot(page, "drawer-closed");
  expect(await problems(page)).toEqual([]);
  // Whoever runs the club sees the drawers of everybody.
  await page.unrouteAll();
  await world(page, { role: "administrator", at: "club-0-3" });
  await give(true);
  await page.goto("/sales?show=drawers");
  await expect(page.getByText("Mina Toure").first()).toBeVisible();
  await expect(page.getByText("Not deposited yet")).toHaveCount(1);
  await expect(page.getByRole("link", { name: "Record a deposit" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Payments", exact: true })).toBeVisible();
  await everywhere(page, "drawers-manager");
  await page.route("**/v1/desk/drawers?*", (r) => r.fulfill({ json: r.request().url().includes("differs=true") ? [others[1], drawer(5, { ...closed, counted_minor: 36_560, club: clubs[4]!.name, note: "A member would not take the change", opened_by: "Sam Rowe", closed_at: "2026-12-20T23:10:00Z" })] : [] }));
  await page.goto("/sales?show=differs");
  await expect(page.getByRole("table", { name: "Drawers that did not add up" })).toContainText("$10.00 short");
  await everywhere(page, "drawers-differ");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByText("Pool desk", { exact: false }).locator("visible=true")).toHaveCount(1);
  await expect(page.getByText("Two notes stuck together").locator("visible=true")).toHaveCount(1);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/sales?show=differs&club=all");
});

test("stock is one list for a club or for all of them", async ({ page }) => {
  await world(page, { role: "administrator" });
  // The same item stands there once for each club, so over all of them what is missing most comes first.
  await page.goto("/stock");
  await expect(page.getByRole("link", { name: "Running low", exact: true })).toHaveAttribute("aria-current", "page");
  await expect(rows(page).first().locator(".problem")).toHaveText("0");
  await shot(page, "stock-low");
  await page.getByRole("link", { name: "All", exact: true }).click();
  await expect(page.locator(".how-many")).toContainText("4,000 items");
  await shot(page, "stock");
  // With every club in sight it first asks which one sells it.
  await page.getByRole("button", { name: "Add an item" }).click();
  await expect(page.getByRole("dialog").getByText("Choose a club")).toBeVisible();
  expect(await problems(page)).toEqual([]);
});

test("one club's stock is all it sells, by name, and the desk does not change what is sold", async ({ page }) => {
  await world(page, { role: "front-desk", at: "club-0-3" });
  await page.goto("/stock");
  await expect(page.getByRole("link", { name: "All", exact: true })).toHaveAttribute("aria-current", "page");
  await expect(rows(page).first()).toContainText("Chalk");
  await expect(page.getByRole("button", { name: "Add an item" })).toHaveCount(0);
  await shot(page, "stock-one-club");
  await rows(page).first().click();
  await expect(page.getByRole("button", { name: "Change the count" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit" })).toHaveCount(0);
});

const someone = (n: number) => person(4_000 + n * 911), at = (minutes: number) => new Date(Date.parse(`${NOW}T22:52:00Z`) - minutes * 60_000).toISOString();
const shelf = [["Water", 250], ["Recovery shake", 850], ["Towel", 300], ["Oat bar", 375], ["Racket grip", 700], ["Padlock", 1200], ["Swim cap", 900], ["Chalk", 1100]] as const;
/** The desk of one club, with so many in line for the same reason. */
async function desk(page: Page, waiting: number, reasons = ["ended"], credit = 0, role: "front-desk" | "administrator" = "front-desk", gifts = false) {
  await world(page, { role, at: "club-0-3" });
  const entry = (n: number, more = {}) => ({ id: `e${n}`, happened_at: at(3 + n * 2), person_id: someone(n).id, name: someone(n).name, photo: null, point: "Front desk", let_in: true, how: "card", reason: "ok", words: "One Club", overruled: false, note: null, offline: false, undone: false, time_zone: club.time_zone, ...more });
  const no = { let_in: false, reason: "owes", words: "Overdue: 89.00 USD." }, classes = ["Ride 45", "Mat Pilates", "Row 45", "Lane Coaching", "Barre", "Slow Yoga"];
  const kept: Record<string, unknown> = {
    "desk/floor": { waiting: Array.from({ length: waiting }, (_, n) => ({ person_id: someone(20 + n).id, name: someone(20 + n).name, photo: null, reason: reasons[n % reasons.length], words: "", since: at(1 + n), taken_by: null, mine: false, born_in: null })), came_in: Array.from({ length: 12 }, (_, n) => ({ entry_id: `e${n}`, person_id: someone(n).id, name: someone(n).name, photo: null, happened_at: at(3 + n * 2), how: "card", note: null, class: null, class_starts_local: null, times: 1, fresh: false })), in_today: 1204, card_lengths: [] },
    "access/points": [{ id: "point-1", club_id: club.id, name: "Front desk", kind: "desk", state: "ok" }],
    "desk/guests": [],
    "desk/pay-methods": [["cash", "Cash"], ["on_account", "On account"], ...(credit ? [["credit", "Account credit"]] : []), ...(gifts ? [["gift_card", "Gift card", "Code on the card"]] : [])].map(([code, name, asks]) => ({ code, name, switched_on: true, asks: asks ?? null })),
    stock: shelf.map(([name, price], n) => ({ id: `item-${n}`, club_id: club.id, name, category: null, barcodes: [], price_minor: price, currency: club.currency, tax_rate: 0, tax_included: false, counted: false, on_hand: 0, sold_lately: 20 - n, rates: [], retired: false, version: 1 })),
    schedule: { now_local: `${NOW}T17:52`, sessions: classes.map((name, n) => ({ id: `s${n}`, name, state: "published", starts_local: `${NOW}T${18 + Math.floor(n / 2)}:${n % 2 ? "30" : "00"}`, starts_at: at(-10), ends_at: at(-55), minutes: 45, capacity: 24, taken: 14 + n * 2, waiting: 0, waitlist_size: 5, staff: [{ name: "Ola Fenn" }], space: "Studio 2" })) },
  };
  await page.route((url) => url.pathname.slice(4) in kept || /^\/v1\/desk\/(entries|people\/\w+)$/.test(url.pathname), (route) => {
    const url = new URL(route.request().url()), path = url.pathname.slice(4), q = url.searchParams, p = someone(0);
    const body = path === "desk/entries" ? { next: null, in_today: 1204, entries: q.get("let_in") === "false" ? [entry(1, { ...no, person_id: null, name: null, reason: "not_read", words: "This card was not read completely. Scan it again." }), entry(2, { ...no, person_id: someone(20).id, name: someone(20).name }), entry(3, { ...no, person_id: someone(40).id, name: someone(40).name }), entry(4, { ...no, person_id: someone(1).id, name: someone(1).name })] : [entry(0), entry(700, no), entry(2200)] }
      : path.startsWith("desk/people") ? { person_id: p.id, first_name: p.name.split(" ")[0], last_name: p.name.split(" ").slice(1).join(" "), goes_by: null, age: 34, photo: null, home_club: club.name, joined_on: p.joined, phone: p.phone, decision: { allowed: true, reason: "ok", words: "One Club", plan: "One Club", until: null }, classes: [{ session_id: "s1", booking_id: "b1", name: "Mat Pilates", space: "Studio 2", starts_local: `${NOW}T18:30`, state: "booked" }], household: [{ person_id: someone(9).id, name: someone(9).name, age: 9, photo: null, allowed: true, reason: "ok", inside: true }], loans: [], payers: [{ person_id: p.id, name: p.name, owes_minor: 0, credit_minor: credit, overdue_minor: 0 }], member_of: [], todos: [], guests_left: 2, visits_this_month: 11, last_in: at(3) }
        : kept[path];
    return route.fulfill({ contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.goto("/desk");
}

test("between two people the desk names those who came in once, and who did not come in", async ({ page }) => {
  await desk(page, 12);
  await expect(page.getByRole("heading", { name: "Ready to scan" })).toBeVisible();
  const not = page.getByRole("region", { name: "Not let in" });
  // Whoever waits or came in at the left is not named a second time.
  await expect(not.getByRole("listitem")).toHaveCount(2);
  await expect(not).toContainText("Card not read");
  await expect(page.getByRole("region", { name: "Last entries" })).toHaveCount(0);
  // Twelve for one reason need no heading of their own.
  await expect(page.locator(".line-group")).toHaveCount(0);
  await shot(page, "desk-empty");
  await desk(page, 12, ["ended", "owes"]);
  await expect(page.locator(".line-group h3")).toHaveText(["Membership ended6", "Overdue6"]);
});

test("one person fits above the buttons of the desk", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await desk(page, 3);
  await page.getByRole("region", { name: "Came in" }).getByRole("button").first().click();
  await expect(page.getByRole("region", { name: "Last entries" })).toBeVisible();
  await shot(page, "desk-person");
  const [last, bar] = [(await page.locator(".desk-last").boundingBox())!, (await page.locator(".desk-more").boundingBox())!];
  expect(last.y + last.height).toBeLessThanOrEqual(bar.y);
  expect(await problems(page)).toEqual([]);
});

test("two things in the basket are taken in cash or put on the account", async ({ page }) => {
  await desk(page, 3);
  const goods = page.getByRole("complementary", { name: "Sell" }), basket = page.getByRole("region", { name: "Basket" });
  await goods.getByRole("button", { name: /^Water/ }).click();
  await goods.getByRole("button", { name: /^Recovery shake/ }).click();
  await expect(basket.getByRole("button", { name: "Take $11.00" })).toBeVisible();
  // Nobody is there whose account it could go on.
  await expect(basket.getByRole("button", { name: "On account" })).toHaveCount(0);
  await shot(page, "desk-basket-nobody");
  await desk(page, 3);
  await page.getByRole("region", { name: "Came in" }).getByRole("button").first().click();
  await goods.getByRole("button", { name: /^Water/ }).click();
  await goods.getByRole("button", { name: /^Recovery shake/ }).click();
  await expect(basket.getByRole("button", { name: "On account" })).toBeVisible();
  await shot(page, "desk-basket");
  await basket.getByRole("button", { name: "Take $11.00" }).click();
  // With one way to pay there is nothing to choose, and the change is said while it is typed.
  const take = page.getByRole("dialog");
  await expect(take.getByRole("heading", { name: "Cash" })).toBeVisible();
  await expect(take.getByRole("radio")).toHaveCount(0);
  await expect(take.getByLabel("Cash received")).toBeFocused();
  await page.keyboard.type("20");
  await expect(take.getByRole("status")).toHaveText("Change$9.00");
  await shot(page, "desk-take");
  expect(await problems(page)).toEqual([]);
});

test("the bar of the desk is one line on a phone, whatever the club is called and in longer words", async ({ page }) => {
  await desk(page, 3);
  const bar = page.locator(".desk-bar"), title = bar.getByRole("heading");
  const oneLine = async (note: string) => {
    for (const width of [390, 360]) {
      await page.setViewportSize({ width, height: 844 });
      const seen = await bar.evaluate((e) => {
        const all = [...e.querySelectorAll<HTMLElement>("h1, .button, .icon-button, .desk-works")].filter((x) => !x.closest(".desk-search") && x.offsetParent), boxes = all.map((x) => x.getBoundingClientRect()), h1 = e.querySelector("h1")!;
        return { middles: Math.max(...boxes.map((b) => b.top + b.height / 2)) - Math.min(...boxes.map((b) => b.top + b.height / 2)), tall: h1.getBoundingClientRect().height, cut: h1.scrollWidth - h1.clientWidth, over: document.documentElement.scrollWidth - innerWidth };
      });
      expect(seen.middles, `${note} at ${width}: everything stands in one line`).toBeLessThanOrEqual(1);
      expect(seen.tall, `${note} at ${width}: the title is one line`).toBeLessThanOrEqual(24);
      expect([seen.cut, seen.over], `${note} at ${width}: nothing is cut or stands out`).toEqual([0, 0]);
      await page.screenshot({ path: `shots/desk-bar-${note}-${width}.png` });
    }
  };
  await oneLine("english");
  await expect(bar.getByRole("button", { name: "New member" })).toBeVisible();
  expect(await problems(page)).toEqual([]);
  // A browser that translates the page puts longer words there.
  await bar.evaluate((e) => {
    const words: Record<string, string> = { "Front desk": "Recepción", "New member": "Nuevo miembro", Sell: "Vender", More: "Más" }, texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT);
    while (texts.nextNode()) { const t = texts.currentNode as Text; if (words[t.data]) t.data = words[t.data]!; }
  });
  await expect(title).toHaveText("Recepción");
  await oneLine("spanish");
  // A club with two desks and a long name. The desk is chosen under More.
  await page.route("**/v1/access/points?*", (r) => r.fulfill({ json: ["Front desk", "Swimming pool entrance, lower level"].map((name, n) => ({ id: `point-${n + 1}`, club_id: club.id, name, kind: "desk", state: "ok" })) }));
  await page.route("**/v1/clubs", (route) => route.fulfill({ json: (answer("GET", route.request().url(), null, "front-desk").body as { name: string }[]).map((c) => ({ ...c, name: `${c.name} at the Old Harbor Warehouse` })) }));
  await page.reload();
  await oneLine("two-desks");
  await bar.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitemradio", { name: "Swimming pool entrance, lower level" }).click();
  await bar.getByRole("button", { name: "More" }).click();
  await expect(page.getByRole("menuitemradio", { name: "Swimming pool entrance, lower level" })).toBeChecked();
  await page.screenshot({ path: "shots/desk-bar-more-360.png" });
});

test("credit pays as far as it goes, and the rest is paid another way", async ({ page }) => {
  await desk(page, 3, ["ended"], 600);
  let sent: { payments: { method: string; amount_minor: number; payer_id?: string }[] } | undefined;
  await page.route("**/v1/desk/sales", (route) => { sent = route.request().postDataJSON(); return route.fulfill({ status: 409, contentType: "application/problem+json", body: JSON.stringify({ type: "conflict", title: "Conflict", status: 409, detail: "Only 4.00 USD of this credit can be spent now. Look at the member again." }) }); });
  await page.getByRole("region", { name: "Came in" }).getByRole("button").first().click();
  await page.getByRole("complementary", { name: "Sell" }).getByRole("button", { name: /^Recovery shake/ }).click();
  await page.getByRole("region", { name: "Basket" }).getByRole("button", { name: "Take $8.50" }).click();
  const take = page.getByRole("dialog");
  await take.getByRole("radio", { name: "Account credit" }).check();
  await expect(take).toContainText("has $6.00 to spend");
  await everywhere(page, "desk-credit");
  expect(await problems(page)).toEqual([]);
  await take.getByRole("button", { name: "Add $6.00" }).click();
  // All of it is used, so it is no longer a way to pay the rest.
  await expect(take.getByRole("radio", { name: "Account credit" })).toHaveCount(0);
  await expect(take.getByRole("region", { name: "Paid so far" })).toContainText("$2.50");
  await take.getByRole("button", { name: "Take $2.50" }).click();
  await expect(take).toContainText("Only 4.00 USD of this credit can be spent now");
  expect(sent!.payments.map((p) => [p.method, p.amount_minor])).toEqual([["credit", 600], ["cash", 250]]);
  expect([sent!.payments[0]!.payer_id, sent!.payments[1]!.payer_id]).toEqual([someone(0).id, undefined]);
});

test("a gift card pays as far as it goes, and its code is not kept", async ({ page }) => {
  await desk(page, 3, ["ended"], 0, "front-desk", true);
  let left = 600, sent: { payments: { method: string; amount_minor: number; code?: string; reference?: string }[] } | undefined;
  await page.route("**/v1/desk/gift-cards/look", (route) => {
    const { code } = route.request().postDataJSON() as { code: string };
    return code === "K3MPW7RTAB2C7QKX" ? route.fulfill({ json: { ends_with: "7QKX", left_minor: left, currency: "USD" } })
      : route.fulfill({ status: 422, contentType: "application/problem+json", json: { type: "invalid", status: 422, field: "code", detail: "No gift card has this code." } });
  });
  await page.route("**/v1/desk/sales", (route) => { sent = route.request().postDataJSON(); return route.abort(); });
  await page.route("**/v1/desk/sales/ended", (route) => route.abort());
  await page.getByRole("region", { name: "Came in" }).getByRole("button").first().click();
  await page.getByRole("complementary", { name: "Sell" }).getByRole("button", { name: /^Recovery shake/ }).click();
  await page.getByRole("region", { name: "Basket" }).getByRole("button", { name: "Take $8.50" }).click();
  const take = page.getByRole("dialog"), number = take.getByLabel("Code on the card");
  await take.getByRole("radio", { name: "Gift card" }).check();
  await expect(take.getByRole("button", { name: "Take $8.50" })).toBeDisabled();
  await number.fill("K3MP W7RT AB2C 7QKY");
  await expect(take).toContainText("No gift card has this code.");
  await expect(take.getByRole("button", { name: "Take $8.50" })).toBeDisabled();
  await number.fill("k3mp w7rt ab2c 7qkx");
  await expect(take).toContainText("The card ending in 7QKX has $6.00.");
  // Only what moves the money at once is blue.
  await expect(take.getByRole("button", { name: "Add $6.00" })).toHaveClass(/main/);
  await everywhere(page, "desk-gift-card");
  expect(await problems(page)).toEqual([]);
  await take.getByRole("button", { name: "Add $6.00" }).click();
  await expect(take.getByRole("region", { name: "Paid so far" })).toContainText("Gift card, 7QKX");
  // The same card has nothing more to give.
  await take.getByRole("radio", { name: "Gift card" }).check();
  await number.fill("K3MPW7RTAB2C7QKX");
  await expect(take).toContainText("Everything on the card ending in 7QKX is in this payment already.");
  await expect(take.getByRole("button", { name: /^(Add|Take) / })).toBeDisabled();
  await everywhere(page, "desk-gift-card-parts");
  await take.getByRole("radio", { name: "Cash" }).check();
  left = 0;
  await expect(take.getByRole("button", { name: "Take $2.50" })).toHaveClass(/blue/);
  await take.getByRole("button", { name: "Take $2.50" }).click();
  await expect.poll(() => sent?.payments.map((p) => [p.method, p.amount_minor, p.code ?? null, p.reference ?? null])).toEqual([["gift_card", 600, "K3MPW7RTAB2C7QKX", null], ["cash", 250, null, null]]);
  // The answer was lost. The sale is asked about, and the code of the card is not kept for that.
  const kept = await page.evaluate(() => sessionStorage.getItem("harbor-desk-sent"));
  expect(kept).toContain("gift_card");
  expect(kept).not.toMatch(/K3MP/i);
});

test("a file is added at the desk, and whoever may change a membership does it there", async ({ page }) => {
  await desk(page, 3);
  const came = page.getByRole("region", { name: "Came in" }).getByRole("button").first(), more = page.getByRole("article").getByRole("button", { name: "More" }), item = (name: string) => page.getByRole("menuitem", { name, exact: true });
  await came.click();
  await more.click();
  // The front desk adds files. It does not end or change what somebody pays.
  await expect(item("Add a file")).toBeVisible();
  for (const name of ["Change plan", "Add free days", "End the membership"]) await expect(item(name)).toHaveCount(0);
  const chooser = page.waitForEvent("filechooser");
  await item("Add a file").click();
  await (await chooser).setFiles({ name: "letter.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.4") });
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Add letter.pdf" })).toBeVisible();
  const sent = page.waitForRequest((r) => r.method() === "POST" && r.url().includes("/attachments?"));
  await dialog.getByRole("button", { name: "Add file" }).click();
  expect((await sent).url()).toContain("name=letter.pdf");

  await desk(page, 3, ["ended"], 0, "administrator");
  // Two memberships at this club, and one elsewhere that is not changed here.
  await page.route("**/v1/people/*/memberships", (route) => {
    const [m] = answer("GET", route.request().url(), null, "administrator").body as { club_id: string; club: string }[];
    const at = (n: number, plan: string, more = {}) => ({ ...m, id: `m-${n}`, club_id: club.id, club: club.name, plan, state: "active", ...more });
    return route.fulfill({ json: [at(0, "One Club"), at(1, "Swim school"), at(2, "Tennis", { club_id: "club-0-1" }), at(3, "Off peak", { state: "ended" })] });
  });
  await came.click();
  await more.click();
  await everywhere(page, "desk-more");
  await item("Change plan").click();
  await expect(dialog.getByRole("listitem")).toHaveText([/^One Club/, /^Swim school/]);
  await everywhere(page, "desk-which");
  await dialog.getByRole("button", { name: "Choose Swim school" }).click();
  await expect(dialog.getByLabel("From Swim school to")).toBeVisible();
  await everywhere(page, "desk-plan");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(/Checked in/)).toBeVisible();
  await more.click();
  await item("End the membership").click();
  await dialog.getByRole("button", { name: "Choose One Club" }).click();
  await expect(dialog.getByRole("heading", { name: "End the membership" })).toBeVisible();
  await expect(dialog.getByLabel("Last day")).toBeVisible();
  expect(await problems(page)).toEqual([]);
});
