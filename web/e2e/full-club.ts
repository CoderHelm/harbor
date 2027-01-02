import type { Page } from "@playwright/test";
import type { components } from "../src/schema";

type S = components["schemas"];

/** One invented club at the size the calendar is built for. The same every time, and without a server. */
export const size = { rooms: 40, coaches: 180, classes: 900 };
export const club = "00000000-0000-4000-8000-000000000001";
/** Wednesday. The page and the invented server both show this as now. */
export const now = "2027-01-13T10:20";
const zone = "America/New_York";

const uid = (kind: number, n: number) => `${String(kind).padStart(8, "0")}-0000-4000-8000-${String(n).padStart(12, "0")}`;
function dice(seed: number) {
  let a = seed;
  return (below: number) => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return Math.floor((((t ^ (t >>> 14)) >>> 0) / 4294967296) * below);
  };
}
const shift = (day: string, days: number) => new Date(Date.parse(`${day}T00:00:00Z`) + days * 86_400_000).toISOString().slice(0, 10);
const monday = (day: string) => shift(day, -((new Date(`${day}T00:00:00Z`).getUTCDay() + 6) % 7));

/** What is taught, in which rooms, for how long and for how many. */
const kinds: [group: string, rooms: string[], classes: [string, number, number][]][] = [
  ["Cycling", ["Ride Studio 1", "Ride Studio 2", "Ride Studio 3"], [["Ride 45", 45, 32], ["Ride 30", 30, 32], ["Endurance Ride", 75, 28], ["Rhythm Ride", 50, 32]]],
  ["Strength", ["Strength Floor", "Studio A", "Studio B", "Studio C", "Turf"], [["Strong", 55, 20], ["Kettlebell Basics", 45, 16], ["Barbell Club", 60, 12], ["Core Express", 25, 24], ["Conditioning", 45, 24]]],
  ["Yoga and Pilates", ["Yoga Room 1", "Yoga Room 2", "Yoga Room 3", "Reformer Room 1", "Reformer Room 2"], [["Slow Flow", 60, 26], ["Power Vinyasa", 75, 26], ["Reformer Level 1", 50, 12], ["Reformer Level 2", 50, 12], ["Mat Pilates", 45, 24], ["Restorative", 60, 18]]],
  ["Pool", ["Pool Lane 1 and 2", "Pool Lane 3 and 4", "Pool Lane 5 and 6", "Warm Pool", "Diving Well"], [["Water Aerobics", 45, 22], ["Masters Swim", 75, 16], ["Learn to Swim, Adults", 30, 6], ["Stroke Clinic", 45, 8]]],
  ["Courts", ["Court 1", "Court 2", "Court 3", "Court 4", "Court 5", "Court 6", "Squash 1", "Squash 2"], [["Pickleball Open Play", 90, 16], ["Tennis Drills", 60, 8], ["Squash Ladder", 60, 6], ["Pickleball Beginners", 60, 12]]],
  ["Dance", ["Dance Studio 1", "Dance Studio 2"], [["Hip Hop", 55, 28], ["Barre", 50, 24], ["Ballet for Adults", 75, 20]]],
  ["Youth", ["Gymnastics Hall", "Climbing Wall", "Kids Room", "Field House North", "Field House South", "Rink"], [["Gymnastics Level 1", 60, 14], ["Gymnastics Level 2", 75, 12], ["Climbing Juniors", 60, 10], ["Learn to Skate", 45, 18], ["Soccer Skills", 60, 20]]],
  ["Recovery", ["Stretch Room", "Recovery Lounge", "Meditation Room", "Sauna Garden", "Clinic Room", "Terrace"], [["Stretch and Release", 30, 14], ["Breathwork", 45, 16], ["Mobility", 40, 16], ["Sound Bath", 60, 20]]],
];
const firsts = "Ada Bela Cato Dita Emre Fenn Gila Hugo Ines Jory Kaia Luca Mira Nils Odia Pavel Quin Rhea Soren Tala Uma Vigo Wren Xenia Yara Zane".split(" ");
const lasts = "Abara Birch Castell Dunmore Eastly Farrow Galloway Hale Ivers Jessup Kestrel Larkin Merrow Norwood Oakes Pascoe Quill Rowan Sable Thorne Underhill Varga Wexley Yarrow".split(" ");
/** Most people come before work, at noon and after it. */
const starts = [360, 375, 390, 420, 435, 450, 480, 510, 540, 555, 600, 630, 660, 720, 735, 750, 780, 840, 900, 930, 960, 990, 1005, 1020, 1035, 1050, 1080, 1095, 1110, 1140, 1170, 1200];

