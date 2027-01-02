import type { Schemas } from "../../src/api";

type Club = { id: string; name: string; currency: string; time_zone: string };
type Figure = Schemas["ReportFigure"];
type Compared = Schemas["ReportCompared"];
const h = (text: string) => { let x = 2166136261; for (const c of text) x = Math.imul(x ^ c.charCodeAt(0), 16777619); x ^= x >>> 13; x = Math.imul(x, 0xc2b2ae35); return (x ^ (x >>> 16)) >>> 0; };
const add = (day: string, n: number) => new Date(Date.parse(`${day}T12:00:00Z`) + n * 86_400_000).toISOString().slice(0, 10);
const country = (c: Club) => ({ USD: "US", CAD: "CA", GBP: "GB", EUR: "IE" })[c.currency]!;

const numbers: Schemas["ReportNumber"][] = [
  { code: "joined", name: "Joined", needs: "memberships.read", also: [], about: "Memberships that began on this day, at the club where they began. One that was called off or taken back within the days allowed is not counted." },
  { code: "cancelled", name: "Cancelled", needs: "memberships.read", also: [{ code: "taken_back", name: "Taken back" }], about: "Memberships somebody asked to end on this day, whatever their last day is. It stays counted when it is taken back later." },
  { code: "attendance", name: "Class attendance", needs: "schedule.read", also: [{ code: "classes", name: "Classes" }, { code: "places", name: "Places" }, { code: "booked", name: "Booked" }, { code: "no_shows", name: "No-shows" }, { code: "late_cancellations", name: "Late cancellations" }, { code: "not_marked", name: "Classes not marked" }], about: "People marked as here in the classes of this day. A class nobody has marked yet counts none, and is shown beside it." },
];

const plans = ["One Club", "All Clubs", "Off Peak", "Student", "Family", "Junior", "Annual"], firsts = ["Ada", "Bruno", "Camila", "Dov", "Esra", "Felix", "Greta", "Hugo", "Ines", "Jonas", "Keiko", "Lena", "Mateo", "Noor", "Oskar", "Priya"], lasts = ["Abara", "Bell", "Castellano", "Dahl", "Esposito", "Finch", "Garrido", "Holm", "Ishii", "Kowal", "Lund", "Moreau", "Novak", "Okafor", "Rowe", "Vale"];
const classes = ["Ride 45", "Slow Yoga", "Mat Pilates", "Boxing Basics", "Row 45", "Strength Hour", "Aqua Fit", "Barre"];

/** Every row of a club on a day. The numbers are added up from these, as the server does it. */
function rowsOf(code: string, c: Club, day: string): Schemas["ReportRow"][] {
  const busy = [0.7, 1.1, 1, 1, 1, 0.8, 0.9][new Date(`${day}T12:00:00Z`).getUTCDay()]!, at = { club_id: c.id, club_name: c.name };
  // The second club of all did not open on December 15.
  if (day === "2026-12-15" && c.id === "club-0-1") return [];
  if (code === "attendance") return Array.from({ length: Math.round((22 + (h(c.id) % 14)) * busy) }, (_, n) => {
    const seed = h(`${c.id}${day}${n}`), places = [12, 16, 20, 24][seed % 4]!, booked = Math.min(places, Math.round(places * (0.45 + (h(c.id) % 25) / 100 + (seed % 23) / 100))), not_marked = seed % 97 === 0, no_shows = not_marked ? 0 : seed % 3;
    return { ...at, id: `s-${c.id}-${n}`, name: classes[seed % classes.length]!, starts_local: `${day}T${String(6 + (n % 14)).padStart(2, "0")}:${n % 2 ? "30" : "00"}`, places, booked, no_shows, late_cancellations: seed % 5 === 0 ? 1 : 0, not_marked, value: not_marked ? 0 : booked - no_shows };
  });
  const goes = code !== "joined";
  const usual = code === "joined" ? 3 + (h(c.id) % 7) : 1 + (h(`${c.id}x`) % 4), more = code === "cancelled" && c.id === "club-0-6" && day === "2026-12-22" ? 19 : 0;
  return Array.from({ length: Math.max(0, Math.round(usual * busy) + (h(`${c.id}${day}${code}`) % 4) - 1 + more) }, (_, n) => {
    const seed = h(`${code}${c.id}${day}${n}`);
    return { ...at, id: `m-${c.id}-${day}-${n}`, person_id: `p${seed % 1_000_000}`, name: `${firsts[seed % 16]} ${lasts[(seed >>> 5) % 16]}`, plan: plans[(seed >>> 9) % 7]!, value: 1, starts_on: code === "joined" ? day : add(day, -(60 + (seed % 900))), price_minor: 3900 + (seed % 9) * 1000, currency: c.currency, every: seed % 9 === 0 ? "yearly" : "monthly", ...(seed % 7 === 0 ? { came_by: "import" } : seed % 3 === 0 ? { came_by: "key", sold_by: "Website" } : { came_by: "staff", sold_by: ["Jo Ek", "Kai Lund", "Mina Rowe"][seed % 3]! }), ...(goes ? { last_day: code === "left" ? day : add(day, 14 + (seed % 40)), ...(code === "left" ? {} : { taken_back: seed % 11 === 0 }) } : {}) };
  });
}

