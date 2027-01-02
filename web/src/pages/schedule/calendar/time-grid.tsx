import { type CSSProperties, type KeyboardEvent, memo, type MouseEvent, type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Schemas } from "../../../api";
import { edges, type Elsewhere, heldBy, hourOf, lanes, minutesOf, type Place, type Session, startOf } from "../plan";
import { Block, isPast, type Kinds, minuteOfDay } from "./block";
import { type Handling, type Surface, useHands } from "./hands";
import { inSight, sideBySide } from "./layout";
import { lineMinutes, zooms } from "./view";

export type Column = { key: string; day: string; name: string; sub?: string; head?: ReactNode; now?: boolean; /** The room it is, so that a class put here goes there. */ space?: string | null; group?: string; sessions: Session[]; holds: Schemas["Hold"][]; /** What is on in a room that touches this one. */ others?: Elsewhere[] };

const HOURS = 56, STRIP = 34;
type Thing = Session | Schemas["Hold"] | Elsewhere;
const spanOf = (x: Thing) => { const from = minutesOf(x.starts_local) % 1440; return { from, to: from + x.minutes }; };

type Props = {
  label: string; columns: Column[]; /** The narrowest a column may be. They share what is left. */ least: number; /** The narrowest a class may be beside others. */ block: number;
  hours: [number, number]; zoom: number; now: string; kinds: Kinds; tells: "room" | "coach"; open?: string; chosen: Set<string>; handling: Handling;
  onPress: (id: string, e: MouseEvent) => void; /** More at one time than can be read side by side. */ onRest?: (column: Column, hour: number) => void;
};