const roomNames = kinds.flatMap(([, rooms]) => rooms);
const spaceKind = (name: string) => (/Studio|Room|Floor|Turf/.test(name) && !/Kids|Stretch|Meditation|Clinic/.test(name) ? "studio" : /Pool|Diving/.test(name) ? "pool" : /Court|Squash/.test(name) ? "court" : /Hall|Wall|Kids|Field|Rink/.test(name) ? "hall" : "quiet");
const spaces: S["Space"][] = roomNames.map((name, n) => ({ id: uid(2, n), club_id: club, name, kind: spaceKind(name), holds: 40, state: "open", version: 1, spots: [], cells: [], touches: [], setup_minutes: 0, clearing_minutes: 0 }));
const groups: S["Group"][] = kinds.map(([name], n) => ({ id: uid(3, n), name, version: 1 }));
const activities = kinds.flatMap(([, , classes], g) => classes.map(([name, minutes, capacity]) => ({ name, minutes, capacity, group_id: uid(3, g) }))).map((a, n): S["Activity"] => ({
  ...a, id: uid(4, n), club_id: null, clubs: [], kind: "class", picks_spot: false, qualification_id: uid(12, Number(a.group_id.slice(-3))), qualification_level: 0, rule_id: uid(5, 0), state: "offered", turnover_minutes: 5, waitlist_size: 10, version: 1,
}));
/** Each coach teaches one kind of class. */
const each = Math.floor(size.coaches / kinds.length), teaches = (n: number) => Math.min(kinds.length - 1, Math.floor(n / each));
/** Early or late, five days a week, and longer where a class of the week asks for it. */
const hoursOf = (n: number): S["Hours"][] => [1, 2, 3, 4, 5, 6, 7].filter((d) => (d + n) % 7 > 1).map((weekday) => ({ club_id: club, weekday, from: n % 2 ? "06:00" : "12:00", to: n % 2 ? "15:00" : "21:00" }));
const coaches: S["Instructor"][] = Array.from({ length: size.coaches }, (_, n) => ({
  id: uid(6, n), name: `${firsts[(n * 7) % firsts.length]} ${lasts[(n * 5 + Math.floor(n / 24)) % lasts.length]}`, club_ids: [club], has_photo: false, hours: hoursOf(n), next_week: 5,
  qualifications: [teaches(n), ...(n % 3 ? [] : [(teaches(n) + 1) % kinds.length])].map((g) => ({ id: uid(13, n * 10 + g), qualification_id: uid(12, g), name: kinds[g]![0], level: 1 })), state: "active", staff_user_id: n % 17 === 9 ? null : uid(7, n), version: 1,
}));