const sum = <T,>(all: T[], of: (one: T) => number) => all.reduce((n, one) => n + of(one), 0);
const kept = new Map<string, { value: number; also: Record<string, number> }>();
function counted(code: string, c: Club, day: string) {
  const key = `${code} ${c.id} ${day}`, had = kept.get(key);
  if (had) return had;
  const rows = rowsOf(code, c, day), also: Record<string, number> = code === "attendance" ? { classes: rows.length, places: sum(rows, (r) => r.places!), booked: sum(rows, (r) => r.booked!), no_shows: sum(rows, (r) => r.no_shows!), late_cancellations: sum(rows, (r) => r.late_cancellations!), not_marked: sum(rows, (r) => Number(r.not_marked)) } : code === "cancelled" ? { taken_back: sum(rows, (r) => Number(r.taken_back)) } : {};
  const is = { value: sum(rows, (r) => r.value), also };
  kept.set(key, is);
  return is;
}

function against(code: string, all: Club[], day: string, back: number): Compared {
  const on = add(day, -back), shut = (c: Club) => on === "2026-12-15" && c.id === "club-0-1", young = (c: Club) => back === 364 && h(c.id) % 9 === 0;
  const like = all.filter((c) => !shut(c) && !young(c));
  if (!like.length) return { on, now: 0, before: null, percent: null, clubs: 0, why: shut(all[0]!) ? "closed_then" : "before_harbor" };
  const now = sum(like, (c) => counted(code, c, day).value), before = sum(like, (c) => counted(code, c, on).value);
  return { on, now, before, percent: before < 50 ? null : Math.round(((now - before) / before) * 1000) / 10, clubs: like.length, why: null };
}
const figure = (code: string, all: Club[], day: string): Figure => {
  const each = all.map((c) => counted(code, c, day));
  return { code, value: sum(each, (e) => e.value), also: Object.fromEntries(Object.keys(each[0]?.also ?? {}).map((k) => [k, sum(each, (e) => e.also[k]!)])), clubs: all.length, week: against(code, all, day, 7), year: against(code, all, day, 364) };
};

const planId = (name: string) => `plan-${plans.indexOf(name)}`;
const coaches = ["Ada Berg", "Idris Novak", "Ivy Reyes", "Kwame Marsh", "Noa Lind", "Omar Ferro", "Pavel Okoye", "Tess Dahl"];
const roomOf = (r: Schemas["ReportRow"]) => 1 + (h(r.name) % 6), coachOf = (r: Schemas["ReportRow"]) => (h(r.club_id) + h(r.id.replace(/ .*/, ""))) % 8;
const keyOf = (r: Schemas["ReportRow"], by: string) => by === "plan" ? planId(r.plan!) : by === "club" ? r.club_id : ({ class: r.name, room: `${r.club_id} ${roomOf(r)}`, hour: r.starts_local!.slice(11, 13), weekday: String(new Date(`${r.starts_local!.slice(0, 10)}T12:00:00Z`).getUTCDay() || 7), club: r.club_id, coach: String(coachOf(r)) })[by]!;
const nameOf = (r: Schemas["ReportRow"], by: string) => ({ class: r.name, room: `Studio ${roomOf(r)}`, hour: `${r.starts_local!.slice(11, 13)}:00`, weekday: keyOf(r, by), club: r.club_name, coach: coaches[coachOf(r)]! })[by]!;

