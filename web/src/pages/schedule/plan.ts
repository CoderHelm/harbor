import type { Schemas } from "../../api";
import { clock as shown } from "../../format";

/** What the timetable works out on its own, without asking the server: clock times, what is in the way, where a block goes. */

/** `closed` is worked out here: the room is held for something else while the class is on. */
export type Session = Schemas["ClassSession"] & { closed?: true };
export type Timetable = Schemas["Timetable"];

/** Club times travel as `2030-01-31T18:00` and are never moved into another zone. Minutes since 1970 on that wall clock. */
export const minutesOf = (local: string) => Date.parse(`${local}:00Z`) / 60_000;
export const localOf = (minutes: number) => new Date(minutes * 60_000).toISOString().slice(0, 16);
export const dayOf = (local: string) => local.slice(0, 10);
/** `18:00`, as it travels and as a time field wants it. */
export const timeOf = (local: string) => local.slice(11, 16);
export const shift = (day: string, days: number) => new Date(Date.parse(`${day}T00:00:00Z`) + days * 86_400_000).toISOString().slice(0, 10);
/** Monday is 1 and Sunday is 7. */
export const weekday = (day: string) => new Date(`${day}T00:00:00Z`).getUTCDay() || 7;
export const monday = (day: string) => shift(day, 1 - weekday(day));
export const week = (day: string) => Array.from({ length: 7 }, (_, n) => shift(monday(day), n));
export const plainClock = (minutes: number) => `${String(Math.floor(minutes / 60) % 24).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
/** The same for reading, the way this device writes a time. Any day without a clock change will do. The space does not break, so AM never stands alone on a line. */
export const sayTime = (time: string) => shown(`2030-01-15T${time}`).replace(" ", "\u00a0");
export const clock = (minutes: number) => sayTime(plainClock(minutes));
export const clockOf = (local: string) => sayTime(timeOf(local));
const onTheHour = new Intl.DateTimeFormat(undefined, { hour: "numeric", timeZone: "UTC" });
export const hourOf = (hour: number) => onTheHour.format(hour * 3_600_000);

export const startOf = (s: Pick<Session, "starts_local">) => minutesOf(s.starts_local);
export const endOf = (s: Pick<Session, "starts_local" | "minutes">) => startOf(s) + s.minutes;
export const span = (s: Pick<Session, "starts_local" | "minutes">) => `${clockOf(s.starts_local)} to ${clock((startOf(s) % 1440) + s.minutes)}`;

/** Where a session would go. */
export type Place = { start: number; minutes: number; space_id: string | null; staff: string[] };
export const placeOf = (s: Session): Place => ({ start: startOf(s), minutes: s.minutes, space_id: s.space_id ?? null, staff: s.staff.map((t) => t.instructor_id) });
export const samePlace = (a: Place, b: Place) => a.start === b.start && a.minutes === b.minutes && a.space_id === b.space_id && a.staff.join() === b.staff.join();

export type Clash = { with: string | null; says: string; next: string };

type Use = { id: string | null; from: number; to: number; ends: number; what: string };

/** What already fills a room, in the order of the day. */
function roomUse(t: Timetable, space: string, except: string): Use[] {
  return [
    ...t.sessions.filter((s) => s.space_id === space && s.id !== except && s.state !== "cancelled")
      .map((s) => ({ id: s.id, from: startOf(s), to: endOf(s) + s.turnover_minutes, ends: endOf(s), what: s.name })),
    ...t.holds.filter((h) => h.space_id === space).map((h) => ({ id: h.id, from: minutesOf(h.starts_local), to: minutesOf(h.starts_local) + h.minutes, ends: minutesOf(h.starts_local) + h.minutes, what: h.title })),
  ].sort((a, b) => a.from - b.from);
}

/** Where a coach already is. */
function coachUse(t: Timetable, who: string, except: string): Use[] {
  return [
    ...t.sessions.filter((s) => s.id !== except && s.state !== "cancelled" && s.staff.some((x) => x.instructor_id === who))
      .map((s) => ({ id: s.id, from: startOf(s), to: endOf(s), ends: endOf(s), what: `teaching ${s.name}` })),
    ...t.busy.filter((b) => b.instructor_id === who)
      .map((b) => ({ id: null, from: minutesOf(b.starts_local), to: minutesOf(b.starts_local) + b.minutes, ends: minutesOf(b.starts_local) + b.minutes, what: b.club ? `at ${b.club}` : "away" })),
  ].sort((a, b) => a.from - b.from);
}

const hits = (u: Use, from: number, to: number) => u.from < to && u.to > from;

/**
 * What is in the way of a session at a place, or nothing. The server decides in the end:
 * this answers while something is still being dragged.
 */
export function clash(t: Timetable, moving: Pick<Session, "id" | "turnover_minutes" | "staff">, to: Place, rooms: Map<string, string>): Clash | null {
  const end = to.start + to.minutes;
  if (to.space_id) {
    const uses = roomUse(t, to.space_id, moving.id);
    const hit = uses.find((u) => hits(u, to.start, end + moving.turnover_minutes));
    if (hit) {
      const until = hit.to > hit.ends && to.start >= hit.ends ? `being cleaned up until ${clock(hit.to % 1440)}` : `taken by ${hit.what} until ${clock(hit.ends % 1440)}`;
      return { with: hit.id, says: `${rooms.get(to.space_id) ?? "The room"} is ${until}`, next: freeNext(uses, to, moving.turnover_minutes) };
    }
  }
  for (const who of to.staff) {
    const uses = coachUse(t, who, moving.id);
    const hit = uses.find((u) => hits(u, to.start, end));
    if (hit) return { with: hit.id, says: `${moving.staff.find((x) => x.instructor_id === who)?.name ?? "The coach"} is ${hit.what} until ${clock(hit.ends % 1440)}`, next: freeNext(uses, to, 0) };
  }
  return null;
}

/** The first time after this one, on the same day, with enough room. */
function freeNext(uses: Use[], to: Place, turnover: number): string {
  const midnight = Math.floor(to.start / 1440) * 1440 + 1440;
  let at = to.start;
  for (const u of uses) if (hits(u, at, at + to.minutes + turnover)) at = Math.ceil(u.to / 5) * 5;
  return at + to.minutes <= midnight ? `Next free at ${clock(at % 1440)}.` : "Nothing free later that day.";
}

/** Gives blocks that overlap a lane each, so none covers another. Every block of a cluster has the same width. */
export function lanes<T>(items: T[], from: (x: T) => number, to: (x: T) => number): Map<T, { lane: number; of: number }> {
  const out = new Map<T, { lane: number; of: number }>();
  let cluster: T[] = [];
  let ends: number[] = [];
  const close = () => { for (const x of cluster) out.get(x)!.of = ends.length; cluster = []; ends = []; };
  for (const x of [...items].sort((a, b) => from(a) - from(b) || to(b) - to(a))) {
    if (cluster.length && ends.every((e) => e <= from(x))) close();
    const free = ends.findIndex((e) => e <= from(x));
    const lane = free < 0 ? ends.length : free;
    ends[lane] = to(x);
    cluster.push(x);
    out.set(x, { lane, of: 1 });
  }
  close();
  return out;
}

/** The hours a grid has to show: what is on, with an hour to spare, and never less than eight. */
export function hoursOf(blocks: { start: number; minutes: number }[]): [number, number] {
  if (!blocks.length) return [8, 18];
  const inDay = blocks.map((b) => [b.start % 1440, (b.start % 1440) + b.minutes] as const);
  const from = Math.max(0, Math.floor(Math.min(...inDay.map((b) => b[0])) / 60) - 1);
  const to = Math.min(24, Math.ceil(Math.max(...inDay.map((b) => b[1])) / 60) + 1);
  return to - from >= 8 ? [from, to] : [Math.max(0, Math.min(from, 16)), Math.min(24, Math.max(to, Math.min(from, 16) + 8))];
}
