import { type CSSProperties, memo, type ReactNode, useCallback, useMemo, useRef } from "react";
import type { Schemas } from "../../api";
import { type Held, useMove } from "./move";
import { clock, clockOf, dayOf, edges, endOf, heldBy, hourOf, hoursOf, elsewhere, lanes, localOf, minutesOf, type Elsewhere, type Place, plainClock, type RoomNames, type Session, startOf, type Timetable } from "./plan";

/** One column: a day, and when the grid is about rooms or coaches, which one. */
export type Column = { key: string; head: ReactNode; label: string; day: string; space?: string | null; coach?: string };
type Hold = Schemas["Hold"];
type Grip = ReturnType<typeof useMove>["grip"];

type Props = {
  columns: Column[];
  /** The heads are links. */
  linked?: boolean;
  timetable: Timetable;
  rooms: RoomNames;
  may: (s: Session) => boolean;
  open?: string;
  onOpen: (s: Session) => void;
  onMove: (s: Session, to: Place) => void;
  /** An empty time was pressed. */
  onEmpty?: (at: { local: string; space?: string | null; coach?: string }) => void;
  onHold: (h: Hold) => void;
  say: (day: string) => string;
};

/** How tall a minute is. */
const TALL = 1.6;
const px = (minutes: number) => minutes * TALL;