/** Every class of both spans, added up as the server does it. */
function attendance(q: URLSearchParams, clubs: Club[], today: string): Schemas["ReportAttendance"] {
  const to = q.get("to") ?? add(today, -1), from = q.get("from") ?? add(to, 1 - Number(q.get("days") ?? 28)), length = (Date.parse(to) - Date.parse(from)) / 86_400_000 + 1, back = q.get("against") === "year" ? 364 : Math.ceil(length / 7) * 7, by = q.get("by") ?? "class";
  const young = (c: Club) => back === 364 && h(c.id) % 9 === 0, span = Array.from({ length }, (_, n) => add(from, n));
  const none = () => ({ classes: 0, places: 0, booked: 0, came: 0, no_shows: 0, late_cancellations: 0, not_marked: 0, now: 0, before: 0, comparable: false });
  const total = none(), rows = new Map<string, { id: string; name: string; club_name: string | null; sums: ReturnType<typeof none> }>(), days = new Map(span.map((d) => [d, none()]));
  for (const c of clubs) for (const day of span) {
    const its = rowsOf("attendance", c, day), then = young(c) ? [] : rowsOf("attendance", c, add(day, -back)), both = its.length > 0 && then.length > 0;
    for (const [r, now] of [...its.map((x) => [x, true] as const), ...then.map((x) => [x, false] as const)]) {
      const id = keyOf(r, by), row = rows.get(id) ?? { id, name: nameOf(r, by), club_name: by === "room" ? c.name : null, sums: none() };
      rows.set(id, row);
      for (const s of [total, row.sums, days.get(day)!]) {
        if (now) { s.classes++; s.places += r.places!; s.booked += r.booked!; s.came += r.value; s.no_shows += r.no_shows!; s.late_cancellations += r.late_cancellations!; s.not_marked += Number(r.not_marked); if (both) s.now += r.value; } else if (both) s.before += r.value;
        s.comparable ||= both;
      }
    }
  }
  const said = ({ comparable, ...s }: ReturnType<typeof none>) => ({ ...s, before: comparable && s.now * 2 >= s.came ? s.before : null, percent: comparable && s.now * 2 >= s.came && s.before >= 50 ? Math.round(((s.now - s.before) / s.before) * 1000) / 10 : null });
  const words = (q.get("search") ?? "").toLowerCase(), sort = q.get("sort") ?? "name", key = sort.replace("-", ""), down = sort.startsWith("-") ? -1 : 1;
  const value = (r: { id: string; name: string; sums: ReturnType<typeof none> }) => key === "name" ? 0 : key === "fill" ? r.sums.booked / r.sums.places : key === "average" ? r.sums.came / (r.sums.classes - r.sums.not_marked) : key === "change" ? r.sums.now - r.sums.before : r.sums[key as "came"];
  const found = [...rows.values()].filter((r) => `${r.name} ${r.club_name ?? ""}`.toLowerCase().includes(words)).toSorted((a, b) => (value(a) - value(b)) * down || (["hour", "weekday"].includes(by) ? a.id.localeCompare(b.id) : a.name.localeCompare(b.name)) * (key === "name" ? down : 1));
  const fills = found.map((r) => r.sums.booked / r.sums.places).toSorted((a, b) => a - b);
  return {
    from, to, before_from: add(from, -back), before_to: add(to, -back), as_of: `${today}T22:51:40Z`, clubs: clubs.length, clubs_compared: clubs.filter((c) => !young(c)).length, total: said(total),
    days: span.map((day) => { const { came, now, before } = said(days.get(day)!); return { day, came, now, before }; }), rows: found.slice(0, 500).map((r) => ({ ...r, sums: said(r.sums) })), found: found.length, median_fill: fills[Math.floor(fills.length / 2)] ?? null,
    limits: clubs.length < 2 ? [] : [{ by: "coach", days: 7 }, { by: "room", days: 28 }],
  };
}