const weeks = new Map<string, S["ClassSession"][]>();
function week(from: string) {
  const known = weeks.get(from);
  if (known) return known;
  const roll = dice(Date.parse(from) / 86_400_000), out: S["ClassSession"][] = [], rooms = new Map<string, [number, number][]>(), people = new Map<string, [number, number][]>();
  const free = (used: Map<string, [number, number][]>, key: string, a: number, b: number) => !(used.get(key) ?? []).some(([x, y]) => x < b && y > a);
  const use = (used: Map<string, [number, number][]>, key: string, a: number, b: number) => used.set(key, [...(used.get(key) ?? []), [a, b]]);
  const seen = Date.parse(from) / 60_000;
  for (let tries = 0; out.length < size.classes && tries < 60_000; tries++) {
    const g = roll(kinds.length), [, own] = kinds[g]!, taught = activities.filter((a) => a.group_id === uid(3, g)), a = taught[roll(taught.length)]!;
    const room = roomNames.indexOf(own[roll(own.length)]!), d = roll(7), at = starts[roll(starts.length)]!, a0 = d * 1440 + at, a1 = a0 + a.minutes;
    const coach = g * each + roll(each);
    if (!coaches[coach]!.hours.some((h) => h.weekday === d + 1 && Number(h.from.slice(0, 2)) * 60 <= at && Number(h.to.slice(0, 2)) * 60 >= at + a.minutes)) continue;
    if (!free(rooms, String(room), a0, a1 + 5) || !free(people, String(coach), a0, a1)) continue;
    use(rooms, String(room), a0, a1 + 5);
    use(people, String(coach), a0, a1);
    const day = shift(from, d), local = `${day}T${String(Math.floor(at / 60)).padStart(2, "0")}:${String(at % 60).padStart(2, "0")}`;
    const busy = roll(100), taken = busy < 22 ? a.capacity : Math.round((a.capacity * (15 + roll(80))) / 100), what = roll(100);
    const state = what < 2 ? "cancelled" : local > now && what < 9 ? "planned" : "published", nobody = state !== "cancelled" && roll(100) < 2;
    const n = out.length + (seen / 10_080) * 1000;
    out.push({
      id: uid(7, n), club_id: club, activity_id: a.id, group_id: a.group_id, kind: "class", name: a.name, needs_coach: true, minutes: a.minutes, setup_minutes: 0, turnover_minutes: 5, capacity: a.capacity,
      space_id: uid(2, room), space: roomNames[room]!, on_date: day, starts_local: local, starts_at: `${local}:00-05:00`, ends_at: new Date(Date.parse(`${local}:00-05:00`) + a.minutes * 60_000).toISOString(),
      staff: nobody ? [] : [{ instructor_id: uid(6, coach), name: coaches[coach]!.name, role: "lead", away: false, cover_id: state === "published" && local > now && roll(100) < 4 ? uid(8, n) : null }],
      state, taken: state === "planned" ? 0 : Math.min(taken, a.capacity), waiting: busy < 9 && state === "published" ? 1 + roll(9) : 0, waitlist_size: 10, pattern_id: uid(9, n % 1000), version: 1, uncovered: nobody,
    });
  }
  out.sort((a, b) => a.starts_local.localeCompare(b.starts_local));
  weeks.set(from, out);
  return out;
}

export function timetable(from: string, to: string): S["Timetable"] {
  const sessions: S["ClassSession"][] = [];
  for (let w = monday(from); w <= to; w = shift(w, 7)) sessions.push(...week(w).filter((s) => s.on_date >= from && s.on_date <= to));
  return {
    club_id: club, time_zone: zone, now_local: now, sessions, planned: 63, open_covers: 11, clocks_waiting: clocks.waiting, open_rentals: 0, uncovered: sessions.filter((s) => s.uncovered && s.state !== "cancelled" && s.starts_local > now).length,
    holds: from <= "2027-01-13" && to >= "2027-01-13" ? [{ id: uid(10, 1), kind: "upkeep", kind_name: "Upkeep", minutes: 180, setup_minutes: 0, turnover_minutes: 0, space: "Turf", space_id: uid(2, roomNames.indexOf("Turf")), starts_local: "2027-01-13T12:00", title: "New floor" }] : [],
    // Some are away for the day, and some teach at another club, always on days without a class here.
    busy: Array.from({ length: Math.round((Date.parse(to) - Date.parse(from)) / 86_400_000) + 1 }, (_, n) => shift(from, n)).flatMap((day) => {
      const here = new Set(sessions.filter((s) => s.on_date === day).flatMap((s) => s.staff.map((x) => x.instructor_id)));
      return coaches.flatMap((c, n): S["Busy"][] => here.has(c.id) ? [] : n % 17 === 3 ? [{ instructor_id: c.id, starts_local: `${day}T00:00`, minutes: 1440, club: null }] : n % 19 === 5 ? [{ instructor_id: c.id, starts_local: `${day}T15:00`, minutes: 180, club: "Tidewater Point" }] : []);
    }),
  };
}

