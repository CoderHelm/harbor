import { memo, useMemo, useRef } from "react";
import { trouble } from "./grid";
import { type Held, useMove } from "./move";
import { Link } from "react-router";
import { clock, clockOf, dayOf, endOf, hourOf, localOf, minutesOf, type Place, type RoomNames, type Session, type Timetable } from "./plan";
import { dayName } from "./data";

type Props = {
  days: string[]; timetable: Timetable; rooms: RoomNames; may: (s: Session) => boolean; open?: string;
  onOpen: (s: Session) => void; onMove: (s: Session, to: Place) => void; onEmpty?: (local: string) => void; say: (day: string) => string;
  /** Where a day is shown alone. */ alone: (day: string) => string;
};
type Grip = ReturnType<typeof useMove>["grip"];

/** A week of a whole club. Many classes start in the same hour, so an hour is as tall as what starts in it, and every name can be read. */
export function Hours({ days, timetable: t, rooms, may, open, onOpen, onMove, onEmpty, say, alone }: Props) {
  const body = useRef<HTMLTableSectionElement>(null);
  const cells = useMemo(() => {
    const out = new Map<string, Session[]>();
    for (const s of t.sessions) {
      const key = s.starts_local.slice(0, 13);
      const cell = out.get(key);
      if (cell) cell.push(s); else out.set(key, [s]);
    }
    return out;
  }, [t]);
  const hours = useMemo(() => {
    const used = t.sessions.filter((s) => days.includes(dayOf(s.starts_local))).map((s) => Number(s.starts_local.slice(11, 13)));
    const from = Math.min(8, ...used), to = Math.max(18, ...used);
    return Array.from({ length: to - from + 1 }, (_, n) => from + n);
  }, [t, days]);
  const { held, spoken, grip } = useMove({
    timetable: t, rooms, may, say, drop: onMove,
    under(x, y, h) {
      const cell = document.elementsFromPoint(x, y).find((e): e is HTMLElement => e instanceof HTMLElement && e.dataset.hour !== undefined);
      // The minute stays: a class at half past is still at half past in its new hour.
      return cell && body.current?.contains(cell) ? { ...h.from, start: minutesOf(`${cell.dataset.hour}:00`) + (h.from.start % 60) } : null;
    },
    beside: (p, by) => {
      const n = Math.max(0, Math.min(6, days.indexOf(dayOf(localOf(p.start))) + by));
      return { ...p, start: minutesOf(`${days[n]}T00:00`) + (p.start % 1440) };
    },
  });
  const target = held && localOf(held.to.start).slice(0, 13);
  const today = dayOf(t.now_local);
  return (
    <div className="hours">
      <table aria-label="Week">
        <thead><tr><th scope="col"><span className="hidden">Hour</span></th>{days.map((d) => <th key={d} scope="col" className={d === today ? "now-day" : undefined}><Link to={alone(d)}>{dayName(d, true)} <b>{Number(d.slice(8))}</b></Link></th>)}</tr></thead>
        <tbody ref={body}>{hours.map((h) => (
          <tr key={h}>
            <th scope="row">{hourOf(h)}</th>
            {days.map((d) => {
              const key = `${d}T${String(h).padStart(2, "0")}`;
              return (
                <Cell key={key} at={key} sessions={cells.get(key)} grip={grip} may={may} now={t.now_local} open={open} onOpen={onOpen} onEmpty={onEmpty}
                  held={target === key || cells.get(key)?.some((s) => s.id === held?.session.id || s.id === held?.clash?.with) ? held : null} target={target === key} />
              );
            })}
          </tr>
        ))}</tbody>
      </table>
      <p className="hidden" role="status">{spoken}</p>
    </div>
  );
}

type CellProps = { at: string; sessions?: Session[]; grip: Grip; may: (s: Session) => boolean; now: string; open?: string; held: Held | null; target: boolean; onOpen: (s: Session) => void; onEmpty?: (local: string) => void };

/** Kept apart, so that while something is dragged only the cells it leaves and enters are drawn again. */
const Cell = memo(function Cell({ at, sessions, grip, may, now, open, held, target, onOpen, onEmpty }: CellProps) {
  return (
    <td data-hour={at} className={target ? (held?.clash ? "target no" : "target") : undefined}>
      {onEmpty && <button type="button" className="hours-empty" tabIndex={-1} aria-hidden="true" onClick={() => { if (!grip.wasDrag()) onEmpty(`${at}:00`); }} />}
      {sessions?.map((s) => <Block key={s.id} s={s} grip={grip} may={may} past={endOf(s) <= minutesOf(now)} look={held?.session.id === s.id ? "lifted" : held?.clash?.with === s.id ? "clashing" : open === s.id ? "open" : ""} onOpen={onOpen} />)}
      {target && held && (
        <div className="landing" aria-hidden="true">
          <b>{held.session.name}</b><span>{clock(held.to.start % 1440)}, {held.to.minutes} min</span>
          {held.clash ? <span className="problem">{held.clash.says}. {held.clash.next}</span> : <span>Free</span>}
        </div>
      )}
    </td>
  );
}, (a, b) => a.sessions === b.sessions && a.held === b.held && a.target === b.target && a.open === b.open && a.now === b.now && a.at === b.at);

function Block({ s, grip, may, past, look, onOpen }: { s: Session; grip: Grip; may: (s: Session) => boolean; past: boolean; look: string; onOpen: (s: Session) => void }) {
  const wrong = trouble(s);
  return (
    <button type="button" data-session={s.id} title={s.name} className={`block ${s.state} ${past ? "past" : ""} ${look}`} aria-keyshortcuts={may(s) ? "M" : undefined}
      onPointerDown={(e) => grip.down(e, s)} onKeyDown={(e) => grip.key(e, s)} onClick={() => { if (!grip.wasDrag()) onOpen(s); }}>
      <b>{s.name}</b>
      <span>{clockOf(s.starts_local)}{s.state === "cancelled" ? "" : `, ${s.state === "planned" ? "planned" : `${s.taken}\u00a0of\u00a0${s.capacity}`}`}</span>
      {wrong ? <span className="problem">{wrong}</span> : s.staff[0] && <span>{s.staff[0].name}</span>}
      {s.waiting > 0 && <span>{s.waiting} waiting</span>}
    </button>
  );
}
