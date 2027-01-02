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

/** How long a room is kept free before something, to set it up, and after it, to clear it. */
export type Around = Pick<Session, "setup_minutes" | "turnover_minutes">;

export type Clash = { with: string | null; says: string; next: string };

/** The names of the rooms of a club, and for each the others that cannot be used while it is: the whole it is part of, its parts, and parts that overlap it.
 *  It knows as well how long each of them is kept free around a class. */
export class RoomNames extends Map<string, string> {
  readonly touches: Map<string, string[]>;
  readonly needs: Map<string, Around>;
  readonly clears: Map<string, number>;
  /** During an update the server of before does not say what touches what. */
  constructor(spaces: (Pick<Schemas["Space"], "id" | "name" | "setup_minutes" | "clearing_minutes"> & Partial<Pick<Schemas["Space"], "touches">>)[], /** The minutes each activity needs to be cleared. */ clears = new Map<string, number>()) {
    super(spaces.map((s) => [s.id, s.name]));
    this.clears = clears;
    this.needs = new Map(spaces.map((s) => [s.id, { setup_minutes: s.setup_minutes, turnover_minutes: s.clearing_minutes }]));
    this.touches = new Map(spaces.flatMap((s) => (s.touches?.length ? [[s.id, s.touches]] : [])));
  }
  /** What a class gets in a room when nobody says otherwise. Of the times after it, the room's and its own, the longer one counts. */
  usual(activity: string, space: string | null | undefined): Around {
    const room = this.needs.get(space ?? "");
    return { setup_minutes: room?.setup_minutes ?? 0, turnover_minutes: Math.max(room?.turnover_minutes ?? 0, this.clears.get(activity) ?? 0) };
  }
  /** What a class has once it is in this room. It takes what the room asks for, and minutes that somebody chose for it go with it. The server does the same. */
  around(s: Pick<Session, "activity_id" | "space_id"> & Around, space: string | null): Around {
    if ((s.space_id ?? null) === space) return { setup_minutes: s.setup_minutes, turnover_minutes: s.turnover_minutes };
    const was = this.usual(s.activity_id, s.space_id), there = this.usual(s.activity_id, space);
    return {
      setup_minutes: s.setup_minutes === 0 || s.setup_minutes === was.setup_minutes ? there.setup_minutes : s.setup_minutes,
      turnover_minutes: s.turnover_minutes === (this.clears.get(s.activity_id) ?? 0) || s.turnover_minutes === was.turnover_minutes ? there.turnover_minutes : s.turnover_minutes,
    };
  }
}

/** When a room is set up before something, and cleared after it, in minutes of its day, with the words for it. */
export function edges(x: Pick<Session, "starts_local" | "minutes"> & Around, name: string): { key: string; from: number; to: number; says: string }[] {
  const starts = startOf(x) % 1440, ends = starts + x.minutes;
  return [
    ...(x.setup_minutes ? [{ key: "before", from: starts - x.setup_minutes, to: starts, says: `Being set up for ${name} from ${clock((starts - x.setup_minutes + 1440) % 1440)}` }] : []),
    ...(x.turnover_minutes ? [{ key: "after", from: ends, to: ends + x.turnover_minutes, says: `Being cleared until ${clock((ends + x.turnover_minutes) % 1440)}` }] : []),
  ];
}

/** What a room is kept for. A booking by a member is called by the name of the member, for whoever may see it. */
export const heldBy = (h: Schemas["Hold"]) => h.person ?? h.title;

/** Something in another room that keeps this one from being used. */
export type Elsewhere = Around & { id: string; name: string; room: string; starts_local: string; minutes: number; hold?: Schemas["Hold"] };

/** For each room what is on in the rooms that touch it, in the order of time. It is never counted as a class of that room. */
export function elsewhere(t: Pick<Timetable, "sessions" | "holds">, rooms: RoomNames): Map<string, Elsewhere[]> {
  const out = new Map<string, Elsewhere[]>();
  if (!rooms.touches.size) return out;
  const add = (space: string, x: Omit<Elsewhere, "room">) => { for (const other of rooms.touches.get(space) ?? []) { const its = out.get(other), one = { ...x, room: rooms.get(space) ?? "" }; if (its) its.push(one); else out.set(other, [one]); } };
  for (const s of t.sessions) if (s.space_id && s.state !== "cancelled") add(s.space_id, { id: s.id, name: s.name, starts_local: s.starts_local, minutes: s.minutes, setup_minutes: s.setup_minutes, turnover_minutes: s.turnover_minutes });
  for (const h of t.holds) add(h.space_id, { id: h.id, name: heldBy(h), starts_local: h.starts_local, minutes: h.minutes, setup_minutes: h.setup_minutes, turnover_minutes: h.turnover_minutes, hold: h });
  for (const its of out.values()) its.sort((a, b) => a.starts_local.localeCompare(b.starts_local));
  return out;
}