/** The other clubs have a part of the same classes. */
function of(id: string, from: string, to: string): S["Timetable"] {
  const t = timetable(from, to), n = Number(id.slice(-12)) % 5;
  return id === club ? t : { ...t, club_id: id, holds: [], sessions: t.sessions.filter((_, k) => k % 5 >= n) };
}

const detail = { roster: Array.from({ length: 9 }, (_, n) => ({ id: uid(15, n), person_id: uid(16, n), first_name: firsts[n * 2]!, last_name: lasts[n * 2 + 1]!, state: "booked", version: 1 })), waitlist: [], spots: [], picks_spot: false, club: "Tidewater Harbour", free_until: `${now}:00-05:00`, waitlist_until: `${now}:00-05:00` };
/** How many classes still show another hour after a time zone changed. */
export const clocks = { waiting: 0 };
export const session = {
  id: uid(11, 1), name: "Grace Lin", email: "grace@example.com", kind: "staff", coach: false, emergency: false, notices: [], passkeys_waiting: [], passkeys_waiting_count: 0, proves_by: ["sign_in"], waiting_roles: [], has: [], lists: [],
  permissions: Object.fromEntries(["people.read", "schedule.read", "schedule.write", "schedule.own", "bookings.write", "memberships.read", "billing.read", "settings.manage", "staff.manage"].map((p) => [p, null])),
} satisfies S["Session"];
export const setup: S["ScheduleSetup"] = {
  activities, groups, spaces, activity_kinds: [{ code: "class", name: "Class", books: "place" }], busiest_club_id: club, entitlements: [], hold_kinds: [{ code: "upkeep", name: "Upkeep" }], levels: [], qualifications: kinds.map(([name], n) => ({ id: uid(12, n), name })), rules: [], season_kinds: [], space_kinds: [{ code: "studio", name: "Studios" }, { code: "pool", name: "Pools" }, { code: "court", name: "Courts" }, { code: "hall", name: "Halls and youth" }, { code: "quiet", name: "Recovery rooms" }],
};