/** Columns drawn to scale: height is length. Only the columns on the screen are in the page. */
export function TimeGrid({ label, columns, least, block, hours: [from, to], zoom, now, kinds, tells, open, chosen, handling, onPress, onRest }: Props) {
  const box = useRef<HTMLDivElement>(null), grouped = columns.some((c) => c.group), HEAD = grouped ? 72 : 48;
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [seen, setSeen] = useState<[number, number]>([0, 0]);
  const [stop, setStop] = useState<string>();
  const px = zooms[zoom]!, each = Math.max(least, Math.floor((size.width - HOURS) / Math.max(1, columns.length))), tall = (to - from) * 60 * px;
  const look = useCallback(() => {
    const el = box.current;
    if (!el || !el.clientWidth) return;
    const next = inSight(el.scrollLeft, el.clientWidth - HOURS, each, columns.length);
    setSeen((was) => (was[0] === next[0] && was[1] === next[1] ? was : next));
  }, [each, columns.length]);
  useLayoutEffect(() => {
    const el = box.current!, measure = () => setSize({ width: el.clientWidth, height: el.clientHeight }), watch = new ResizeObserver(measure);
    watch.observe(el);
    measure();
    return () => watch.disconnect();
  }, []);
  useLayoutEffect(look, [look, size.width]);

  const nowAt = minutesOf(now) % 1440, today = columns.some((c) => c.day === now.slice(0, 10));
  // Opens at what is on now, and at another zoom the same hour stays on top.
  const top = useRef<number>(undefined);
  useLayoutEffect(() => {
    const el = box.current!;
    el.scrollTop = ((top.current ?? (today ? Math.max(from * 60, nowAt - 75) : from * 60)) - from * 60) * px;
  }, [px, from]);
  const scrolled = () => { top.current = box.current!.scrollTop / px + from * 60; look(); };

  const part = lineMinutes[zoom] === 15 ? 5 : 15, snap = (m: number) => Math.round(m / part) * part, minute = (y: number) => (y - HEAD) / px + from * 60, base = (c: Column) => minutesOf(`${c.day}T00:00`);
  const inColumn = (n: number, p: Place, start: number) => { const c = columns[n]!; return { key: c.key, place: { ...p, start: base(c) + start, ...(c.space !== undefined ? { space_id: c.space } : {}) } }; };
  const surface: Surface = {
    edge: "bottom",
    at: (x, y, take) => {
      const p = take.from.place;
      if (take.kind === "draw") { const a = minute(take.y), b = minute(y), start = snap(Math.min(a, b)); return { key: take.from.key, place: { ...p, start: Math.floor(p.start / 1440) * 1440 + start, minutes: Math.max(15, snap(Math.max(a, b)) - start) } }; }
      if (take.kind === "edge") return { key: take.from.key, place: { ...p, minutes: Math.max(5, snap(minute(y)) - (p.start % 1440)) } };
      return inColumn(Math.min(columns.length - 1, Math.max(0, Math.floor((x - HOURS) / each))), p, Math.min(Math.max(snap(minute(y - take.grab.y)), from * 60), to * 60 - p.minutes));
    },
    area: ({ place, key }) => { const n = columns.findIndex((c) => c.key === key); return n < 0 ? null : { left: HOURS + n * each + 2, top: HEAD + ((place.start % 1440) - from * 60) * px, width: each - 5, height: place.minutes * px }; },
    step: (at, k, longer) => {
      const n = columns.findIndex((c) => c.key === at.key), p = at.place, down = k === "ArrowUp" ? -5 : k === "ArrowDown" ? 5 : 0;
      if (longer) return down ? { ...at, place: { ...p, minutes: Math.max(5, p.minutes + down) } } : null;
      const start = (p.start % 1440) + down, next = n + (k === "ArrowLeft" ? -1 : k === "ArrowRight" ? 1 : 0);
      return columns[next] && start >= 0 && start + p.minutes <= 1440 ? inColumn(next, p, start) : null;
    },
    begin: (x, y) => { const n = Math.floor((x - HOURS) / each); return x < HOURS || y < HEAD || !columns[n] ? null : inColumn(n, { start: 0, minutes: 15, space_id: null, staff: [] }, snap(minute(y))); },
  };
  const hands = useHands(box, surface, handling);

  /** Arrows go to the next class in time, or to the nearest one in the columns beside it. */
  const keys = (e: KeyboardEvent) => {
    if (hands.key(e)) return;
    const id = (e.target as HTMLElement).dataset.id, by = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] }[e.key];
    if (!id || !by || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const n = columns.findIndex((c) => c.sessions.some((s) => s.id === id)), here = columns[n]?.sessions, at = here?.findIndex((s) => s.id === id) ?? -1;
    if (!here || at < 0) return;
    e.preventDefault();
    let next: Session | undefined, c = n;
    if (by[1]) next = here[at + by[1]];
    else {
      while (!next && columns[(c += by[0]!)]) next = columns[c]!.sessions.toSorted((a, b) => Math.abs(minuteOfDay(a) - minuteOfDay(here[at]!)) - Math.abs(minuteOfDay(b) - minuteOfDay(here[at]!)))[0];
    }
    if (next) { show(c, next); setStop(next.id); wants.current = next.id; }
  };
  const wants = useRef<string>(undefined);
  const show = (column: number, s: Session) => {
    const el = box.current!, x = column * each, y = (minuteOfDay(s) - from * 60) * px;
    if (x < el.scrollLeft) el.scrollLeft = x; else if (x + each > el.scrollLeft + el.clientWidth - HOURS) el.scrollLeft = x + each - el.clientWidth + HOURS;
    if (y < el.scrollTop + 8) el.scrollTop = y - 24; else if (y + s.minutes * px > el.scrollTop + el.clientHeight - HEAD - 8) el.scrollTop = y + s.minutes * px - el.clientHeight + HEAD + 24;
    look();
  };
  useEffect(() => {
    if (!wants.current) return;
    const el = box.current!.querySelector<HTMLElement>(`[data-id="${wants.current}"]`);
    if (el) { wants.current = undefined; el.focus({ preventScroll: true }); }
  });

  const shown = columns.slice(seen[0], seen[1]);
  const first = shown.some((c) => c.sessions.some((s) => s.id === stop)) ? stop : shown.flatMap((c) => c.sessions)[0]?.id;
  const press = (e: MouseEvent) => {
    if (hands.wasDrag()) return;
    const at = (e.target as HTMLElement).closest<HTMLElement>("[data-id], [data-rest], [data-goes]");
    if (at?.dataset.id) { setStop(at.dataset.id); onPress(at.dataset.id, e); }
    else if (at?.dataset.goes) onPress(at.dataset.goes, e);
    else if (at?.dataset.rest && onRest) { const [key, hour] = at.dataset.rest.split("|"); const c = columns.find((x) => x.key === key); if (c) onRest(c, Number(hour)); }
  };
  const lines = lineMinutes[zoom]!;
  const bands = useMemo(() => { const out: { name: string; from: number; count: number }[] = []; columns.forEach((c, n) => { const last = out.at(-1); if (last && last.name === (c.group ?? "")) last.count++; else out.push({ name: c.group ?? "", from: n, count: 1 }); }); return out; }, [columns]);
  return (
    <div className="cal-grid" ref={box} role="group" aria-label={label} onScroll={scrolled} onPointerDown={hands.down} onKeyDown={keys} onClick={press}>
      <p className="hidden" role="status">{hands.spoken}</p>
      <div className="cal-all" style={{ width: HOURS + columns.length * each, height: HEAD + tall, "--line-at": `${lines * px}px`, "--hour-at": `${60 * px}px` } as CSSProperties}>
        <div className="cal-heads" style={{ height: HEAD }}>
          <span className="cal-corner" style={{ width: HOURS }} />
          {grouped && bands.map((b) => <div key={b.name} className="cal-band" style={{ left: HOURS + b.from * each, width: b.count * each }}><span style={{ left: HOURS + 8 }}>{b.name}</span></div>)}
          {shown.map((c, n) => <div key={c.key} className={c.now ? "cal-head now-day" : "cal-head"} style={{ width: each, transform: `translateX(${(seen[0] + n) * each}px)`, left: HOURS, top: grouped ? 24 : 0, height: 48 }}>{c.head ?? <b title={c.name}>{c.name}</b>}{c.sub && <span>{c.sub}</span>}</div>)}
        </div>
        <div className="cal-hours" style={{ width: HOURS, height: tall }} aria-hidden="true">
          {Array.from({ length: to - from }, (_, n) => <span key={n} style={{ top: n * 60 * px }}>{n > 0 && hourOf(from + n)}</span>)}
          {today && nowAt >= from * 60 && nowAt < to * 60 && <i style={{ top: (nowAt - from * 60) * px }} />}
        </div>
        <div className="cal-body" style={{ left: HOURS, top: HEAD, height: tall, width: columns.length * each }}>
          {shown.map((c, n) => <Inside key={c.key} c={c} left={(seen[0] + n) * each} width={each} block={block} from={from} px={px} now={now} kinds={kinds} tells={tells} open={c.sessions.some((s) => s.id === open) ? open : undefined} stop={c.sessions.some((s) => s.id === first) ? first : undefined} chosen={c.sessions.some((s) => chosen.has(s.id)) ? chosen : undefined} />)}
          {today && nowAt >= from * 60 && nowAt < to * 60 && <i className="cal-now" style={{ top: (nowAt - from * 60) * px }} />}
        </div>
        <div className="cal-ghost" ref={hands.ghost} hidden><b /><em /></div>
      </div>
    </div>
  );
}

