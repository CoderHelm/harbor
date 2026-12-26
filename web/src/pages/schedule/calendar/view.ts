import { useCallback, useEffect, useMemo } from "react";
import { useSearchParams } from "react-router";
import { type Session, startOf } from "../plan";

export const views = ["day", "week", "month", "list"] as const;
export type View = (typeof views)[number];
export const sides = ["room", "coach", "time", "club"] as const;
/** What the columns of a day and the rows of a week are. Many clubs only for one day. */
export type Side = (typeof sides)[number];
/** Pixels for a minute: an hour, half an hour, or a quarter to a line. */
export const zooms = [1, 1.6, 2.6] as const;
export const lineMinutes = [60, 30, 15] as const;
export const troubles = { cover: "Needs cover", coach: "No coach", closed: "Room closed", planned: "Not published", waiting: "Has a wait list", full: "Full", cancelled: "Cancelled" } as const;
export type Trouble = keyof typeof troubles;
/** After a number: 1 needs cover, 5 need cover. */
export const counted = (what: Trouble, n: number) => (what === "cover" && n !== 1 ? "need cover" : what === "closed" ? "in a closed room" : troubles[what].toLowerCase());

export function has(s: Session, what: Trouble): boolean {
  if (what === "cancelled") return s.state === "cancelled";
  if (s.state === "cancelled") return false;
  switch (what) {
    case "cover": return s.staff.some((x) => x.cover_id || x.away);
    case "coach": return s.needs_coach && !s.staff.length;
    case "closed": return s.closed === true;
    case "planned": return s.state === "planned";
    case "waiting": return s.waiting > 0;
    case "full": return s.taken >= s.capacity;
  }
}

const KEPT = "harbor-calendar";
const kept = ["sort", "view", "by", "zoom", "kind", "rows", "empty"];
const list = (text: string | null) => (text ? text.split(",") : []);
const one = <T extends string, O extends T | undefined>(all: readonly T[], text: string | null, other: O): T | O => all.find((x) => x === text) ?? other;

/** Everything about the calendar that is chosen stands in the address. How somebody likes to look at it is also kept on this device. */
export function useView(today: string) {
  const [query, setQuery] = useSearchParams();
  const before = useMemo(() => new URLSearchParams(localStorage.getItem(KEPT) ?? ""), []);
  const read = (name: string) => query.get(name) ?? before.get(name);
  const text = query.toString();
  useEffect(() => {
    const keep = new URLSearchParams([...query].filter(([name]) => kept.includes(name)));
    if (keep.size) localStorage.setItem(KEPT, keep.toString());
  }, [text]);
  const set = useCallback((next: Record<string, string | string[] | undefined>) => setQuery((q) => {
    for (const [name, value] of Object.entries(next)) {
      const v = Array.isArray(value) ? value.join(",") : value;
      // Emptied by hand is kept as empty, or the one from before would come back.
      if (v || (v === "" && kept.includes(name))) q.set(name, v); else q.delete(name);
    }
    return q;
  }, { replace: true }), [setQuery]);
  return {
    day: query.get("day") ?? today, view: one(views, read("view"), "week"), by: one(sides, read("by"), "room"), zoom: Math.min(2, Math.max(0, Number(read("zoom") ?? 1) || 0)),
    kinds: list(read("kind")), rooms: list(query.get("room")), coaches: list(query.get("coach")), shows: list(query.get("show")).filter((x): x is Trouble => x in troubles), search: query.get("q") ?? "", sort: read("sort") || "when",
    lines: one(["one", "two"] as const, read("rows"), undefined), busyOnly: read("empty") === "no", free: query.get("free") ? Number(query.get("free")) : undefined, covers: query.get("cover") === "yes",
    crew: one(Object.keys(crews) as Crew[], query.get("who"), undefined),
    open: query.get("class") ?? undefined, set,
  };
}
export type Chosen = ReturnType<typeof useView>;

export function matching(sessions: Session[], v: Chosen) {
  const words = v.search.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length && !v.kinds.length && !v.rooms.length && !v.coaches.length && !v.shows.length) return sessions;
  return sessions.filter((s) => (!v.kinds.length || v.kinds.includes(s.group_id)) && (!v.rooms.length || v.rooms.includes(s.space_id ?? "")) && (!v.coaches.length || s.staff.some((x) => v.coaches.includes(x.instructor_id)))
    && (!v.shows.length || v.shows.some((t) => has(s, t))) && words.every((w) => [s.name, s.space, ...s.staff.map((x) => x.name)].some((t) => t?.toLowerCase().includes(w))));
}

/** Whom a day of coaches shows. */
export const crews = { teaching: "Teaching", free: "Free", away: "Away" } as const;
export type Crew = keyof typeof crews;

export const byStart = (a: Session, b: Session) => startOf(a) - startOf(b) || a.name.localeCompare(b.name);
