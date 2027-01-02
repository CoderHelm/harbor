import { type KeyboardEvent, memo, type MouseEvent, type ReactNode, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { clockOf, dayOf, type Elsewhere, localOf, minutesOf, type Place, type Session } from "../plan";
import { brief, coachOf, isPast, type Kinds, people, said, Word, wrongWith } from "./block";
import { type Handling, type Surface, useHands } from "./hands";

export type Row = { key: string; name: string; sub?: string; days: Session[][]; /** For each day what is on in a room that touches this one. */ others?: Elsewhere[][]; /** A heading over the rows that follow, pressed to fold them away. */ group?: { folded: boolean } };
const SPACE = 9, GROUP = 30, HEAD = 40, SIDE = 132, NAME = 44;
/** A day narrower than this has the count under the name, so that the name stays whole. */
const ONE = 195;
const lineOf = (roomy: boolean) => (roomy ? 40 : 22);
const heightOf = (r: Row, line: number) => r.group ? GROUP : Math.max(NAME, Math.max(...r.days.map((d, n) => d.length + (r.others?.[n]?.length ?? 0))) * line + SPACE);

/** A week of many rooms or coaches: one row each, and in every day its classes in the order of time. Only the rows on the screen are in the page. */
export function WeekRows({ label, first, days, rows, now, kinds, open, chosen, lines, by, handling, onPress, onFold }: { label: string; /** What the rows are. */ first: string; days: { day: string; head: ReactNode }[]; rows: Row[]; now: string; kinds: Kinds; open?: string; chosen: Set<string>; /** One line for each class or two. Without it as many as its name needs. */ lines?: "one" | "two"; by: "room" | "coach"; handling: Handling; onPress: (id: string, e: MouseEvent) => void; onFold: (key: string) => void }) {
  const box = useRef<HTMLDivElement>(null), [narrow, setNarrow] = useState(false), tight = narrow && !lines, roomy = tight || lines === "two", line = lineOf(roomy);
  const [[top, end], setSeen] = useState([0, 1200]);
  const tops = useMemo(() => { const out = [0]; for (const r of rows) out.push(out.at(-1)! + heightOf(r, line)); return out; }, [rows, line]);
  // Told in steps, so that scrolling draws nothing until new rows are near.
  const look = useCallback(() => { const el = box.current!, a = Math.floor(el.scrollTop / 200) * 200 - 400, b = a + Math.ceil(el.clientHeight / 200) * 200 + 1000; setSeen((was) => (was[0] === a && was[1] === b ? was : [a, b])); }, []);
  useLayoutEffect(() => { const el = box.current!, sized = () => { setNarrow((el.clientWidth - SIDE) / 7 < ONE); look(); }, watch = new ResizeObserver(sized); watch.observe(el); sized(); return () => watch.disconnect(); }, [look]);
  const today = dayOf(now), at = minutesOf(now), tall = tops.at(-1)!;
  const wide = () => (box.current!.querySelector(".cal-week-heads")!.clientWidth - SIDE) / 7;
  const cell = (row: number, day: number, from: { place: Place; key: string }) => {
    const r = rows[row]!, p = from.place, staff = p.staff.filter((x) => x !== from.key && x !== r.key);
    return { key: r.key, place: { ...p, start: minutesOf(`${days[day]!.day}T00:00`) + (p.start % 1440), ...(by === "room" ? { space_id: r.key || null } : r.key === from.key ? {} : { staff: r.key ? [r.key, ...staff] : staff }) } };
  };
  const surface: Surface = {
    at: (x, y, take) => {
      const n = tops.findIndex((t) => t > y - HEAD) - 1, day = Math.floor((x - SIDE) / wide());
      return rows[n] && !rows[n]!.group && day >= 0 && day < 7 ? cell(n, day, take.from) : null;
    },
    area: ({ place, key }) => { const n = rows.findIndex((r) => r.key === key && !r.group), day = days.findIndex((d) => d.day === dayOf(localOf(place.start))); return n < 0 || day < 0 ? null : { left: SIDE + day * wide(), top: HEAD + tops[n]!, width: wide() - 1, height: heightOf(rows[n]!, line) - 1 }; },
    step: (at, k) => {
      let row = rows.findIndex((r) => r.key === at.key && !r.group), day = days.findIndex((d) => d.day === dayOf(localOf(at.place.start)));
      if (k === "ArrowLeft") day--; else if (k === "ArrowRight") day++; else do row += k === "ArrowUp" ? -1 : 1; while (rows[row]?.group);
      return rows[row] && days[day] ? cell(row, day, at) : null;
    },
  };
  const hands = useHands(box, surface, handling), [stop, setStop] = useState<string>(), wants = useRef<string>(undefined);
  /** Up and down go through the classes of a day, from row to row. Left and right go to the days beside it. */
  const keys = (e: KeyboardEvent) => {
    if (hands.key(e)) return;
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-id]"), way = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (!el || !way || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const row = rows.findIndex((r) => !r.group && r.key === el.dataset.of), day = rows[row]?.days.findIndex((d) => d.some((s) => s.id === el.dataset.id)) ?? -1;
    if (row < 0 || day < 0) return;
    e.preventDefault();
    const its = rows[row]!.days[day]!, n = its.findIndex((s) => s.id === el.dataset.id);
    let to = row, next: Session | undefined;
    if (way[0]) for (let d = day + way[0]!; !next && d >= 0 && d < 7; d += way[0]!) next = rows[row]!.days[d]![Math.min(n, rows[row]!.days[d]!.length - 1)];
    else { next = its[n + way[1]!]; while (!next && rows[(to += way[1]!)]) next = way[1]! > 0 ? rows[to]!.days[day]?.[0] : rows[to]!.days[day]?.at(-1); }
    if (!next) return;
    const view = box.current!, at = rows[to]!.days.find((d) => d.includes(next))!.indexOf(next) * line, y = tops[to]! + at;
    if (y < view.scrollTop) view.scrollTop = y - 8; else if (y + line > view.scrollTop + view.clientHeight - HEAD) view.scrollTop = y + line + 12 - view.clientHeight + HEAD;
    look(); setStop(next.id); wants.current = `[data-id="${next.id}"][data-of="${rows[to]!.key}"]`;
  };
  useLayoutEffect(() => { const el = wants.current && box.current!.querySelector<HTMLElement>(wants.current); if (el) { wants.current = undefined; el.focus({ preventScroll: true }); } });
  const press = (e: MouseEvent) => {
    if (hands.wasDrag()) return;
    const at = (e.target as HTMLElement).closest<HTMLElement>("[data-id], [data-fold], [data-goes]");
    if (at?.dataset.id) { setStop(at.dataset.id); onPress(at.dataset.id, e); } else if (at?.dataset.goes) onPress(at.dataset.goes, e); else if (at?.dataset.fold) onFold(at.dataset.fold);
  };
  const inPage = rows.map((r, n) => ({ r, n })).filter(({ n }) => tops[n + 1]! > top && tops[n]! < end), has = (r: Row, id?: string) => id !== undefined && r.days.some((d) => d.some((s) => s.id === id));
  const at1 = inPage.some(({ r }) => has(r, stop)) ? stop : inPage.flatMap(({ r }) => r.days.flat())[0]?.id;
  return (
    <div className={tight ? "cal-week roomy tight" : roomy ? "cal-week roomy" : "cal-week"} ref={box} onScroll={look} onPointerDown={hands.down} onKeyDown={keys} onClick={press}>
      <p className="hidden" role="status">{hands.spoken}</p>
      <div role="table" aria-label={label} aria-rowcount={rows.length + 1} style={{ height: HEAD + tall }}>
        <div role="row" aria-rowindex={1} className="cal-week-heads" style={{ height: HEAD, gridTemplateColumns: `${SIDE}px repeat(7, minmax(0, 1fr))` }}>
          <span role="columnheader">{first}</span>{days.map((d) => <div key={d.day} role="columnheader" className={d.day === today ? "now-day" : undefined}>{d.head}</div>)}
        </div>
        {inPage.map(({ r, n }) => r.group
          ? <div key={`group ${r.key}`} role="row" aria-rowindex={n + 2} className="cal-week-group" style={{ transform: `translateY(${HEAD + tops[n]!}px)`, height: GROUP }}><div role="rowheader"><button type="button" data-fold={r.key} aria-expanded={!r.group.folded}><i className={r.group.folded ? "cal-turn" : "cal-turn down"} /><b>{r.name}</b><span>{r.sub}</span></button></div></div>
          : <OneRow key={r.key} r={r} n={n} top={HEAD + tops[n]!} height={heightOf(r, line)} at={at} days={days} today={today} kinds={kinds} roomy={roomy} tight={tight} by={by} open={has(r, open) ? open : undefined} stop={has(r, at1) ? at1 : undefined} chosen={r.days.some((d) => d.some((s) => chosen.has(s.id))) ? chosen : undefined} />)}
        <div className="cal-ghost cell" ref={hands.ghost} hidden><b /><em /></div>
      </div>
    </div>
  );
}