/** Sessions in columns, drawn to scale. They are moved and made longer with the pointer or with the keys. */
export function Grid({ columns, linked, timetable: t, rooms, may, open, onOpen, onMove, onEmpty, onHold, say }: Props) {
  const body = useRef<HTMLDivElement>(null);
  const others = useMemo(() => elsewhere(t, rooms), [t, rooms]);
  const inside = useMemo(() => columns.map((c) => ({
    others: (c.space ? others.get(c.space) ?? [] : []).filter((x) => dayOf(x.starts_local) === c.day),
    sessions: t.sessions.filter((s) => dayOf(s.starts_local) === c.day && (c.space === undefined || (s.space_id ?? null) === c.space) && (!c.coach || s.staff.some((x) => x.instructor_id === c.coach))),
    holds: t.holds.filter((h) => dayOf(h.starts_local) === c.day && (c.space === undefined ? false : h.space_id === c.space)),
  })), [columns, t, others]);
  const [from, to] = useMemo(() => hoursOf(inside.flatMap((c) => [
    ...c.sessions.map((s) => ({ start: startOf(s), minutes: s.minutes })),
    ...[...c.holds, ...c.others].map((h) => ({ start: minutesOf(h.starts_local), minutes: h.minutes })),
  ])), [inside]);

  const into = (place: Place, c: Column, session: Session): Place => ({
    ...place,
    start: minutesOf(`${c.day}T00:00`) + (place.start % 1440),
    space_id: c.space === undefined ? place.space_id : c.space,
    staff: c.coach && !place.staff.includes(c.coach) ? [c.coach, ...place.staff.filter((x) => !columns.some((k) => k.coach === x) && session.staff.find((s) => s.instructor_id === x)?.role === "assistant")] : place.staff,
  });
  const columnOf = (p: Place) => columns.findIndex((c) => c.day === dayOf(localOf(p.start)) && (c.space === undefined || c.space === p.space_id) && (!c.coach || p.staff.includes(c.coach)));
  const { held, spoken, grip } = useMove({
    timetable: t, rooms, may, say, drop: onMove,
    under(x, y, h, grab) {
      const box = body.current?.getBoundingClientRect();
      if (!box) return null;
      const minute = (at: number) => Math.round((at - box.top) / TALL / 5) * 5 + from * 60;
      if (h.by === "edge") return { ...h.from, minutes: Math.max(10, minute(y) - (h.from.start % 1440)) };
      const tracks = [...body.current!.querySelectorAll<HTMLElement>("[data-column]")];
      const n = tracks.findIndex((e) => { const r = e.getBoundingClientRect(); return x >= r.left && x < r.right; });
      const start = Math.max(0, Math.min(1440 - h.from.minutes, minute(y - grab)));
      const day = Math.floor(h.to.start / 1440) * 1440;
      const place = { ...h.from, start: day + start };
      const c = columns[n];
      return c ? into(place, c, h.session) : { ...h.to, start: day + start };
    },
    beside(p, by) {
      const c = columns[Math.max(0, Math.min(columns.length - 1, columnOf(p) + by))];
      return c ? into(p, c, t.sessions.find((s) => s.id === held?.session.id)!) : p;
    },
  });
  const other = useCallback((x: Elsewhere) => { const s = t.sessions.find((s) => s.id === x.id); if (x.hold) onHold(x.hold); else if (s) onOpen(s); }, [t, onHold, onOpen]);
  const target = held ? columnOf(held.to) : -1;
  const now = minutesOf(t.now_local) % 1440;
  const today = dayOf(t.now_local);

  return (
    <div className="tt" style={{ "--columns": columns.length, "--tall": `${px((to - from) * 60)}px`, "--hour": `${px(60)}px` } as CSSProperties}>
      <div className="tt-heads" aria-hidden={!linked || undefined}><span />{columns.map((c) => <div key={c.key} className={c.day === today && columns.some((x) => x.day !== c.day) ? "today" : ""}>{c.head}</div>)}</div>
      <div className="tt-body" ref={body}>
        <div className="tt-hours" aria-hidden="true">{Array.from({ length: to - from }, (_, n) => <span key={n} style={{ top: px(n * 60) }}>{hourOf(from + n)}</span>)}</div>
        {columns.map((c, n) => (
          <section key={c.key} data-column aria-label={c.label} className="tt-column">
            {onEmpty && <button type="button" className="tt-empty" tabIndex={-1} aria-label={`Add to ${c.label}`} onClick={(e) => {
              if (grip.wasDrag()) return;
              const minutes = Math.floor((e.clientY - e.currentTarget.getBoundingClientRect().top) / TALL / 30) * 30 + from * 60;
              onEmpty({ local: `${c.day}T${plainClock(minutes)}`, space: c.space, coach: c.coach });
            }} />}
            <Blocks sessions={inside[n]!.sessions} holds={inside[n]!.holds} others={inside[n]!.others} from={from} grip={grip} may={may} lifted={held?.session.id} clashing={held?.clash?.with ?? undefined} open={open} now={t.now_local} rooms={c.space === undefined} onOpen={onOpen} onHold={onHold} onOther={other} />
            {held && target === n && <Ghost held={held} from={from} />}
            {c.day === today && now >= from * 60 && now < to * 60 && <i className="tt-now" style={{ top: px(now - from * 60) }} />}
          </section>
        ))}
      </div>
      {/* The words follow the block, so what is in the way is read where the eye already is. */}
      {held && target >= 0 && (
        <p className={`tt-says ${held.clash ? "no" : ""}`} style={{ top: px((held.to.start % 1440) + held.to.minutes - from * 60) + 8, "--at": target } as CSSProperties} aria-hidden="true">
          <strong>{held.clash ? held.clash.says : `${clock(held.to.start % 1440)} to ${clock((held.to.start % 1440) + held.to.minutes)}`}</strong>
          {held.clash && <span>{held.clash.next}</span>}
        </p>
      )}
      <p className="hidden" role="status">{spoken}</p>
    </div>
  );
}

/** What a block says in its second line, worst first. */
export function trouble(s: Session): string | null {
  if (s.state === "cancelled") return "Cancelled";
  if (s.needs_coach && !s.staff.length) return "No coach";
  if (s.staff.some((x) => x.cover_id || x.away)) return "Needs cover";
  return null;
}
export const places = (s: Session) => `${s.taken} of ${s.capacity}${s.waiting ? `, ${s.waiting} waiting` : ""}`;

type BlocksProps = { sessions: Session[]; holds: Hold[]; others: Elsewhere[]; from: number; grip: Grip; may: (s: Session) => boolean; lifted?: string; clashing?: string; open?: string; now: string; rooms: boolean; onOpen: (s: Session) => void; onHold: (h: Hold) => void; onOther: (x: Elsewhere) => void };