const local = (s: S["ClassSession"]) => Date.parse(`${s.starts_local}:00Z`) / 60_000;
const places = ["Point", "Bay", "Pier", "Marsh", "Landing", "Quay", "Sound", "Inlet", "Wharf", "Cove", "Ridge", "Meadow", "Bridge", "Mill", "Grove", "Heights", "Village", "Square", "Common", "Garden"];
const all = () => [...weeks.values()].flat();
/** What an absence would leave, or what is open now, with the best three coaches for each, as the server would say it. */
function uncovered(its: S["ClassSession"][], gone?: S["Instructor"]): S["Uncovered"][] {
  const taken: S["ClassSession"][] = [];
  return its.map((s) => {
    const absent = gone ? [gone.id] : s.staff.filter((x) => x.cover_id || x.away).map((x) => x.instructor_id), teaches = (x: S["Teaching"]) => ({ id: x.instructor_id, name: x.name, role: x.role, signs_in: true });
    const day = new Date(`${s.on_date}T00:00:00Z`).getUTCDay() || 7, at = local(s) % 1440, g = Number(s.group_id.slice(-3));
    const on = (id: string) => [...all(), ...taken].filter((x) => x.state !== "cancelled" && x.staff.some((w) => w.instructor_id === id));
    const free = coaches.filter((c) => !s.staff.some((x) => x.instructor_id === c.id) && c.id !== gone?.id && c.qualifications.some((q) => q.qualification_id === uid(12, g)) && c.hours.some((h) => h.weekday === day && Number(h.from.slice(0, 2)) * 60 <= at && Number(h.to.slice(0, 2)) * 60 >= at + s.minutes)
      && !on(c.id).some((x) => local(x) < local(s) + s.minutes && local(x) + x.minutes > local(s)))
      .map((c, n): S["SuggestedCoach"] => { const that = on(c.id).filter((x) => x.on_date === s.on_date).length, taught = on(c.id).filter((x) => x.activity_id === s.activity_id).length * 7; return { id: c.id, name: c.name, club, club_id: club, classes_that_day: that, taught, signs_in: n !== 2, why: ["here", ...(taught ? ["taught_before" as const] : []), ...(that ? ["there_that_day" as const] : []), "within_hours", "few_classes"] }; })
      .toSorted((a, b) => b.taught - a.taught || a.name.localeCompare(b.name));
    // Somebody proposed for one class counts as busy for the next.
    if (free[0]) taken.push({ ...s, id: `for ${s.id}`, staff: [{ instructor_id: free[0].id, name: free[0].name, role: "lead", away: false }] });
    return {
      session_id: s.id, version: s.version, name: s.name, kind: s.kind, activity_id: s.activity_id, group_id: s.group_id, club, club_id: club, space: s.space, starts_at: s.starts_at, starts_local: s.starts_local, minutes: s.minutes, state: s.state, booked: s.taken, capacity: s.capacity, waiting: s.waiting,
      absent: gone ? [{ id: gone.id, name: gone.name, role: "lead", signs_in: true }] : s.staff.filter((x) => absent.includes(x.instructor_id)).map(teaches), present: s.staff.filter((x) => !absent.includes(x.instructor_id)).map(teaches),
      uncovered: true, can: true, only_ask: false, cover_id: s.staff.find((x) => x.cover_id)?.cover_id, asked: [], people: s.state === "published" ? s.taken + s.waiting : 0, coaches: free.slice(0, 3), more: Math.max(0, free.length - 3),
    };
  });
}
const needs = (s: S["ClassSession"]) => s.state !== "cancelled" && s.starts_local > now && (!s.staff.length || s.staff.some((x) => x.cover_id || x.away));
const theirs = (id: string, q: { first_day: string; last_day: string; from_time?: string | null; to_time?: string | null }) =>
  all().filter((s) => s.state !== "cancelled" && s.starts_local > now && s.starts_local < `${q.last_day}T${q.to_time ?? "24:00"}` && localEnd(s) > `${q.first_day}T${q.from_time ?? "00:00"}` && s.staff.some((x) => x.instructor_id === id)).toSorted((a, b) => a.starts_local.localeCompare(b.starts_local));
const localEnd = (s: S["ClassSession"]) => new Date((local(s) + s.minutes) * 60_000).toISOString().slice(0, 16);

