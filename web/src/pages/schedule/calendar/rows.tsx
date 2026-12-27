import { useLayoutEffect, useMemo, useRef } from "react";
import type { List } from "../../../lists";
import { type Col, type Selected, Table, useLayout } from "../../../ui/table";
import { clockOf, dayOf, endOf, minutesOf, type Session, startOf } from "../plan";
import { coachOf, type Kinds, wrongWith } from "./block";
import { nearDay } from "./plans";
import { byStart, has } from "./view";

const status = (s: Session, now: string) => (s.state === "cancelled" ? "Cancelled" : endOf(s) <= minutesOf(now) ? "Over" : s.starts_local <= now ? "On now" : [wrongWith(s), s.state === "planned" && (wrongWith(s) ? "not published" : "Not published")].filter(Boolean).join(", ") || (has(s, "full") ? "Full" : "Open"));
/** What each column is sorted by. */
const by: Record<string, (s: Session, kinds: Kinds, now: string) => string | number> = { when: startOf, name: (s) => s.name, kind: (s, kinds) => kinds.get(s.group_id)?.name ?? "", room: (s) => s.space ?? "", coach: coachOf, booked: (s) => s.taken / Math.max(1, s.capacity), waiting: (s) => s.waiting, status: (s, _, now) => status(s, now) };

export function useClassColumns(kinds: Kinds, now: string) {
  const columns = useMemo((): Col<Session>[] => [
    { key: "when", name: "When", width: 170, sort: "when", cell: (s) => `${nearDay(dayOf(s.starts_local), dayOf(now))}, ${clockOf(s.starts_local)}` }, { key: "minutes", name: "Minutes", width: 90, right: true, off: true, cell: (s) => s.minutes },
    { key: "kind", name: "Class type", width: 130, sort: "kind", cell: (s) => kinds.get(s.group_id)?.name }, { key: "room", name: "Room", width: 170, sort: "room", cell: (s) => s.space ?? "No room" }, { key: "coach", name: "Coach", width: 170, sort: "coach", cell: (s) => coachOf(s) },
    { key: "booked", name: "Booked", width: 100, right: true, sort: "booked", cell: (s) => (s.state === "cancelled" ? null : `${s.taken}/${s.capacity}`) }, { key: "waiting", name: "Waiting", width: 100, right: true, sort: "waiting", cell: (s) => s.waiting || null },
    { key: "status", name: "Status", width: 180, sort: "status", cell: (s) => { const w = status(s, now), wrong = s.state === "cancelled" ? null : wrongWith(s); return <span className={wrong && w.startsWith(wrong) ? "cal-bad" : w === "Open" ? undefined : "quiet"}>{w}</span>; } },
  ], [kinds, now]);
  return { columns, ...useLayout("calendar", columns) };
}

/** The classes of a week as a table, to sort, to choose and to read down. */
export function ClassRows({ label, sessions, now, kinds, look, sort, chosen, choose, open, onSort, onOpen }: { label: string; sessions: Session[]; now: string; kinds: Kinds; look: ReturnType<typeof useClassColumns>; sort: string; chosen: Set<string>; choose?: (ids: Set<string>) => void; open?: string; onSort: (sort: string) => void; onOpen: (id: string) => void }) {
  const box = useRef<HTMLDivElement>(null), down = sort.startsWith("-"), key = down ? sort.slice(1) : sort;
  const rows = useMemo(() => {
    const of = by[key] ?? startOf;
    return sessions.toSorted((a, b) => { const x = of(a, kinds, now), y = of(b, kinds, now); return (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y))) * (down ? -1 : 1) || byStart(a, b); });
  }, [sessions, key, down, kinds, now]);
  const list: List<Session> = useMemo(() => ({ row: (n: number) => rows[n], need: () => undefined, total: { count: rows.length, exact: true }, sums: undefined, adding: undefined, add: () => undefined, markAt: () => undefined, placeOf: async () => 0, answers: sort, ready: true, busy: false, error: undefined, again: () => undefined, loaded: () => rows }), [rows, sort]);
  // A week that has begun opens at what is on now.
  useLayoutEffect(() => { const el = box.current!.querySelector<HTMLElement>("[role=grid]"), n = rows.findIndex((s) => endOf(s) > minutesOf(now)); if (el && key === "when" && !down && n > 0) el.scrollTop = n * 36; }, []);
  const select = (next: Selected) => choose!("all" in next ? new Set(rows.filter((r) => !next.except.has(r.id)).map((r) => r.id)) : next.ids);
  return (
    <div className="table-box" ref={box}>
      <Table label={label} list={list} first={{ name: "Class", width: 220, sort: "name", cell: (s) => s.name }} columns={look.shown} layout={look.layout} onLayout={look.set} sort={sort} onSort={onSort} selected={choose && { ids: chosen }} onSelected={choose && select} current={open} onOpen={(s) => onOpen(s.id)} to={(s) => `/schedule?view=day&day=${dayOf(s.starts_local)}&class=${s.id}`} />
    </div>
  );
}