type InsideProps = { c: Column; left: number; width: number; block: number; from: number; px: number; now: string; kinds: Kinds; tells: "room" | "coach"; open?: string; stop?: string; chosen?: Set<string> };

const Inside = memo(function Inside({ c, left, width, block, from, px, now, kinds, tells, open, stop, chosen }: InsideProps) {
  const { put, rest } = useMemo(() => sideBySide(c.sessions, spanOf, Math.max(1, Math.floor((width - STRIP) / block))), [c, width, block]);
  const at = minutesOf(now), beside = useMemo(() => lanes(c.others ?? [], (x) => spanOf(x).from - x.setup_minutes, (x) => spanOf(x).to + x.turnover_minutes), [c.others]);
  const box = (x: { from: number; to: number }, lane: number, of: number, tight?: boolean) => { const room = (width - 5 - (tight ? STRIP : 0)) / of; return { top: (x.from - from * 60) * px + 1, height: Math.max(15, (x.to - x.from) * px - 2), left: 2 + room * lane, width: room - 2 } satisfies CSSProperties; };
  /** In a room, the time it is set up before and cleared after. Nobody is booked then. */
  const quiet = (x: Session | Schemas["Hold"] | Elsewhere, name: string, lane: number, of: number, tight?: boolean) => (c.space ? edges(x, name) : []).filter((e) => e.to > from * 60 && e.from < 1440).map((e) => {
    const { left, width } = box(e, lane, of, tight), top = Math.max(0, (e.from - from * 60) * px);
    return <i key={`${x.id} ${e.key}`} className="cal-around" style={{ left, width, top, height: (Math.min(1440, e.to) - from * 60) * px - top }} title={e.says} />;
  });
  return (
    <section aria-label={c.name} className={c.now ? "cal-column now-day" : "cal-column"} style={{ width, transform: `translateX(${left}px)` }}>
      {c.holds.map((h) => quiet(h, h.title, 0, 1))}
      {c.others?.map((x) => quiet(x, x.name, beside.get(x)!.lane, beside.get(x)!.of))}
      {put.map(({ item, lane, of, tight }) => item.state !== "cancelled" && quiet(item, item.name, lane, of, tight))}
      {c.holds.map((h) => {
        // Its words stand above the first class that covers it, in whole lines.
        const own = spanOf(h), style = box(own, 0, 1), next = Math.min(own.to, ...c.sessions.map((s) => startOf(s) % 1440).filter((x) => x >= own.from));
        const its = { className: "cal-hold", style, title: `${heldBy(h)}, ${h.kind_name}` }, words = <div style={{ height: Math.floor(((next - own.from) * px - 4) / 16) * 16 }}><b>{heldBy(h)}</b><span>{h.kind_name}</span></div>;
        return h.booking_id ? <button type="button" key={h.id} data-goes={h.id} {...its}>{words}</button> : <div key={h.id} {...its}>{words}</div>;
      })}
      {c.others?.map((x) => {
        const words = <div><b>{x.room}</b><span>{x.name}</span></div>, its = { className: "cal-hold", style: box(spanOf(x), beside.get(x)!.lane, beside.get(x)!.of), title: `${x.room}: ${x.name}` };
        return x.hold && !x.hold.booking_id ? <div key={x.id} {...its}>{words}</div> : <button type="button" key={x.id} data-goes={x.id} {...its}>{words}</button>;
      })}
      {put.map(({ item, lane, of, tight }) => {
        const style = box(spanOf(item), lane, of, tight);
        return <Block key={item.id} s={item} kinds={kinds} style={style} lines={Math.max(1, Math.floor((style.height - 5) / 16))} width={style.width} tells={tells} past={isPast(item, at)} open={open === item.id} stop={stop === item.id} chosen={chosen?.has(item.id) ?? false} of={c.key} />;
      })}
      {rest.map((r) => <button type="button" key={r.from} className="cal-rest" data-rest={`${c.key}|${Math.floor(r.from / 60)}`} tabIndex={-1} style={{ top: (r.from - from * 60) * px + 2, height: 60 * px - 4, left: width - STRIP - 2, width: STRIP - 1 }} title={`${r.items.length} more from ${hourOf(r.from / 60)}`} aria-label={`${r.items.length} more from ${hourOf(r.from / 60)}, ${c.name}`}>+{r.items.length}</button>)}
    </section>
  );
});
