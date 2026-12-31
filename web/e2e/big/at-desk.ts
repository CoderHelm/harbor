import type { Page } from "@playwright/test";
import { world } from "./open";
import { clubs, NOW, person, type Role } from "./world";

const club = clubs[3]!;
export const someone = (n: number) => person(4_000 + n * 911), at = (minutes: number) => new Date(Date.parse(`${NOW}T22:52:00Z`) - minutes * 60_000).toISOString();
const shelf = [["Water", 250], ["Recovery shake", 850], ["Towel", 300], ["Oat bar", 375], ["Racket grip", 700], ["Padlock", 1200], ["Swim cap", 900], ["Chalk", 1100]] as const;
/** The desk of one club, with so many in line for the same reason. */
export async function desk(page: Page, waiting: number, reasons = ["ended"], credit = 0, role: Role = "front-desk", gifts = false) {
  await world(page, { role, at: "club-0-3" });
  const entry = (n: number, more = {}) => ({ id: `e${n}`, happened_at: at(3 + n * 2), person_id: someone(n).id, name: someone(n).name, photo: null, point: "Front desk", let_in: true, how: "card", reason: "ok", words: "One Club", overruled: false, note: null, offline: false, undone: false, time_zone: club.time_zone, ...more });
  const no = { let_in: false, reason: "owes", words: "Overdue: 89.00 USD." }, classes = ["Ride 45", "Mat Pilates", "Row 45", "Lane Coaching", "Barre", "Slow Yoga"];
  const kept: Record<string, unknown> = {
    "desk/floor": { sent: [], waiting: Array.from({ length: waiting }, (_, n) => ({ person_id: someone(20 + n).id, name: someone(20 + n).name, photo: null, reason: reasons[n % reasons.length], words: "", since: at(1 + n), taken_by: null, mine: false, born_in: null })), came_in: Array.from({ length: 12 }, (_, n) => ({ entry_id: `e${n}`, person_id: someone(n).id, name: someone(n).name, photo: null, happened_at: at(3 + n * 2), how: "card", note: null, class: null, class_starts_local: null, photo_needed: false, times: 1, fresh: false })), in_today: 1204, card_lengths: [8] },
    "access/points": [{ id: "point-1", club_id: club.id, name: "Front desk", kind: "desk", state: "ok" }],
    "desk/guests": [],
    "desk/pay-methods": [["cash", "Cash"], ["on_account", "On account"], ...(credit ? [["credit", "Account credit"]] : []), ...(gifts ? [["gift_card", "Gift card", "Code on the card"]] : [])].map(([code, name, asks]) => ({ code, name, switched_on: true, asks: asks ?? null })),
    stock: shelf.map(([name, price], n) => ({ id: `item-${n}`, club_id: club.id, name, category: null, barcodes: [], price_minor: price, currency: club.currency, tax_rate: 0, tax_included: false, counted: false, on_hand: 0, sold_lately: 20 - n, rates: [], retired: false, version: 1 })),
    schedule: { now_local: `${NOW}T17:52`, sessions: classes.map((name, n) => ({ id: `s${n}`, name, state: "published", starts_local: `${NOW}T${18 + Math.floor(n / 2)}:${n % 2 ? "30" : "00"}`, starts_at: at(-10), ends_at: at(-55), minutes: 45, capacity: 24, taken: 14 + n * 2, waiting: 0, waitlist_size: 5, staff: [{ name: "Ola Fenn" }], space: "Studio 2" })) },
  };
  await page.route((url) => url.pathname.slice(4) in kept || /^\/v1\/desk\/(entries|people\/\w+)$/.test(url.pathname), (route) => {
    const url = new URL(route.request().url()), path = url.pathname.slice(4), q = url.searchParams, p = someone(0);
    const body = path === "desk/entries" ? { next: null, in_today: 1204, entries: q.get("let_in") === "false" ? [entry(1, { ...no, person_id: null, name: null, reason: "not_read", words: "The card didn't scan completely. Please scan it again, slowly." }), entry(2, { ...no, person_id: someone(20).id, name: someone(20).name }), entry(3, { ...no, person_id: someone(40).id, name: someone(40).name }), entry(4, { ...no, person_id: someone(1).id, name: someone(1).name })] : [entry(0), entry(700, no), entry(2200)] }
      : path.startsWith("desk/people") ? { person_id: p.id, first_name: p.name.split(" ")[0], last_name: p.name.split(" ").slice(1).join(" "), goes_by: null, age: 34, photo: null, home_club: club.name, joined_on: p.joined, phone: p.phone, decision: { allowed: true, reason: "ok", words: "One Club", plan: "One Club", until: null }, classes: [{ session_id: "s1", booking_id: "b1", name: "Mat Pilates", space: "Studio 2", starts_local: `${NOW}T18:30`, state: "booked" }], household: [{ person_id: someone(9).id, name: someone(9).name, age: 9, photo: null, allowed: true, reason: "ok", inside: true }], loans: [], payers: [{ person_id: p.id, name: p.name, owes_minor: 0, credit_minor: credit, overdue_minor: 0 }], member_of: [], restricted: [], todos: [], guests_left: 2, visits_this_month: 11, last_in: at(3) }
        : kept[path];
    return route.fulfill({ contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.goto("/desk");
}