/** Saves a change in the invented club, so that a page can be worked in. */
function change(method: string, path: string, body: Record<string, unknown>): unknown {
  const id = path.match(/sessions\/([^/]+)/)?.[1], s = all().find((x) => x.id === id);
  if (path === "/v1/schedule/uncovered") {
    const classes = (body as S["SettleMany"]).classes.map((c): S["SettledClass"] => {
      const its = all().find((x) => x.id === c.session_id)!, who = coaches.find((x) => x.id === c.instructor_id), said = { action: c.action, session_id: c.session_id, name: its.name, starts_local: its.starts_local, told_coaches: 0, told_members: c.tell_members ? its.taken + its.waiting : 0 };
      if (its.version !== c.version) return { ...said, done: false, told_members: 0, why: `${its.staff[0]?.name ?? "Somebody else"} teaches it now.` };
      if (c.action === "assign") its.staff = [{ instructor_id: who!.id, name: who!.name, role: "lead", away: false, cover_id: null }];
      if (c.action === "ask") for (const x of its.staff) x.cover_id = uid(8, 900 + all().indexOf(its));
      if (c.action === "cancel") Object.assign(its, { state: "cancelled", cancel_reason: c.reason });
      return { ...said, done: true, coach: who?.name, version: ++its.version };
    });
    return { classes, done: classes.filter((c) => c.done).length, refused: classes.filter((c) => !c.done).length } satisfies S["SettledClasses"];
  }
  if (path === "/v1/schedule/publish") {
    const b = body as S["Publishing"], its = all().filter((x) => x.state === "planned" && x.starts_local > now && x.on_date >= b.from && x.on_date <= b.to && (!b.space_id || x.space_id === b.space_id) && (!b.group_id || x.group_id === b.group_id) && (!b.instructor_id || x.staff.some((w) => w.instructor_id === b.instructor_id)));
    if (!b.dry_run) for (const x of its) x.state = "published";
    return { items: its.map((x) => ({ session: { ...x }, concerns: x.staff.length ? [] : ["Nobody teaches it yet"] })), seen: String(its.length), published: !b.dry_run } satisfies S["PublishReview"];
  }
  if (s && method === "POST" && path.endsWith("/cover")) {
    for (const x of s.staff) if (x.instructor_id === body.instructor_id) x.cover_id = uid(8, 990);
    return { ...s, candidates: coaches.slice(0, 4).map((c) => ({ id: c.id, name: c.name })) };
  }
  const gone = coaches.find((c) => path === `/v1/instructors/${c.id}/away`);
  if (gone) {
    const b = body as S["NewAway"], its = theirs(gone.id, b);
    for (const x of its) for (const w of x.staff) if (w.instructor_id === gone.id) w.away = true;
    return { ...gone, uncovered: its.length, away: { id: uid(18, 1), starts_at: `${b.first_day}T${b.from_time ?? "00:00"}:00-05:00`, ends_at: `${b.last_day}T${b.to_time ?? "23:59"}:00-05:00`, reason: b.reason } } satisfies S["MarkedAway"];
  }
  if (s && method === "POST" && path.endsWith("/cancel")) return Object.assign(s, { state: "cancelled", cancel_reason: body.reason, version: s.version + 1 });
  if (s && method === "PATCH") {
    const { staff, space_id, ...rest } = body as { staff?: { instructor_id: string; role?: string }[]; space_id?: string; starts_local?: string };
    Object.assign(s, rest, { version: s.version + 1 });
    if (rest.starts_local) s.on_date = rest.starts_local.slice(0, 10);
    if (space_id !== undefined) Object.assign(s, { space_id: space_id || null, space: spaces.find((x) => x.id === space_id)?.name ?? null });
    if (staff) s.staff = staff.map((x) => ({ instructor_id: x.instructor_id, name: coaches.find((c) => c.id === x.instructor_id)!.name, role: x.role ?? "lead", away: false, cover_id: null }));
    return { ...s };
  }
  if (method === "POST" && path === "/v1/schedule/sessions") {
    const b = body as S["NewSession"], a = activities.find((x) => x.id === b.activity_id)!, day = b.starts_local.slice(0, 10);
    const made: S["ClassSession"] = { ...all()[0]!, id: uid(14, all().length), activity_id: a.id, group_id: a.group_id, name: a.name, minutes: b.minutes ?? a.minutes, capacity: b.capacity ?? a.capacity, space_id: b.space_id, space: spaces.find((x) => x.id === b.space_id)?.name, on_date: day, starts_local: b.starts_local, starts_at: `${b.starts_local}:00-05:00`, staff: (b.staff ?? []).map((x) => ({ instructor_id: x.instructor_id, name: coaches.find((c) => c.id === x.instructor_id)!.name, role: "lead", away: false })), state: b.publish ? "published" : "planned", taken: 0, waiting: 0, version: 1 };
    week(monday(day)).push(made);
    return made;
  }
  return undefined;
}