const flows = ["joined", "left"] as const;
/** Every membership that began or ended in both spans, added up as the server does it. How many there are at the end is made up for each club and plan. */
function members(q: URLSearchParams, clubs: Club[], today: string): Schemas["ReportMembers"] {
  const to = q.get("to") ?? add(today, -1), from = q.get("from") ?? add(to, 1 - Number(q.get("days") ?? 28)), length = (Date.parse(to) - Date.parse(from)) / 86_400_000 + 1, back = q.get("against") === "year" ? 364 : Math.ceil(length / 7) * 7, by = q.get("by") ?? "plan";
  const young = (c: Club) => back === 364 && h(c.id) % 9 === 0, span = Array.from({ length }, (_, n) => add(from, n));
  const none = () => ({ joined: 0, left: 0, members: 0, frozen: 0, leaving: 0, moved: 0, now: { members: 0, joined: 0, left: 0 }, before: { members: 0, joined: 0, left: 0 }, comparable: false });
  const total = none(), rows = new Map<string, { id: string; name: string; sums: ReturnType<typeof none> }>(), days = new Map(span.map((day) => [day, { day, joined: 0, left: 0, moved: 0, members: 0 }]));
  const at = (c: Club, plan: string) => { const id = by === "plan" ? planId(plan) : c.id; if (!rows.has(id)) rows.set(id, { id, name: by === "plan" ? plan : c.name, sums: none() }); return [total, rows.get(id)!.sums]; };
  for (const c of clubs) for (const plan of plans) {
    const n = 200 + (h(c.id + plan) % 700), seen = at(c, plan);
    for (const s of seen) { s.members += n; s.frozen += h(`${plan}${c.id}f`) % 9; s.leaving += h(`${plan}${c.id}l`) % 30; if (!young(c)) { s.comparable = true; s.now.members += n; s.before.members += n - (h(`${c.id}${plan}b`) % 40) + 14; } }
  }
  for (const c of clubs) for (const day of span) for (const code of flows) {
    for (const r of rowsOf(code, c, day)) { days.get(day)![code]++; for (const s of at(c, r.plan!)) { s[code]++; if (!young(c)) s.now[code]++; } }
    if (!young(c)) for (const r of rowsOf(code, c, add(day, -back))) for (const s of at(c, r.plan!)) s.before[code]++;
  }
  // Three went from one club to another in December.
  if (span.includes("2026-12-10")) for (const [id, way] of [["club-0-6", -3], ["club-0-1", 3]] as const) {
    const c = clubs.find((x) => x.id === id);
    if (c) { days.get("2026-12-10")!.moved += way; for (const s of at(c, plans[0]!)) s.moved += way; }
  }
  let left = total.members;
  for (const d of [...days.values()].toReversed()) { d.members = left; left += d.left - d.joined - d.moved; }
  const said = (s: ReturnType<typeof none>): Schemas["ReportMemberSums"] => {
    const change = (k: "members" | "joined" | "left") => ({ now: s.now[k], before: s.before[k], percent: s.before[k] < 50 ? null : Math.round(((s.now[k] - s.before[k]) / s.before[k]) * 1000) / 10 });
    return { began: s.members - s.joined + s.left - s.moved, joined: s.joined, left: s.left, moved: s.moved, members: s.members, frozen: s.frozen, leaving: s.leaving, against: s.comparable ? { members: change("members"), joined: change("joined"), left: change("left") } : null };
  };
  const words = (q.get("search") ?? "").toLowerCase(), sort = q.get("sort") ?? "-members", key = sort.replace("-", ""), down = sort.startsWith("-") ? -1 : 1;
  const all = [...rows.values()].map((r) => ({ ...r, sums: said(r.sums) })).filter((r) => r.name.toLowerCase().includes(words)), of = (s: Schemas["ReportMemberSums"]) => key === "change" ? (s.against?.members.now ?? 0) - (s.against?.members.before ?? 0) : s[key as "joined"];
  return {
    from, to, before_from: add(from, -back), before_to: add(to, -back), as_of: `${today}T22:51:40Z`, clubs: clubs.length, clubs_compared: clubs.filter((c) => !young(c)).length, total: said(total), days: [...days.values()],
    rows: all.toSorted((a, b) => (key === "name" ? a.name.localeCompare(b.name) * down : (of(a.sums) - of(b.sums)) * down || a.name.localeCompare(b.name))),
  };
}