/** Kept apart, so that while something is dragged only the ghost is drawn again. */
const Blocks = memo(function Blocks({ sessions, holds, others, from, grip, may, lifted, clashing, open, now, rooms, onOpen, onHold, onOther }: BlocksProps) {
  const lane = useMemo(() => lanes([...sessions, ...holds, ...others] as (Session | Hold | Elsewhere)[], (x) => minutesOf(x.starts_local) - (rooms ? 0 : x.setup_minutes), (x) => minutesOf(x.starts_local) + x.minutes + (rooms ? 0 : x.turnover_minutes)), [sessions, holds, others, rooms]);
  const box = (x: Session | Hold | Elsewhere): CSSProperties => {
    const l = lane.get(x)!;
    return { top: px((minutesOf(x.starts_local) % 1440) - from * 60), height: px(x.minutes) - 2, left: `calc(${(100 * l.lane) / l.of}% + 2px)`, width: `calc(${100 / l.of}% - 4px)` };
  };
  const around = (x: Session | Hold | Elsewhere, name: string) => (rooms ? [] : edges(x, name)).filter((e) => e.to > from * 60 && e.from < 1440).map((e) => {
    const { left, width } = box(x), top = Math.max(0, px(e.from - from * 60));
    return <i key={`${x.id} ${e.key}`} className="tt-around" title={e.says} style={{ left, width, top, height: px(Math.min(1440, e.to) - from * 60) - top }} />;
  });
  return (
    <>
      {holds.map((h) => around(h, h.title))}
      {others.map((x) => around(x, x.name))}
      {sessions.map((s) => s.state !== "cancelled" && around(s, s.name))}
      {holds.map((h) => (
        <button type="button" key={h.id} className="tt-hold" title={heldBy(h)} style={box(h)} onClick={() => onHold(h)}><b>{heldBy(h)}</b><span>{h.kind_name}</span></button>
      ))}
      {others.map((x) => <button type="button" key={x.id} className="tt-hold tt-other" title={`${x.room}: ${x.name}`} style={box(x)} onClick={() => onOther(x)}><b>{x.room}</b><span>{x.name}</span></button>)}
      {sessions.map((s) => {
        const wrong = trouble(s);
        const past = endOf(s) <= minutesOf(now);
        const last = wrong ? <span className="problem">{wrong}</span> : rooms ? <span>{s.space ?? "No room"}</span> : s.staff[0] && <span>{s.staff[0].name}</span>;
        const at = clockOf(s.starts_local);
        return (
          <div key={s.id} data-session={s.id} style={box(s)} className={`tt-block ${s.state} ${past ? "past" : ""} ${s.minutes < 30 ? "tiny" : s.minutes < 35 ? "short" : s.minutes < 45 ? "" : "long"} ${lifted === s.id ? "lifted" : ""} ${clashing === s.id ? "clashing" : ""} ${open === s.id ? "open" : ""}`}>
            <button type="button" title={[s.name, at, last && (wrong ?? (rooms ? s.space ?? "No room" : s.staff[0]!.name))].filter(Boolean).join(", ")} aria-keyshortcuts={may(s) ? "M" : undefined} onPointerDown={(e) => grip.down(e, s)} onKeyDown={(e) => grip.key(e, s)} onClick={() => { if (!grip.wasDrag()) onOpen(s); }}>
              <b>{s.name}</b>
              {/* Only whole lines: as many as the length of the class has room for, what is wrong first. */}
              {wrong && last}
              {!(wrong && s.minutes < 45) && <span>{at}{s.state === "planned" ? <i className="if-wide">, planned</i> : `, ${s.taken}/${s.capacity}`}</span>}
              {!wrong && s.minutes >= 45 && last}
              {s.minutes >= 60 && s.waiting > 0 && <span>{s.waiting} waiting</span>}
            </button>
            {may(s) && <i className="tt-edge" onPointerDown={(e) => grip.down(e, s, true)} aria-hidden="true" />}
          </div>
        );
      })}
    </>
  );
});

function Ghost({ held, from }: { held: Held; from: number }) {
  return <div className={`tt-ghost ${held.clash ? "no" : ""}`} style={{ top: px((held.to.start % 1440) - from * 60), height: px(held.to.minutes) - 2 }} aria-hidden="true"><b>{held.session.name}</b></div>;
}
