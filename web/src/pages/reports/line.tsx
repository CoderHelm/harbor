import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import { count } from "../../format";

export type Point = { key: string; /** Said when the point is looked at. */ name: string; /** Said below the axis. */ mark?: string; now: number; before: number | null; /** Said below both. */ also?: { count: number; words: string } };

const HIGH = 168, TOP = 10, LEFT = 56, RIGHT = 12, BELOW = 24;

/** The next round number above, so that the axis has whole steps. */
function steps(most: number): number[] {
  const rough = Math.max(most, 4) / 4, ten = 10 ** Math.floor(Math.log10(rough)), step = [1, 2, 2.5, 5, 10].map((n) => n * ten).find((n) => n >= rough && Number.isInteger(n)) ?? 10 * ten;
  return Array.from({ length: Math.ceil(Math.max(most, 1) / step) + 1 }, (_, n) => n * step);
}

/** One line over time, with an earlier one dashed over it, so that both are seen where they lie together. What it shows on hover is in its table as well. */
export function Line({ label, points, now, before, old }: { label: string; points: Point[]; now: string; before: string; old?: boolean }) {
  const box = useRef<HTMLDivElement>(null), says = useId();
  const [wide, setWide] = useState(0), [at, setAt] = useState<number>();
  useEffect(() => { const seen = new ResizeObserver(([e]) => setWide(Math.floor(e!.contentRect.width))); seen.observe(box.current!); return () => seen.disconnect(); }, []);
  const axis = steps(Math.max(0, ...points.map((p) => Math.max(p.now, p.before ?? 0)))), most = axis.at(-1)!, inner = Math.max(0, wide - LEFT - RIGHT), high = HIGH - TOP - BELOW;
  const x = (n: number) => LEFT + (points.length > 1 ? (n / (points.length - 1)) * inner : inner / 2), y = (v: number) => TOP + high - (v / most) * high;
  // A day that has nothing to compare leaves a gap, not a fall to nothing.
  const path = (of: (p: Point) => number | null) => points.reduce((d, p, n) => { const v = of(p); return v === null ? d : `${d}${n && of(points[n - 1]!) !== null ? "L" : "M"}${x(n).toFixed(1)} ${y(v).toFixed(1)}`; }, "");
  const near = (clientX: number) => { const r = box.current!.getBoundingClientRect(); setAt(Math.max(0, Math.min(points.length - 1, Math.round(((clientX - r.left - LEFT) / Math.max(1, inner)) * (points.length - 1))))); };
  const press = (e: KeyboardEvent) => {
    const next = { ArrowLeft: (at ?? points.length) - 1, ArrowRight: (at ?? -1) + 1, Home: 0, End: points.length - 1 }[e.key];
    if (next !== undefined) { e.preventDefault(); setAt(Math.max(0, Math.min(points.length - 1, next))); } else if (e.key === "Escape") setAt(undefined);
  };
  const p = at === undefined ? undefined : points[at], marks = points.flatMap((o, n) => (o.mark ? [{ n, mark: o.mark }] : [])), every = Math.max(1, Math.ceil((marks.length * 64) / Math.max(1, inner)));
  return (
    <div className={old ? "line-chart old" : "line-chart"} ref={box} role="group" aria-label={label} aria-describedby={says} tabIndex={0} onKeyDown={press} onBlur={() => setAt(undefined)} onPointerMove={(e) => near(e.clientX)} onPointerLeave={() => setAt(undefined)}>
      <svg width={wide} height={HIGH} aria-hidden="true">
        {axis.map((v) => <g key={v}><line className="grid" x1={LEFT} x2={LEFT + inner} y1={y(v)} y2={y(v)} /><text x={LEFT - 8} y={y(v) + 4} textAnchor="end">{count(v)}</text></g>)}
        {marks.filter((_, i) => i % every === 0).map((m) => <text key={m.n} x={x(m.n)} y={HIGH - 6} textAnchor={m.n === 0 ? "start" : m.n === points.length - 1 ? "end" : "middle"}>{m.mark}</text>)}
        <path className="is" d={path((o) => o.now)} /><path className="was" d={path((o) => o.before)} />
        {p && <><line className="hand" x1={x(at!)} x2={x(at!)} y1={TOP} y2={TOP + high} />{p.before !== null && <circle className="was" cx={x(at!)} cy={y(p.before)} r={4} />}<circle className="is" cx={x(at!)} cy={y(p.now)} r={4} /></>}
      </svg>
      <div id={says} className="line-says" role="status" style={p && (x(at!) > wide / 2 ? { right: wide - x(at!) + 12 } : { left: x(at!) + 12 })} hidden={!p}>
        {p && <><span>{p.name}</span><span><i className="is" /><b>{count(p.now)}</b> {now}</span>{p.before !== null && <span><i className="was" /><b>{count(p.before)}</b> {before}</span>}{p.also && <span><b>{count(p.also.count)}</b> {p.also.words}</span>}</>}
      </div>
    </div>
  );
}
