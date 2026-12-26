import { type CSSProperties, type KeyboardEvent, memo, type MouseEvent, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Menu } from "../../../ui";
import type { Instructor } from "../data";
import { clock, dayOf, hourOf, minutesOf, type Session, startOf, type Timetable, weekday } from "../plan";
import { isPast, type Kinds, people, said, wrongWith } from "./block";
import { type At, type Handling, type Surface, useHands } from "./hands";
import { hoursAt } from "./plans";
import { lineMinutes } from "./view";

export type CoachRow = { key: string; name: string; sub: string; coach?: Instructor; sessions: Session[]; busy: Timetable["busy"] };
export const isNobody = (key: string) => key.startsWith("nobody");
const SIDE = 200, HEAD = 40, ROW = 44;
/** Pixels for a minute: half an hour is wide enough for a short name. */
const wides = [1.6, 2.2, 3] as const;

type Props = { label: string; day: string; rows: CoachRow[]; club: string; hours: [number, number]; zoom: number; now: string; kinds: Kinds; open?: string; chosen: Set<string>; /** The minute of the day somebody is looked for. */ free?: number; handling: Handling; onPress: (id: string, e: MouseEvent) => void; onFree: (minute: number) => void; /** Somebody cannot teach. */ onAway?: (c: Instructor) => void };

