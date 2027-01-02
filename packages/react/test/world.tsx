import { type Harbor, createHarbor, memory } from "@harborforclubs/client";
import type { ReactNode } from "react";
import { HarborProvider, type HarborProviderProps } from "../src/index.ts";

const CLUB = { id: "club-1", name: "Tidewater Harbour", time_zone: "America/New_York", currency: "USD", country: "US" };
const usd = (amount_minor: number) => ({ amount_minor, currency: "USD" });
const at = (date: string, time: string) => new Date(`${date}T${time}:00-05:00`).toISOString();

export function klass(id: string, name: string, time: string, state: string, left: number, date = "2030-01-07") {
  return {
    id, name, group: "Cycling", description: null, date, starts_at: at(date, time), starts_local: `${date}T${time}`, ends_at: new Date(Date.parse(at(date, time)) + 45 * 60_000).toISOString(),
    coach: "Ana B.", room: "Studio 1", places: 20, places_left: left, state, opens_at: state === "not_yet" ? at("2030-01-05", "09:00") : null, opens_local: state === "not_yet" ? "2030-01-05T09:00" : null,
  };
}

/** A small Harbor that lives in the test, so a click goes all the way to a request and back. */
export function world(options: { signedIn?: boolean; clubs?: number; children?: boolean; scopes?: string[] } = {}) {
  const state = {
    clubs: Array.from({ length: options.clubs ?? 1 }, (_, n) => (n ? { ...CLUB, id: `club-${n + 1}`, name: `Tidewater ${n + 1}` } : CLUB)),
    classes: [klass("c1", "Ride 45", "06:00", "open", 4), klass("c2", "Yoga flow", "07:15", "waitlist", 0), klass("c3", "Barre", "09:30", "not_yet", 14), klass("c4", "Row 45", "18:30", "cancelled", 3), klass("c5", "Swim", "08:00", "open", 2, "2030-01-08")],
    plans: [
      { id: "p1", name: "Family", description: "Two adults and their children.", billing_cadence: "monthly", people_covered: 5, commitment_months: 12, notice_days: 30, price: usd(28900), includes: [], can_join: true },
      { id: "p2", name: "Corporate", description: null, billing_cadence: "monthly", people_covered: 1, commitment_months: null, notice_days: null, price: null, includes: [], can_join: true },
    ],
    bookings: [] as Record<string, unknown>[],
    household: options.children ? [{ id: "ben", first_name: "Ben", last_name: "Moss", birth_date: "2020-05-06" as string | null, rights: ["view", "book_for", "pay_for", "sign_for"] }] : [],
    owes: 28900,
    /** What the club's current system has not answered yet: a booking then comes back as a request. */
    slow: undefined as undefined | Record<string, unknown>,
    fail: {} as Record<string, unknown>,
    seen: [] as { route: string; body: Record<string, unknown> | null }[],
  };
  const answer = (route: string, body: Record<string, unknown> | null): [unknown, number?] => {
    const [method, path = ""] = route.split(" ");
    if (state.fail[route]) return [{ type: "conflict", status: 409, detail: state.fail[route] }, 409];
    switch (`${method} ${path.replace(/(memberships|bookings)\/(?!quote)[^/]+/, "$1/ID")}`) {
      case "GET /v1/public/clubs": return [state.clubs];
      case "GET /v1/public/plans": return [state.plans];
      case "GET /v1/public/schedule": return [{ club_id: "club-1", time_zone: CLUB.time_zone, from: "2030-01-07", to: "2030-01-13", classes: state.classes }];
      case "GET /v1/me": return [{ id: "ada", first_name: "Ada", last_name: "Moss", preferred_name: null, birth_date: "1980-02-03", email: "ada@example.com", phone: "+12125550142", address: null, version: 3, scopes: [] }];
      case "GET /v1/me/household": return [state.household];
      case "GET /v1/me/bookings": return [{ bookings: state.bookings, next: null }];
      case "GET /v1/me/documents": return [[{ id: "d1", title: "Liability waiver", person_id: "ada" }]];
      case "GET /v1/me/balance": return [[{ club_id: "club-1", club: CLUB.name, kept_elsewhere: false, owes_minor: state.owes, currency: "USD", pays_with: "Visa ending 4242", pays_with_expires_on: "2031-08-31" }]];
      case "GET /v1/me/receipts": return [{ receipts: [{ id: "r1", number: "S3001", date: "2030-01-01", club_id: "club-1", what: "Family, January", total: usd(28900), state: "paid" }], next: null }];
      case "GET /v1/me/memberships":
        return [[{ id: "m1", plan: "Family", club_id: "club-1", club: CLUB.name, state: "active", starts_on: "2024-01-01", ends_on: null, freeze: null, covers: ["Ada", "Ben"], pays: true, price: usd(28900), billing_cadence: "monthly", commitment_ends_on: null, notice_days: 30 }]];
      case "GET /v1/me/memberships/ID/options": return [{ freeze: { first_day: "2030-01-08", least_days: 14, most_days: 90, fee: null }, cancel: { first_last_day: "2030-02-06", notice_days: 30 }, note: null }];
      case "POST /v1/me/memberships/ID/changes/preview":
      case "POST /v1/me/memberships/ID/changes": return [{ says: ["Your last day is February 6."], from: "2030-02-06", fee: null }];
      case "POST /v1/me/memberships/quote": return [{ plan: "Family", starts_on: "2030-01-07", due_now: usd(14900), then: usd(28900), billing_cadence: "monthly", commitment_ends_on: "2031-01-07", notice_days: 30, cool_off_until: "2030-01-10" }];
      case "POST /v1/me/memberships": return [{ membership_id: "m2", state: "pending", starts_on: "2030-01-07", pay_url: "https://pay.example.com/1" }, 201];
      case "POST /v1/me/payment-pages":
      case "POST /v1/me/sign-links": return [{ url: "https://pay.example.com/2" }, 201];
      case "PATCH /v1/me": return [{}];
      case "POST /v1/me/bookings": {
        const c = state.classes.find((one) => one.id === body?.class_id);
        const made = { id: `b${state.bookings.length + 1}`, person_id: body?.person_id ?? "ada", class_id: c?.id, name: c?.name, club_id: "club-1", time_zone: CLUB.time_zone, starts_at: c?.starts_at, starts_local: c?.starts_local, ends_at: c?.ends_at, coach: c?.coach, room: c?.room, state: c?.state === "open" ? "booked" : "waiting", in_line: null, free_until: "2030-01-06T00:00:00Z", late_cost: "You lose the session.", can_cancel: true };
        if (state.slow) return [(state.slow = { id: "q1", url: "/v1/me/requests/q1", what: "book", state: "checking", person_id: made.person_id, class_id: made.class_id, result_id: made.id, asked_at: new Date().toISOString(), detail: "We are checking whether this went through.", booking: null }), 202];
        state.bookings.push(made);
        return [made, 201];
      }
      case "GET /v1/me/requests": return [state.slow?.state === "checking" ? [state.slow] : []];
      case "GET /v1/me/requests/q1": return [state.slow];
      case "DELETE /v1/me/bookings/ID": {
        if (state.slow) return [(state.slow = { id: "q1", url: "/v1/me/requests/q1", what: "cancel_booking", state: "checking", person_id: "ada", class_id: state.bookings.find((b) => path.endsWith(String(b.id)))?.class_id, result_id: path.split("/").pop(), asked_at: new Date().toISOString(), detail: "We are checking whether this went through.", booking: null }), 202];
        const [gone] = state.bookings.splice(state.bookings.findIndex((b) => path.endsWith(String(b.id))), 1);
        return [{ ...gone, state: "cancelled" }];
      }
      default: throw new Error(`nothing answers ${route}`);
    }
  };
  const fetch = async (r: Request) => {
    const text = await r.text();
    const route = `${r.method} ${new URL(r.url).pathname}`;
    const body = text ? JSON.parse(text) : null;
    state.seen.push({ route, body });
    const [out, status = 200] = answer(route, body);
    return Response.json(out, { status });
  };
  const store = memory();
  if (options.signedIn) {
    const scopes = options.scopes ?? ["profile", "bookings", "membership", "documents", "billing"];
    store.setItem("harbor.hbp_x", JSON.stringify({ access: "a", refresh: "r", until: Date.now() + 1e7, scopes, visit: "v" }));
  }
  const harbor: Harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_x", redirect: "https://www.example.com/account", store, fetch: fetch as typeof globalThis.fetch, retry: { tries: 1 } });
  const went: string[] = [];
  const Wrap = ({ children, ...rest }: Partial<HarborProviderProps> & { children?: ReactNode }) => (
    <HarborProvider harbor={harbor} navigate={(to) => went.push(to)} {...rest}>{children}</HarborProvider>
  );
  const asked = (route: string) => state.seen.filter((s) => s.route === route);
  return { state, harbor, went, Wrap, asked };
}
