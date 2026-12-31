import type { Schemas } from "../../src/api";

// More of the invented organization: what waits for approval, what was sent, and what moved on a shelf.
const by = (name: string): Schemas["ContentBy"] => ({ kind: "staff", id: `staff-${name.split(" ")[0]!.toLowerCase()}`, name });
const draft = (note: string | null, status: Schemas["ContentStatus"] = "asked"): Schemas["ContentDraft"] => ({
  answer: null, asked: { at: "2026-12-22T15:20:00Z", by: by("Petra Moss"), note }, changes: [{ field: "price", label: "Price", before: "$119.00", after: "$129.00", long: false }], outdated: false, problems: [], release: null, restored_from: null, retires: false, status, updated_at: "2026-12-22T15:20:00Z", values: {}, version: 1, writers: [by("Petra Moss")],
}) as unknown as Schemas["ContentDraft"];
const waiting: Schemas["ContentWaiting"][] = [
  ["price", "All Clubs Plus, Tidewater North Shore", "Price: $129.00, now $119.00", "The new rate from January."], ["price", "Off Peak, all clubs", "Price: $79.00, now $74.00", null], ["agreement", "Membership agreement", "Text changed", "Two sentences about freezing."],
  ["plan", "Family Early Bird", "Notice: 1 month, now 2 months", null], ["fee", "Joining fee", "Price: $49.00, now $0.00", "The offer ends."], ["price", "Junior, Saltmarsh clubs", "Price: $45.00, now $42.00", null],
].map(([kind, title, what, note], n) => ({ id: `w${n}`, kind: kind!, title: title!, summary: [what!], draft: draft(note ?? null), not_approve: n === 3 ? "You wrote it." : null }));
const releases: Schemas["ContentReleaseRow"][] = [
  { id: "r1", name: "January prices", items: 14, starts_on: "2027-01-01", published_at: null, version: 3 }, { id: "r2", name: "Summer passes", items: 6, starts_on: null, published_at: null, version: 1 },
  { id: "r3", name: "Autumn terms", items: 9, starts_on: "2026-10-01", published_at: "2026-10-01T04:00:00Z", version: 5 },
];
const coming: Schemas["ContentComing"][] = ["2026-12-28", "2027-01-01", "2027-01-01", "2027-02-01"].map((on, n) => ({ id: `c${n}`, on, title: ["Opening hours", "All Clubs Plus", "Off Peak", "Joining fee"][n]!, what: "starts", kind: n ? "price" : null, clubs: n === 1 ? ["club-0-3"] : [], release: n === 1 || n === 2 ? "January prices" : null, summary: [["Closes at 6 PM", "$129.00, now $119.00", "$79.00, now $74.00", "$0.00, now $49.00"][n]!] }));

const letters: [string, string, string, string | null][] = [
  ["Your class tomorrow", "sent", "coming", null], ["Your payment did not work", "came_back", "payment_failed", "The mailbox does not exist."], ["Welcome to Tidewater", "sent", "welcome", null], ["Your place on the waitlist", "not_sent", "waitlist", "The class was cancelled before it went out."],
  ["Your freeze ends soon", "failed", "freeze_ends", "The number cannot get text messages."], ["Your receipt", "sent", "receipt", null], ["Your class tomorrow", "unsure", "coming", "The connection ended while it was being sent."],
];
const people = ["Ada Abara", "Noel Hale", "Iris Adeyemi", "Theo Quint", "Zara Rahman", "Paul Bell", "Uma Umar"];
const messages = letters.map(([subject, state, kind, why], n): Schemas["MessageRow"] => ({ id: `l${n}`, about: null, adapter: "Email", address: `${people[n]!.split(" ")[0]!.toLowerCase()}@example.com`, body: "Hello", channel: n === 4 ? "text" : "email", created_at: `2026-12-23T1${n}:05:00Z`, due_at: `2026-12-23T1${n}:05:00Z`, kind, person: people[n]!, person_id: `p-${n}`, sent_at: state === "sent" ? `2026-12-23T1${n}:06:00Z` : null, state, subject, test: false, time_zone: "America/New_York", why }));
const moves = [["write_off", -2, "Two were broken"], ["sale", -1, null], ["delivery", 24, null], ["sale", -1, null]].map(([kind, quantity, reason], n) => ({ id: `mv${n}`, kind, quantity, reason, by: n % 2 ? "Jonas Ek" : "Petra Moss", created_at: `2026-12-${22 - n}T14:10:00Z`, other_club: null, sale_id: null }));
const weeks = ["Ride 45", "Yoga flow", "Aqua Fit", "Strength Hour", "Mat Pilates"].map((name, n) => ({ id: `w-${n}`, group_id: `g-${n}`, activity_id: `a-${n}`, club_id: "club-0-3", name, at_time: `${String(6 + n * 2).padStart(2, "0")}:30`, minutes: 45, capacity: 24, weekdays: n % 2 ? [1, 3] : [0, 2, 4], starts_on: "2026-09-07", ends_on: null, gaps: [], made_through: "2027-02-21", makes: true, publishes: n % 2 === 0, needs_coach: true, offering_id: null, part_id: null, space: "Studio 1", space_id: "space-1", staff: [{ instructor_id: `t-${n}`, name: people[n]!, role: "leads", away: false, cover_id: null, reason: null }], version: 1, weeks_ahead: 8 }));

const unsigned = { count: 2, people: people.slice(0, 2).map((name, n) => ({ person_id: `p-${n}`, name, birth_date: "1988-04-02", email: "someone@example.com", papers: [{ requirement_id: `q-${n}`, title: "House rules", why: "never", stops_entry: n === 0 }] })) };

/** The answer to a path that is not in world.ts, or nothing. */
export function also(path: string, q: URLSearchParams): unknown {
  if (path === "content/reviews") return waiting;
  if (path === "content/releases") return releases;
  if (path === "content/calendar") return coming;
  if (path === "messages") return { messages: messages.filter((m) => (!q.get("state") || m.state === q.get("state")) && (!q.get("person_id") || m.person_id === q.get("person_id"))), next: null };
  if (["message-kinds", "message-rules/waiting-prices", "documents/unsigned"].includes(path)) return path === "documents/unsigned" ? unsigned : [];
  if (/^stock\/[^/]+\/movements$/.test(path)) return moves;
  if (path === "schedule/patterns") return weeks;
}