/** Out of a hundred who join, so many are still there after 1, 3, 6, 12 and 24 months. */
const stays = [[1, 0.97], [3, 0.9], [6, 0.81], [12, 0.68], [24, 0.52]] as const;
function staying(clubs: Club[], today: string): Schemas["ReportStaying"] {
  const over = new Date(`${add(today, -1)}T12:00:00Z`), first = (back: number) => new Date(Date.UTC(over.getUTCFullYear(), over.getUTCMonth() - back, 1)).toISOString().slice(0, 10);
  return {
    as_of: `${today}T22:51:40Z`, clubs: clubs.length, after: stays.map(([n]) => n), brought_in: 312 * clubs.length,
    rows: Array.from({ length: 26 }, (_, n) => { const month = first(n), joined = sum(clubs, (c) => 110 + (h(c.id + month) % 90)); return { month, joined, stayed: stays.map(([after, part]) => (n > after ? Math.round(joined * (part - (h(month) % 5) / 100)) : null)) }; }),
  };
}

/** 2,000 coaches, each at one club, who taught the classes of attendance. */
function lessons(clubs: Club[], from: string, to: string) {
  const out: { coach: string; club: Club; pay: number | null; row: Schemas["ReportRow"] }[] = [];
  for (let day = from; day <= to; day = add(day, 1)) for (const c of clubs) for (const r of rowsOf("attendance", c, day)) {
    const n = h(`${r.id}${day}${c.id}role`) % 12, role = n === 0 ? "cover" : n === 1 ? "assistant" : "lead";
    out.push({ coach: coachIds[h(c.id + r.id.replace(/ .*/, "")) % 2000]!, club: c, pay: n === 2 ? null : 3800, row: { ...r, id: `${r.id} ${day}`, value: 60, role } });
  }
  return out;
}
const coachIds = Array.from({ length: 2000 }, (_, n) => `coach-${n}`);
const coachName = (id: string) => { const n = Number(id.slice(6)); return `${firsts[n % firsts.length]} ${lasts[Math.floor(n / firsts.length) % lasts.length]}${n >= 256 ? ` ${"ABCDEFGH"[Math.floor(n / 256)]}.` : ""}`; };
/** What coaches taught, added up as the server does it. */
function taught(q: URLSearchParams, clubs: Club[], today: string): Schemas["ReportCoaches"] {
  const most = Math.max(1, Math.floor(1750 / clubs.length / 7) * 7), days = Number(q.get("days") ?? Math.min(28, most)), to = q.get("to") ?? add(today, -1), from = q.get("from") ?? add(to, 1 - days), length = (Date.parse(to) - Date.parse(from)) / 86_400_000 + 1, back = q.get("against") === "year" ? 364 : Math.ceil(length / 7) * 7, club = q.get("by") === "club";
  const none = () => ({ led: 0, assisted: 0, covered: 0, minutes: 0, now: 0, before: 0, cover_asked: 0, cover_found: 0, no_rate: 0, pay: 0 }), total = none(), rows = new Map<string, { id: string; name: string; sums: ReturnType<typeof none> }>();
  const at = (x: ReturnType<typeof lessons>[number]) => { const id = club ? x.club.id : x.coach; if (!rows.has(id)) rows.set(id, { id, name: club ? x.club.name : coachName(id), sums: none() }); return [total, rows.get(id)!.sums]; };
  for (const x of lessons(clubs, from, to)) for (const s of at(x)) { s[x.row.role === "lead" ? "led" : x.row.role === "cover" ? "covered" : "assisted"]++; s.minutes += 60; s.now += 60; if (x.pay === null) s.no_rate++; else s.pay += x.pay; if (h(x.row.id) % 40 === 0) { s.cover_asked++; if (h(x.row.id) % 3) s.cover_found++; } }
  for (const x of lessons(clubs, add(from, -back), add(to, -back))) for (const s of at(x)) s.before += 60;
  const said = ({ pay, ...s }: ReturnType<typeof none>): Schemas["ReportTaught"] => ({ ...s, percent: s.before < 50 ? null : Math.round(((s.now - s.before) / s.before) * 1000) / 10, pay: pay ? [{ currency: "USD", amount_minor: pay }] : [] });
  const words = (q.get("search") ?? "").toLowerCase(), sort = q.get("sort") ?? "name", key = sort.replace("-", "") as keyof ReturnType<typeof none>, down = sort.startsWith("-") ? -1 : 1;
  const found = [...rows.values()].filter((r) => r.name.toLowerCase().includes(words)).toSorted((a, b) => (sort.endsWith("name") ? a.name.localeCompare(b.name) : a.sums[key] - b.sums[key]) * down || a.name.localeCompare(b.name));
  return { from, to, before_from: add(from, -back), before_to: add(to, -back), as_of: `${today}T22:51:40Z`, clubs: clubs.length, clubs_compared: clubs.length, total: said(total), rows: found.map((r) => ({ ...r, sums: said(r.sums) })), found: found.length, most_days: most < 364 ? most : null };
}

