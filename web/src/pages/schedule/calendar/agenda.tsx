import { many } from "../../../format";
import { type TouchEvent, useLayoutEffect, useMemo, useRef } from "react";
import { clock, clockOf, dayOf, minutesOf, type Session, shift, week } from "../plan";
import { dayName, longDay } from "../data";
import { grouped } from "./layout";
import { coachOf, isPast, type Kinds, wrongWith } from "./block";

/** A day as a list by hour, made for a phone. A swipe to the side goes to the next day. */
export function Agenda({ day, sessions, now, kinds, open, counts, onDay, onOpen }: { day: string; sessions: Session[]; now: string; kinds: Kinds; open?: string; /** Classes on each day of the week. */ counts: Map<string, number>; onDay: (day: string) => void; onOpen: (id: string) => void }) {
  const from = useRef<{ x: number; y: number }>(undefined), list = useRef<HTMLDivElement>(null);
  const hours = useMemo(() => [...grouped(sessions, (s) => Math.floor((minutesOf(s.starts_local) % 1440) / 60))], [sessions]);
  const at = minutesOf(now), today = dayOf(now);
  // Today opens at what is on now.
  useLayoutEffect(() => {
    const el = list.current!, next = day === today ? sessions.find((s) => !isPast(s, at)) : undefined;
    el.scrollTop = next ? el.querySelector<HTMLElement>(`[data-id="${next.id}"]`)!.offsetTop - 30 : 0;
  }, [day, hours.length]);
  const end = (e: TouchEvent) => {
    const a = from.current, b = e.changedTouches[0];
    from.current = undefined;
    if (!a || !b) return;
    const x = b.clientX - a.x;
    if (Math.abs(x) > 56 && Math.abs(x) > 2 * Math.abs(b.clientY - a.y)) onDay(shift(day, x < 0 ? 1 : -1));
  };
  return (
    <div className="cal-agenda">
      <ol className="cal-days">{week(day).map((d) => (
        <li key={d}><button type="button" aria-current={d === day ? "date" : undefined} aria-description={`${longDay(d)}, ${many(counts.get(d) ?? 0, "class", "classes")}`} className={d === today ? "now-day" : undefined} onClick={() => onDay(d)}><span>{dayName(d, true).slice(0, 3)}</span> <b>{Number(d.slice(8))}</b></button></li>
      ))}</ol>
      <div className="cal-list" ref={list} onTouchStart={(e) => { const t = e.touches[0]; from.current = e.touches.length === 1 && t ? { x: t.clientX, y: t.clientY } : undefined; }} onTouchEnd={end}>
        {!hours.length && <p className="cal-none">No classes</p>}
        {hours.map(([h, all]) => (
          <section key={h} data-hour={h} aria-label={clock(h * 60)}>
            <h2>{clock(h * 60)}<span>{all.length}</span></h2>
            <ul>{all.map((s) => { const over = isPast(s, at), wrong = over && s.state !== "cancelled" ? null : wrongWith(s); return (
              <li key={s.id} data-id={s.id}>
                <button type="button" onClick={() => onOpen(s.id)} aria-current={open === s.id || undefined} className={`cal-item ${s.state}${over ? " past" : ""}`}>
                  <span className="cal-when"><b>{clockOf(s.starts_local)}</b><span>{s.minutes} min</span></span>
                  <span className={`cal-mark kind-${kinds.get(s.group_id)?.color ?? 0}`} aria-hidden="true" />
                  <span className="cal-what"><b>{s.name}</b><span>{[s.space ?? "No room", coachOf(s)].filter(Boolean).join(", ")}</span></span>
                  <span className="cal-how">{wrong ? <em>{wrong}</em> : <b>{s.taken}/{s.capacity}</b>}<span>{s.state === "planned" ? "Not published" : wrong && s.state !== "cancelled" ? `${s.taken}/${s.capacity}` : s.waiting ? `${s.waiting} waiting` : s.taken >= s.capacity ? "Full" : ""}</span></span>
                </button>
              </li>
            ); })}</ul>
          </section>
        ))}
      </div>
    </div>
  );
}
