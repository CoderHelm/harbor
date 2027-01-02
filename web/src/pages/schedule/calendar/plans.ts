import { dayName, type Instructor, type Setup, shortDay } from "../data";
import { type Clash, clash, endOf, localOf, minutesOf, type Place, placeOf, type RoomNames, samePlace, type Session, startOf, type Timetable } from "../plan";
import { Failure, type Schemas } from "../../../api";

/** One class and where it is to go. */
export type Going = { s: Session; to: Place };

/** The timetable as it is once all of them stand where they are to go. */
export function onceDone(t: Timetable, going: Going[], rooms: RoomNames, names: Map<string, string>): Timetable {
  const to = new Map(going.map((g) => [g.s.id, g.to]));
  return { ...t, sessions: t.sessions.map((s) => { const p = to.get(s.id); return p ? { ...s, starts_local: localOf(p.start), minutes: p.minutes, space_id: p.space_id, ...rooms.around(s, p.space_id), staff: staffAt(s, p, names) } : s; }) };
}

/** What stands in the way of each, once all of them stand where they are to go. */
export function inTheWay(t: Timetable, going: Going[], rooms: RoomNames, names: Map<string, string>): Map<string, Clash> {
  const after = onceDone(t, going, rooms, names), out = new Map<string, Clash>();
  for (const g of going) {
    const hit = clash(after, { ...g.s, ...rooms.around(g.s, g.to.space_id), staff: staffAt(g.s, g.to, names) }, g.to, rooms);
    if (hit) out.set(g.s.id, hit);
  }
  return out;
}

const staffAt = (s: Session, p: Place, names: Map<string, string>): Session["staff"] =>
  p.staff.map((id) => s.staff.find((x) => x.instructor_id === id) ?? { instructor_id: id, name: names.get(id) ?? "The coach", role: "lead", away: false });

/** Only what changes is sent, so nothing else is overwritten. */
export function bodyOf(s: Session, to: Place): Schemas["SessionChange"] {
  const from = placeOf(s);
  return {
    ...(from.start !== to.start ? { starts_local: localOf(to.start) } : {}), ...(from.minutes !== to.minutes ? { minutes: to.minutes } : {}), ...(from.space_id !== to.space_id ? { space_id: to.space_id ?? "" } : {}),
    ...(from.staff.join() !== to.staff.join() ? { staff: to.staff.map((id) => { const was = s.staff.find((x) => x.instructor_id === id); return { instructor_id: id, role: was?.role ?? "lead", reason: was?.reason ?? null }; }) } : {}),
  };
}

/** Back to where a class was, with the minutes it had there around it. */
export const undoing = (now: Session, was: Session): Schemas["SessionChange"] => ({ ...bodyOf(now, placeOf(was)), ...(now.space_id !== was.space_id ? { setup_minutes: was.setup_minutes, turnover_minutes: was.turnover_minutes } : {}) });

/** Everyone booked or waiting is told when a public class ahead changes its time, room or coach. */
export const told = (s: Session, now: number) => (s.state === "published" && startOf(s) > now ? s.taken + s.waiting : 0);
export const moved = (s: Session, to: Place) => !samePlace(placeOf(s), to);

type Activity = Setup["activities"][number];
export function qualified(i: Instructor, a: Activity | undefined, club: string, day: string) {
  return !a?.qualification_id || i.qualifications.some((q) => q.qualification_id === a.qualification_id && q.level >= a.qualification_level && (!q.club_id || q.club_id === club) && (!q.expires_on || q.expires_on >= day));
}

const clockMinutes = (text: string) => Number(text.slice(0, 2)) * 60 + Number(text.slice(3, 5));
/** When somebody works at this club on a weekday, as minutes of the day. Nothing at all means that no hours were entered. */
export const hoursAt = (i: Instructor, club: string, weekday: number) => i.hours.filter((h) => h.club_id === club && h.weekday === weekday).map((h) => ({ from: clockMinutes(h.from), to: clockMinutes(h.to) || 1440 }));

/** Everything that keeps each coach, in minutes since 1970. */
export function useOf(t: Timetable) {
  const out = new Map<string, { id?: string; from: number; to: number }[]>();
  const add = (who: string, x: { id?: string; from: number; to: number }) => { const its = out.get(who); if (its) its.push(x); else out.set(who, [x]); };
  for (const s of t.sessions) if (s.state !== "cancelled") for (const x of s.staff) add(x.instructor_id, { id: s.id, from: startOf(s), to: endOf(s) });
  for (const b of t.busy) add(b.instructor_id, { from: minutesOf(b.starts_local), to: minutesOf(b.starts_local) + b.minutes });
  return out;
}

/** Who could take a class: qualified, at work, and with nothing else on. Whoever teaches the same this week stands first. */
export function couldTake(s: Session, t: Timetable, used: ReturnType<typeof useOf>, coaches: Instructor[], activity: Activity | undefined): Instructor[] {
  const from = startOf(s), to = endOf(s), at = from % 1440, weekday = new Date(`${s.on_date}T00:00:00Z`).getUTCDay() || 7;
  const same = new Map<string, number>();
  for (const x of t.sessions) if (x.activity_id === s.activity_id) for (const who of x.staff) same.set(who.instructor_id, (same.get(who.instructor_id) ?? 0) + 1);
  return coaches
    .filter((i) => qualified(i, activity, s.club_id, s.on_date) && !s.staff.some((x) => x.instructor_id === i.id) && (!i.hours.length || hoursAt(i, s.club_id, weekday).some((h) => h.from <= at && h.to >= at + s.minutes)) && !(used.get(i.id) ?? []).some((u) => u.from < to && u.to > from))
    .sort((a, b) => (same.get(b.id) ?? 0) - (same.get(a.id) ?? 0) || a.name.localeCompare(b.name));
}

/** Saves one after the other and says which could not be saved, and why. */
export async function inTurn<T extends { s: Session }>(its: T[], send: (x: T) => Promise<void>, at: (n: number) => void): Promise<Map<string, string>> {
  const bad = new Map<string, string>();
  for (const [n, x] of its.entries()) {
    at(n);
    try { await send(x); } catch (e) {
      bad.set(x.s.id, e instanceof Error ? e.message : "Could not save the change.");
      // Without an answer the next ones would fail as well.
      if (!(e instanceof Failure) || e.status === 0) { for (const rest of its.slice(n + 1)) bad.set(rest.s.id, "Not sent."); break; }
    }
  }
  return bad;
}

/** Wed, Jan 13. The year is said only when it is another one. */
export const nearDay = (day: string, today: string) => `${dayName(day, true)}, ${shortDay(day)}${day.slice(0, 4) === today.slice(0, 4) ? "" : `, ${day.slice(0, 4)}`}`;

/** The classes, with a mark on those whose room is closed at that time. */
export function withClosed(t: Timetable): Session[] {
  const rooms = new Map<string, { from: number; to: number }[]>();
  for (const h of t.holds) rooms.set(h.space_id, [...(rooms.get(h.space_id) ?? []), { from: minutesOf(h.starts_local), to: minutesOf(h.starts_local) + h.minutes }]);
  return rooms.size ? t.sessions.map((s) => s.state !== "cancelled" && s.space_id && rooms.get(s.space_id)?.some((h) => h.from < endOf(s) && h.to > startOf(s)) ? { ...s, closed: true } : s) : t.sessions;
}