/** What the server would answer under /v1/reports, for the clubs somebody may see. */
export function reports(path: string, q: URLSearchParams, clubs: Club[], today: string): unknown {
  const scope = q.get("scope"), region = scope?.match(/^region:region-(\d+)$/)?.[1], all = clubs.filter((c) => !scope || (region ? c.id.startsWith(`club-${region}-`) : scope === `club:${c.id}`)), day = q.get("day") ?? add(today, -1);
  if (path === "reports") return numbers;
  if (path === "reports/overview") return { day, week_before: add(day, -7), year_before: add(day, -364), as_of: `${today}T22:51:40Z`, numbers: numbers.map((n) => figure(n.code, all, day)), clubs: all.map((c) => ({ id: c.id, name: c.name, country: country(c), day_over: day < today, numbers: numbers.map((n) => figure(n.code, [c], day)) })) } satisfies Schemas["ReportOverview"];
  if (path === "reports/unusual") return day === "2026-12-22" && all.some((c) => c.id === "club-0-6") ? [{ code: "cancelled", club_id: "club-0-6", unusual: "high" }] : [];
  if (path === "reports/attendance") return attendance(q, all, today);
  if (path === "reports/members") return members(q, all, today);
  if (path === "reports/staying") return staying(all, today);
  if (path === "reports/coaches") return taught(q, all, today);
  if (path === "reports/rows/page" && q.get("number") === "taught") {
    const rows = lessons(all, q.get("from")!, day).filter((x) => x.coach === q.get("key")).map((x) => x.row);
    return { rows: rows.slice(0, 100), next: null, total: { count: rows.length, exact: true, value: sum(rows, (r) => r.value) } } satisfies Schemas["ReportRows"];
  }
  if (path === "reports/rows/page") {
    const first = q.get("from"), by = q.get("by"), days = first ? Array.from({ length: (Date.parse(day) - Date.parse(first)) / 86_400_000 + 1 }, (_, n) => add(first, n)) : [day];
    const rows = all.flatMap((c) => days.flatMap((d) => rowsOf(q.get("number")!, c, d).map((r) => (first ? { ...r, id: `${r.id} ${d}` } : r)))).filter((r) => !by || keyOf(r, by) === q.get("key")).toSorted((a, b) => `${a.starts_local ?? ""} ${a.name}`.localeCompare(`${b.starts_local ?? ""} ${b.name}`)), from = Number(q.get("after") ?? 0), limit = Number(q.get("limit") ?? 100);
    return { rows: rows.slice(from, from + limit), next: from + limit < rows.length ? String(from + limit) : null, total: { count: rows.length, exact: true, value: sum(rows, (r) => r.value) } } satisfies Schemas["ReportRows"];
  }
  return undefined;
}