/** Coaches to choose from, those with nothing on that day first. */
function found(q: URLSearchParams): { rows: { id: string; name: string }[] } {
  const ids = q.get("ids")?.split(","), day = q.get("starts_local")?.slice(0, 10), search = (q.get("search") ?? "").toLowerCase();
  const on = new Set(all().filter((s) => s.on_date === day).flatMap((s) => s.staff.map((x) => x.instructor_id)));
  const its = coaches.filter((c, n) => (ids ? ids.includes(c.id) : c.name.toLowerCase().includes(search) && n % 17 !== 3 && n % 19 !== 5));
  return { rows: its.toSorted((a, b) => Number(on.has(a.id)) - Number(on.has(b.id))).slice(0, 30).map((c) => ({ id: c.id, name: c.name })) };
}

/** Answers the app from here. Anything not invented is refused, so a page that asks for more is seen at once. */
export async function openClub(page: Page, clubs = 1) {
  await page.clock.setFixedTime(new Date(`${now}:00-05:00`));
  const missing: string[] = [], sent: { method: string; path: string; body: unknown }[] = [];
  weeks.clear();
  await page.route("**/v1/**", (route) => {
    const url = new URL(route.request().url()), path = url.pathname, q = url.searchParams;
    const one = path.match(/^\/v1\/schedule\/sessions\/([^/]+)$/)?.[1];
    const absent = coaches.find((c) => path === `/v1/instructors/${c.id}/away/preview`);
    const answer = path === "/v1/session" ? session
      : path === "/v1/clubs" ? [{ id: club, name: "Tidewater Harbour", currency: "USD", state: "open", time_zone: zone }, ...Array.from({ length: clubs - 1 }, (_, n) => ({ id: uid(20, n), name: `Tidewater ${places[n % places.length]}${n < places.length ? "" : ` ${Math.floor(n / places.length) + 1}`}`, currency: "USD", state: "open", time_zone: zone }))] satisfies S["Club"][]
        : path === "/v1/clubs/clocks" ? []
        : path === "/v1/schedule/setup" ? setup
          : path === "/v1/instructors" ? coaches
            : path === "/v1/find/coaches" ? found(q)
            : path === "/v1/schedule" ? of(q.get("club_id")!, q.get("from")!, q.get("to")!)
              : path === "/v1/schedule/uncovered" ? { classes: uncovered(all().filter((s) => needs(s) && s.on_date >= q.get("from")! && s.on_date <= q.get("to")!).toSorted((a, b) => a.starts_local.localeCompare(b.starts_local))), total: 0 } satisfies S["UncoveredClasses"]
              : absent ? { instructor_id: absent.id, name: absent.name, elsewhere: 0, time_zone: zone, starts_at: "", ends_at: "", starts_local: "", ends_local: "", classes: uncovered(theirs(absent.id, { first_day: q.get("first_day")!, last_day: q.get("last_day")!, from_time: q.get("from_time"), to_time: q.get("to_time") }), absent) } satisfies S["AwayPreview"]
              : path === "/v1/regions" || path === "/v1/jobs" ? []
              : one ? { ...all().find((s) => s.id === one)!, ...detail }
                : undefined;
    const method = route.request().method();
    if (method !== "GET") {
      const made = change(method, path, (route.request().postDataJSON() ?? {}) as Record<string, unknown>);
      if (made !== undefined) { sent.push({ method, path, body: route.request().postDataJSON() }); return route.fulfill({ json: made }); }
    }
    if (answer === undefined || method !== "GET") {
      missing.push(`${route.request().method()} ${path}`);
      return route.fulfill({ status: 404, json: { detail: "Not invented." } });
    }
    return route.fulfill({ json: answer });
  });
  return Object.assign(missing, { sent });
}