/** A day of many coaches: a row each, with time along the top. What is light is time they work and have nothing on. */
export function CoachRows({ label, day, rows, club, hours: [from, to], zoom, now, kinds, open, chosen, free, handling, onPress, onFree, onAway }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0), [[top, end], setSeen] = useState([0, 40]), [stop, setStop] = useState<string>();
  const px = Math.max(wides[zoom]!, (width - SIDE) / ((to - from) * 60)), wide = (to - from) * 60 * px, base = minutesOf(`${day}T00:00`), left = (at: number) => SIDE + (at - from * 60) * px;
  const look = useCallback(() => { const el = box.current!, a = Math.max(0, Math.floor(el.scrollTop / ROW / 5) * 5 - 5), b = a + Math.ceil(el.clientHeight / ROW / 5) * 5 + 15; setSeen((was) => (was[0] === a && was[1] === b ? was : [a, b])); }, []);
  useLayoutEffect(() => { const el = box.current!, watch = new ResizeObserver(() => { setWidth(el.clientWidth); look(); }); watch.observe(el); setWidth(el.clientWidth); look(); return () => watch.disconnect(); }, [look]);
  const today = dayOf(now) === day, nowAt = minutesOf(now) % 1440;
  const opened = useRef(false);
  useLayoutEffect(() => { if (!width || opened.current) return; opened.current = true; if (today) box.current!.scrollLeft = (nowAt - from * 60 - 60) * px; }, [width]);

  const part = lineMinutes[zoom] === 15 ? 5 : 15, snap = (m: number) => Math.round(m / part) * part, minute = (x: number) => (x - SIDE) / px + from * 60, rowAt = (y: number) => Math.floor((y - HEAD) / ROW);
  // Rows of classes without anybody have a key of their own that is no coach.
  /** The class goes from the coach it was taken from to the one it is put on. */
  const swap = (staff: string[], was: string, next: string) => { const its = staff.filter((x) => x !== was && x !== next); return isNobody(next) ? its : [next, ...its]; };
  const surface: Surface = {
    edge: "right",
    at: (x, y, take) => {
      if (take.kind === "draw") { const a = minute(take.x), b = minute(x), start = snap(Math.min(a, b)); return { key: take.from.key, place: { ...take.from.place, start: base + start, minutes: Math.max(15, snap(Math.max(a, b)) - start) } }; }
      const p = take.from.place;
      if (take.kind === "edge") return { key: take.from.key, place: { ...p, minutes: Math.max(5, snap(minute(x)) - (p.start % 1440)) } };
      const row = rows[Math.min(rows.length - 1, Math.max(0, rowAt(y)))]!, start = Math.min(Math.max(snap(minute(x - take.grab.x)), from * 60), to * 60 - p.minutes);
      return { key: row.key, place: { ...p, start: base + start, staff: row.key === take.from.key ? p.staff : swap(p.staff, take.from.key, row.key) } };
    },
    area: ({ place, key }) => { const n = rows.findIndex((r) => r.key === key); return n < 0 ? null : { left: left(place.start % 1440), top: HEAD + n * ROW + 3, width: place.minutes * px, height: ROW - 6 }; },
    step: (at, k, longer) => {
      const along = k === "ArrowLeft" ? -5 : k === "ArrowRight" ? 5 : 0, p = at.place;
      if (longer) return along ? { ...at, place: { ...p, minutes: Math.max(5, p.minutes + along) } } : null;
      if (along) { const start = p.start % 1440 + along; return start < 0 || start + p.minutes > 1440 ? null : { ...at, place: { ...p, start: p.start + along } }; }
      const next = rows[rows.findIndex((r) => r.key === at.key) + (k === "ArrowUp" ? -1 : 1)];
      return next ? { key: next.key, place: { ...p, staff: swap(p.staff, at.key, next.key) } } : null;
    },
    begin: (x, y): At | null => { const row = rows[rowAt(y)]; return x < SIDE || y < HEAD || !row ? null : { key: row.key, place: { start: base + snap(minute(x)), minutes: 15, space_id: null, staff: isNobody(row.key) ? [] : [row.key] } }; },
  };
  const hands = useHands(box, surface, handling);

  const keys = (e: KeyboardEvent) => {
    if (hands.key(e)) return;
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-id]"), n = rows.findIndex((r) => r.key === el?.dataset.of), way = { ArrowLeft: [0, -1], ArrowRight: [0, 1], ArrowUp: [-1, 0], ArrowDown: [1, 0] }[e.key];
    if (!el || !way || n < 0 || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    e.preventDefault();
    const its = rows[n]!.sessions, at = its.findIndex((s) => s.id === el.dataset.id);
    let row = n, next = way[1] ? its[at + way[1]] : undefined;
    if (way[0]) while (!next && rows[(row += way[0])]) next = rows[row]!.sessions[0];
    if (!next) return;
    const view = box.current!, y = row * ROW, x = left(startOf(next) % 1440);
    if (y < view.scrollTop) view.scrollTop = y; else if (y + ROW > view.scrollTop + view.clientHeight - HEAD) view.scrollTop = y + ROW - view.clientHeight + HEAD;
    if (x < view.scrollLeft + SIDE) view.scrollLeft = x - SIDE - 24; else if (x > view.scrollLeft + view.clientWidth - 120) view.scrollLeft = x - view.clientWidth + 240;
    look(); setStop(next.id); wants.current = `[data-id="${next.id}"][data-of="${rows[row]!.key}"]`;
  };
  const wants = useRef<string>(undefined);
  useLayoutEffect(() => { const el = wants.current && box.current!.querySelector<HTMLElement>(wants.current); if (el) { wants.current = undefined; el.focus({ preventScroll: true }); } });
  const shown = rows.slice(top, end), first = shown.some((r) => r.sessions.some((s) => s.id === stop)) ? stop : shown.flatMap((r) => r.sessions)[0]?.id;
  const press = (e: MouseEvent) => { if (hands.wasDrag()) return; const id = (e.target as HTMLElement).closest<HTMLElement>("[data-id]")?.dataset.id; if (id) { setStop(id); onPress(id, e); } };
  const ofDay = useMemo(() => weekday(day), [day]);
  return (
    <div className="cal-coaches" ref={box} onScroll={look} onPointerDown={hands.down} onClick={press} onKeyDown={keys}>
      <p className="hidden" role="status">{hands.spoken}</p>
      <div role="table" aria-label={label} aria-rowcount={rows.length + 1} style={{ width: SIDE + wide, height: HEAD + rows.length * ROW, "--hour-at": `${60 * px}px`, "--now-at": today ? `${left(nowAt) - SIDE}px` : undefined, "--free-at": free === undefined ? undefined : `${left(free) - SIDE}px` } as CSSProperties}>
        <div role="row" aria-rowindex={1} className="cal-coach-heads" style={{ height: HEAD }}>
          <span role="columnheader" style={{ width: SIDE }}>Coach</span>
          <div role="columnheader" aria-label="Time">{Array.from({ length: to - from }, (_, n) => <button type="button" key={n} aria-pressed={free === (from + n) * 60} aria-label={`Who is free at ${hourOf(from + n)}`} title={`Who is free at ${hourOf(from + n)}`} style={{ width: 60 * px }} onClick={() => onFree((from + n) * 60)}>{hourOf(from + n)}</button>)}</div>
        </div>
        {shown.map((r, n) => <OneCoach key={r.key} r={r} n={top + n} day={ofDay} club={club} from={from} to={to} px={px} at={minutesOf(now)} kinds={kinds} open={r.sessions.some((s) => s.id === open) ? open : undefined} stop={r.sessions.some((s) => s.id === first) ? first : undefined} chosen={r.sessions.some((s) => chosen.has(s.id)) ? chosen : undefined} onAway={onAway} />)}
        <div className="cal-ghost" ref={hands.ghost} hidden><b /><em /></div>
      </div>
    </div>
  );
}