type Use = { id: string | null; /** Another room than the one that is asked about. */ room?: string; /** With the minutes around it. */ from: number; to: number; starts: number; ends: number; what: string };

/** What already fills a room, or another that touches it, in the order of the day. */
function roomUse(t: Timetable, space: string, except: string, rooms: RoomNames): Use[] {
  const others = rooms.touches.get(space) ?? [], counts = (id?: string | null) => id === space || (id ? others.includes(id) : false), other = (id?: string | null) => (id && id !== space ? { room: rooms.get(id) ?? "another room" } : {});
  return [
    ...t.sessions.filter((s) => counts(s.space_id) && s.id !== except && s.state !== "cancelled")
      .map((s) => ({ id: s.id, from: startOf(s) - s.setup_minutes, to: endOf(s) + s.turnover_minutes, starts: startOf(s), ends: endOf(s), what: s.name, ...other(s.space_id) })),
    ...t.holds.filter((h) => counts(h.space_id)).map((h) => ({ id: h.id, from: startOf(h) - h.setup_minutes, to: endOf(h) + h.turnover_minutes, starts: startOf(h), ends: endOf(h), what: heldBy(h), ...other(h.space_id) })),
  ].sort((a, b) => a.from - b.from);
}

/** Where a coach already is. */
function coachUse(t: Timetable, who: string, except: string): Use[] {
  return [
    ...t.sessions.filter((s) => s.id !== except && s.state !== "cancelled" && s.staff.some((x) => x.instructor_id === who))
      .map((s) => ({ id: s.id, from: startOf(s), to: endOf(s), starts: startOf(s), ends: endOf(s), what: `teaching ${s.name}` })),
    ...t.busy.filter((b) => b.instructor_id === who)
      .map((b) => ({ id: null, from: startOf(b), to: endOf(b), starts: startOf(b), ends: endOf(b), what: b.club ? `at ${b.club}` : "away" })),
  ].sort((a, b) => a.from - b.from);
}

const hits = (u: Use, from: number, to: number) => u.from < to && u.to > from;

/**
 * What is in the way of a session at a place, or nothing. The server decides in the end:
 * this answers while something is still being dragged.
 */
export function clash(t: Timetable, moving: Pick<Session, "id" | "staff"> & Around, to: Place, rooms: RoomNames): Clash | null {
  const end = to.start + to.minutes;
  if (to.space_id) {
    const uses = roomUse(t, to.space_id, moving.id, rooms);
    const hit = uses.find((u) => hits(u, to.start - moving.setup_minutes, end + moving.turnover_minutes));
    if (hit) {
      const name = rooms.get(to.space_id) ?? "The room", room = hit.room ?? name, at = (minutes: number) => clock((minutes + 1440) % 1440);
      const around = to.start < hit.ends && end > hit.starts ? null
        : to.start >= hit.to ? `${room} is in use until ${at(hit.to)}, and needs ${moving.setup_minutes} minutes to be set up after that`
        : end <= hit.from ? `${room} is needed for ${hit.what} from ${at(hit.from)}, and needs ${moving.turnover_minutes} minutes to be cleared before that`
        : to.start >= hit.ends ? `${room} is being cleared until ${at(hit.to)}` : `${room} is being set up for ${hit.what} from ${at(hit.from)}`;
      const says = around ? (hit.room ? `${name} is not free. ${around}` : around) : hit.room ? `${name} is not free. ${hit.what} is on ${hit.room} until ${at(hit.ends)}` : `${name} is taken by ${hit.what} until ${at(hit.ends)}`;
      return { with: hit.id, says, next: freeNext(uses, to, moving) };
    }
  }
  for (const who of to.staff) {
    const uses = coachUse(t, who, moving.id);
    const hit = uses.find((u) => hits(u, to.start, end));
    if (hit) return { with: hit.id, says: `${moving.staff.find((x) => x.instructor_id === who)?.name ?? "The coach"} is ${hit.what} until ${clock(hit.ends % 1440)}`, next: freeNext(uses, to, { setup_minutes: 0, turnover_minutes: 0 }) };
  }
  return null;
}

/** The first time after this one, on the same day, with enough room. */
function freeNext(uses: Use[], to: Place, { setup_minutes: before, turnover_minutes: after }: Around): string {
  const midnight = Math.floor(to.start / 1440) * 1440 + 1440;
  let at = to.start;
  for (const u of uses) if (hits(u, at - before, at + to.minutes + after)) at = Math.ceil((u.to + before) / 5) * 5;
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
