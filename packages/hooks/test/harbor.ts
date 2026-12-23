import { type Harbor, createHarbor, memory } from "@harborforclubs/client";

const CLUB = { id: "club-1", name: "Tidewater Harbour", time_zone: "America/New_York", currency: "USD", country: "US" };
const usd = (amount_minor: number) => ({ amount_minor, currency: "USD" });
const at = (date: string, time: string) => new Date(`${date}T${time}:00-05:00`).toISOString();

const KINDS: Record<string, [group: string, coach: string, room: string]> = {
  "Yoga flow": ["Yoga", "Marcus L.", "Studio 2"], Barre: ["Dance", "Priya S.", "Studio 1"], "Row 45": ["Rowing", "Tom H.", "Rowing room"], Swim: ["Swimming", "Elena R.", "Pool"],
};

export function klass(id: string, name: string, time: string, state: string, left: number, date = "2030-01-07") {
  const [group, coach, room] = KINDS[name] ?? ["Cycling", "Ana B.", "Cycle studio"];
  return {
    id, name, group, description: null, date, starts_at: at(date, time), ends_at: new Date(Date.parse(at(date, time)) + 45 * 60_000).toISOString(),
    coach, room, places: 20, places_left: left, state, opens_at: state === "not_yet" ? at("2030-01-05", "09:00") : null,
  };
}

/** A booking of the class `c1`, as the member has it. */
export function booked(more: Record<string, unknown> = {}) {
  const { id: class_id, name, starts_at, ends_at, coach, room } = klass("c1", "Ride 45", "06:00", "open", 4);
  return { id: "b1", person_id: "ada", class_id, name, starts_at, ends_at, coach, room, club_id: "club-1", time_zone: CLUB.time_zone, state: "booked", in_line: null, free_until: "2030-01-06T00:00:00Z", late_cost: "You lose the session.", can_cancel: true, ...more };
}