const OneCoach = memo(function OneCoach({ r, n, day, club, from, to, px, at, kinds, open, stop, chosen, onAway }: { r: CoachRow; n: number; day: number; club: string; from: number; to: number; px: number; at: number; kinds: Kinds; open?: string; stop?: string; chosen?: Set<string>; onAway?: (c: Instructor) => void }) {
  const left = (m: number) => (Math.min(Math.max(m, from * 60), to * 60) - from * 60) * px, works = r.coach ? hoursAt(r.coach, club, day) : [];
  return (
    <div role="row" aria-rowindex={n + 2} className="cal-coach" style={{ top: HEAD + n * ROW, height: ROW }}>
      <div role="rowheader" style={{ width: SIDE }}>{r.coach && onAway ? <Menu words={<b title={r.name}>{r.name}</b>} look="cal-name" end={false} items={[{ name: "Mark as away", do: () => onAway(r.coach!) }, { name: "Open their page", to: `/coaches/${r.key}` }]} /> : <b title={r.name}>{r.name}</b>}<span>{r.sub}</span></div>
      <div role="cell">
        {r.coach && r.coach.hours.length > 0 && <i className="cal-off" title={`${r.name} does not work then`} />}
        {works.map((h) => <i key={h.from} className="cal-works" style={{ left: left(h.from), width: left(h.to) - left(h.from) }} title={`Works ${clock(h.from)} to ${clock(h.to % 1440)}`} />)}
        {r.busy.map((b) => { const a = minutesOf(b.starts_local) % 1440; return <span key={b.starts_local} className="cal-hold away" style={{ left: left(a), width: left(a + b.minutes) - left(a) }} title={b.club ? `At ${b.club}` : "Away"}>{b.club ?? "Away"}</span>; })}
        {r.sessions.map((s) => {
          const over = isPast(s, at), wrong = over || s.state === "cancelled" ? null : wrongWith(s), start = startOf(s) % 1440, width = s.minutes * px - 2;
          return (
            <button key={s.id} type="button" data-id={s.id} data-of={r.key} tabIndex={stop === s.id ? 0 : -1} aria-description={said(s, kinds)} aria-current={open === s.id || undefined} aria-pressed={chosen?.has(s.id) || undefined} style={{ left: left(start) + 1, width }}
              className={`cal-bar kind-${kinds.get(s.group_id)?.color ?? 0} ${s.state}${over ? " past" : ""}${wrong ? " needs" : ""}`}>
              <b>{s.name}</b><span>{wrong ? <em>{wrong}</em> : width > 130 ? [s.space ?? "No room", people(s)].filter(Boolean).join(", ") : s.space ?? "No room"}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
});

/** From when to when somebody has nothing on, around a minute of a day. Null when they are not free then. */
export function freeUntil(r: CoachRow, club: string, day: string, minute: number): number | null {
  if (!r.coach) return null;
  const works = hoursAt(r.coach, club, weekday(day)).find((h) => h.from <= minute && h.to > minute);
  if (r.coach.hours.length && !works) return null;
  let until = works?.to ?? 1440;
  for (const [a, b] of [...r.sessions.filter((s) => s.state !== "cancelled").map((s) => [startOf(s) % 1440, s.minutes] as const), ...r.busy.map((x) => [minutesOf(x.starts_local) % 1440, x.minutes] as const)]) {
    if (a <= minute && a + b > minute) return null;
    if (a > minute) until = Math.min(until, a);
  }
  return until;
}