const OneRow = memo(function OneRow({ r, n, top, height, at, days, today, kinds, roomy, tight, by, open, stop, chosen }: { r: Row; n: number; top: number; height: number; at: number; days: { day: string }[]; today: string; kinds: Kinds; roomy: boolean; tight: boolean; by: "room" | "coach"; open?: string; stop?: string; chosen?: Set<string> }) {
  return (
    <div role="row" aria-rowindex={n + 2} className="cal-week-row" style={{ transform: `translateY(${top}px)`, height, gridTemplateColumns: `${SIDE}px repeat(7, minmax(0, 1fr))` }}>
      <div role="rowheader"><b title={r.name}>{r.name}</b>{r.sub && <span>{r.sub}</span>}</div>
      {r.days.map((d, i) => (
        <div key={days[i]!.day} role="cell" className={days[i]!.day === today ? "now-day" : undefined}>
          {d.map((s) => {
            const over = isPast(s, at), wrong = over || s.state === "cancelled" ? null : wrongWith(s), full = s.taken >= s.capacity ? "cal-count full" : "cal-count", waits = s.state !== "cancelled" && s.waiting > 0;
            const word = <em>{wrong === "Needs cover" ? <Word long={wrong} short="Cover" /> : wrong === "Room closed" ? <Word long={wrong} short="Closed" /> : wrong}</em>;
            return (
              <button key={s.id} type="button" data-id={s.id} data-of={r.key} tabIndex={stop === s.id ? 0 : -1} aria-pressed={chosen?.has(s.id) || undefined} aria-description={said(s, kinds)} aria-current={open === s.id || undefined} className={`cal-entry kind-${kinds.get(s.group_id)?.color ?? 0} ${s.state}${over ? " past" : ""}${wrong ? " needs" : ""}`}>
                <span className="cal-at">{brief(s.starts_local)}</span><b>{s.name}</b>{tight ? null : wrong ? word : <span className={full}>{waits ? <Word long={`${s.waiting} waiting`} short={`${s.waiting} wait`} /> : people(s)}</span>}
                {roomy && <small>{tight && wrong ? word : <span>{by === "room" ? coachOf(s) || (s.needs_coach ? "No coach" : "") : s.space ?? "No room"}</span>}{tight ? <span className={full}>{waits ? `${s.waiting} waiting` : people(s)}</span> : <span>{wrong ? people(s) : s.state === "planned" ? "Not published" : ""}</span>}</small>}
              </button>
            );
          })}
          {r.others?.[i]?.map((x) => { const words = <><span className="cal-at">{brief(x.starts_local)}</span><b>{roomy ? x.room : `${x.room}: ${x.name}`}</b>{roomy && <small><span>{x.name}</span></small>}</>, its = { className: "cal-entry cal-other", title: `${x.room}: ${x.name}, ${clockOf(x.starts_local)}` }; return x.hold && !x.hold.booking_id ? <div key={x.id} {...its}>{words}</div> : <button type="button" key={x.id} data-goes={x.id} {...its}>{words}</button>; })}
        </div>
      ))}
    </div>
  );
});