/** A small Harbor that lives in the test, so a click goes all the way to a request and back. */
export function fake(options: { signedIn?: boolean; clubs?: number; children?: boolean; scopes?: string[] } = {}) {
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
    paysWith: "Visa ending 4242" as string | null,
    documents: [{ id: "d1", title: "Liability waiver", person_id: "ada" }] as Record<string, unknown>[],
    memberships: [{ id: "m1", plan: "Family", club_id: "club-1", club: CLUB.name, state: "active", starts_on: "2024-01-01", ends_on: null, freeze: null, covers: ["Ada", "Ben"], pays: true, price: usd(28900), billing_cadence: "monthly", commitment_ends_on: null, notice_days: 30 }] as Record<string, unknown>[],
    receipts: [{ id: "r1", number: "S3001", date: "2030-01-01", club_id: "club-1", what: "Family, January", total: usd(28900), state: "paid" }] as Record<string, unknown>[],
    me: { id: "ada", first_name: "Ada", last_name: "Moss", preferred_name: null, birth_date: "1980-02-03", email: "ada@example.com", phone: "+12125550142", address: null, version: 3, scopes: [] } as Record<string, unknown>,
    fail: {} as Record<string, unknown>,
    /** Refusals with a type of their own. */
    refuse: {} as Record<string, { type: string; status?: number; detail: string }>,
    /** Another system decides: bookings are only asked for, until `settle`. */
    slow: false,
    requests: [] as Record<string, unknown>[],
    asOf: undefined as string | undefined,
    offline: false,
    names: ["Ada Moss", "Ben Moss"],
    code: (n: number): Record<string, unknown> => ({ kind: "made", pass_id: `0193f1c2-7a5e-7c31-9d42-0b1e2f3a4b5${n}` }),
    goodUntil: "2030-01-10T00:00:00Z",
    seen: [] as { route: string; body: Record<string, unknown> | null }[],
  };
  const settling: Record<string, (yes: boolean) => void> = {};
  const ask = (what: string, result_id: string, then: (yes: boolean) => void) => {
    const request = { id: `q${state.requests.length + 1}`, what, state: "checking", asked_at: new Date().toISOString(), result_id };
    settling[request.id] = then;
    state.requests.push(request);
    return request;
  };
  /** The other system answers: yes, or no with a reason. */
  const settle = (id: string, no?: { reason: string; detail: string }, more: Record<string, unknown> = {}) => {
    Object.assign(state.requests.find((q) => q.id === id) ?? {}, no ? { state: "refused", ...no } : { state: "done", ...more });
    settling[id]?.(!no);
  };
  const answer = (route: string, body: Record<string, unknown> | null): [unknown, number?] => {
    const [method, path = ""] = route.split(" ");
    const no = state.refuse[route];
    if (no) return [{ status: 409, ...no }, no.status ?? 409];
    if (state.fail[route]) return [{ type: "conflict", status: 409, detail: state.fail[route] }, 409];
    switch (`${method} ${path.replace(/(memberships|bookings|requests)\/(?!quote)[^/]+/, "$1/ID")}`) {
      case "GET /v1/public/clubs": return [state.clubs];
      case "GET /v1/public/plans": return [state.plans];
      case "GET /v1/public/schedule": return [{ club_id: "club-1", time_zone: CLUB.time_zone, from: "2030-01-07", to: "2030-01-13", classes: state.classes }];
      case "GET /v1/me": return [state.me];
      case "GET /v1/me/requests": return [state.requests.filter((q) => q.state === "checking")];
      case "GET /v1/me/requests/ID": return [state.requests.find((q) => path.endsWith(String(q.id)))];
      case "PUT /v1/me/pass": {
        const people = state.names.slice(0, 1 + state.household.length).map((name, n) => ({ person_id: n ? "ben" : "ada", name, code: state.code(n) }));
        return [{ now: new Date().toISOString(), good_until: state.goodUntil, code_seconds: 30, people }];
      }
      case "GET /v1/me/household": return [state.household];
      case "GET /v1/me/bookings": return [{ bookings: state.bookings, next: null }];
      case "GET /v1/me/documents": return [state.documents];
      case "GET /v1/me/balance": return [[{ club_id: "club-1", club: CLUB.name, owes_minor: state.owes, currency: "USD", pays_with: state.paysWith, pays_with_expires_on: state.paysWith && "2031-08-31" }]];
      case "GET /v1/me/receipts": return [{ receipts: state.receipts, next: null }];
      case "GET /v1/me/memberships":
        return [state.memberships];
      case "GET /v1/me/memberships/ID/options": return [{ freeze: { first_day: "2030-01-08", least_days: 14, most_days: 90, fee: null }, cancel: { first_last_day: "2030-02-06", notice_days: 30 }, note: null }];
      case "POST /v1/me/memberships/ID/changes":
        if (state.slow) return [ask("change_membership", "m1", () => {}), 202];
      // falls through
      case "POST /v1/me/memberships/ID/changes/preview": return body?.kind === "freeze"
        ? [{ says: ["Frozen from January 8 to February 1.", "You pay nothing for these days."], from: "2030-01-08", fee: null }]
        : [{ says: ["Your last day is February 6."], from: "2030-02-06", fee: null }];
      case "POST /v1/me/memberships/quote": return [{ plan: "Family", starts_on: "2030-01-07", due_now: usd(14900), then: usd(28900), billing_cadence: "monthly", commitment_ends_on: "2031-01-07", notice_days: 30, cool_off_until: "2030-01-10" }];
      case "POST /v1/me/memberships": if (state.slow) return [ask("join", "m2", () => {}), 202];
        return [{ membership_id: "m2", state: "pending", starts_on: "2030-01-07", pay_url: "https://pay.example.com/1" }, 201];
      case "POST /v1/me/payment-pages":
        if (state.slow) return [ask("pay", "club-1", () => {}), 202];
      // falls through
      case "POST /v1/me/sign-links": return [{ url: "https://pay.example.com/2" }, 201];
      case "PATCH /v1/me": return [Object.assign(state.me, body, { version: Number(state.me.version) + 1 })];
      case "POST /v1/me/bookings": {
        const c = state.classes.find((one) => one.id === body?.class_id);
        const made = { id: `b${state.bookings.length + 1}`, person_id: body?.person_id ?? "ada", class_id: c?.id, name: c?.name, club_id: "club-1", time_zone: CLUB.time_zone, starts_at: c?.starts_at, ends_at: c?.ends_at, coach: c?.coach, room: c?.room, state: c?.state === "open" ? "booked" : "waiting", in_line: null, free_until: "2030-01-06T00:00:00Z", late_cost: "You lose the session.", can_cancel: true };
        state.bookings.push(made);
        if (!state.slow) return [made, 201];
        const wanted = made.state;
        made.state = "checking";
        return [ask("book", made.id, (yes) => yes ? void (made.state = wanted) : void state.bookings.splice(state.bookings.indexOf(made), 1)), 202];
      }
      case "DELETE /v1/me/bookings/ID": {
        if (state.slow) {
          const one = state.bookings.find((b) => path.endsWith(String(b.id)));
          return [ask("cancel_booking", String(one?.id), (yes) => yes && void state.bookings.splice(state.bookings.indexOf(one as Record<string, unknown>), 1)), 202];
        }
        const [gone] = state.bookings.splice(state.bookings.findIndex((b) => path.endsWith(String(b.id))), 1);
        return [{ ...gone, state: "cancelled" }];
      }
      default: throw new Error(`nothing answers ${route}`);
    }
  };
  const fetch = async (r: Request) => {
    if (state.offline) throw new TypeError("no network");
    const text = await r.text();
    const route = `${r.method} ${new URL(r.url).pathname}`;
    const body = text ? JSON.parse(text) : null;
    state.seen.push({ route, body });
    const [out, status = 200] = answer(route, body);
    return Response.json(out, { status, headers: state.asOf ? { "harbor-as-of": state.asOf } : {} });
  };
  const store = memory();
  if (options.signedIn) {
    const scopes = options.scopes ?? ["profile", "bookings", "membership", "documents", "billing", "entry"];
    store.setItem("harbor.hbp_x", JSON.stringify({ access: "a", refresh: "r", until: Date.now() + 1e7, scopes, visit: "v" }));
  }
  const harbor: Harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_x", redirect: "https://www.example.com/account", store, fetch: fetch as typeof globalThis.fetch, retry: { tries: 1 } });
  const pair = crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]);
  const sign = async (of: Uint8Array<ArrayBuffer>) => new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, (await pair).privateKey, of));
  Object.assign(harbor.signIn, { device: async () => ({ sign }) });
  const went: string[] = [];
  const asked = (route: string) => state.seen.filter((s) => s.route === route);
  return { state, harbor, went, asked, settle, store };
}
