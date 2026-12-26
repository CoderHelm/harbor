import { useQuery } from "@tanstack/react-query";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import api, { type Schemas } from "../../../api";
import { count, many } from "../../../format";
import { Bone, Button } from "../../../ui";
import { ask, spanKey } from "../data";
import { hourOf, minutesOf } from "../plan";
import { inSight } from "./layout";
import { withClosed } from "./plans";
import { type Chosen, counted, has, matching, type Trouble } from "./view";

type Club = Schemas["Club"];
const ROW = 40, HEAD = 36, FROM = 5, TO = 23, hours = Array.from({ length: TO - FROM }, (_, n) => FROM + n);

/** One day of many clubs: how much is on in each hour, and which club needs somebody. Only the clubs in sight are asked for. */
export function ClubDay({ label, day, clubs, v, onClub }: { label: string; day: string; clubs: Club[]; v: Chosen; onClub: (id: string) => void }) {
  const box = useRef<HTMLDivElement>(null), [[top, end], setSeen] = useState([0, 20]);
  const words = v.search.trim().toLowerCase(), its = useMemo(() => clubs.filter((c) => c.name.toLowerCase().includes(words)), [clubs, words]);
  const look = () => { const el = box.current!, [a, b] = inSight(el.scrollTop, el.clientHeight - HEAD, ROW, its.length); setSeen((was) => (was[0] === a && was[1] === b ? was : [a, b])); };
  useEffect(() => { look(); const watch = new ResizeObserver(look); watch.observe(box.current!); return () => watch.disconnect(); }, [its.length]);
  return (
    <div className="cal-clubs" ref={box} onScroll={look}>
      <div role="table" aria-label={label} aria-rowcount={its.length + 1} style={{ height: HEAD + its.length * ROW }}>
        <div role="row" aria-rowindex={1} className="cal-club heads" style={{ height: HEAD }}>
          <span role="columnheader">Club</span><span role="columnheader">Needs</span><span role="columnheader">Not published</span><span role="columnheader">Classes</span><span role="columnheader">Booked</span>{hours.map((h) => <span role="columnheader" key={h}>{hourOf(h)}</span>)}
        </div>
        {its.slice(top, end).map((c, n) => <OneClub key={c.id} c={c} n={top + n} day={day} onClub={onClub} v={v} />)}
      </div>
    </div>
  );
}

const OneClub = memo(function OneClub({ c, n, day, v, onClub }: { c: Club; n: number; day: string; v: Chosen; onClub: (id: string) => void }) {
  // A fast hand passes many clubs, and those are not asked for.
  const [rests, setRests] = useState(false);
  useEffect(() => { const t = setTimeout(() => setRests(true), 120); return () => clearTimeout(t); }, []);
  const q = useQuery({ queryKey: spanKey(c.id, day, day), enabled: rests, staleTime: 30_000, queryFn: () => ask(api.GET("/v1/schedule", { params: { query: { club_id: c.id, from: day, to: day } } })) });
  const its = useMemo(() => {
    if (!q.data) return undefined;
    // Here the words that are typed look for a club.
    const { now_local: now } = q.data, on = matching(withClosed(q.data), { ...v, search: "" }).filter((s) => s.state !== "cancelled"), ahead = on.filter((s) => s.starts_local > now), sum = { taken: 0, places: 0 }, by = hours.map(() => ({ n: 0, taken: 0, places: 0 }));
    for (const s of on) {
      const h = by[Math.min(by.length - 1, Math.max(0, Math.floor((minutesOf(s.starts_local) % 1440) / 60) - FROM))]!;
      h.n++; h.taken += s.taken; h.places += s.capacity; sum.taken += s.taken; sum.places += s.capacity;
    }
    return { n: on.length, by, ...sum, wrong: (["cover", "coach", "closed"] as Trouble[]).flatMap((t) => { const k = ahead.filter((s) => has(s, t)).length; return k ? [t === "closed" ? `${count(k)} closed` : `${count(k)} ${counted(t, k)}`] : []; }), planned: ahead.filter((s) => has(s, "planned")).length };
  }, [q.data, v.kinds.join(), v.shows.join()]);
  return (
    <div role="row" aria-rowindex={n + 2} className="cal-club" style={{ top: HEAD + n * ROW, height: ROW }}>
      <div role="rowheader"><button type="button" onClick={() => onClub(c.id)}>{c.name}</button></div>
      {q.error ? <div role="cell" className="cal-club-failed">This did not load. <Button small onClick={() => q.refetch()}>Try again</Button></div> : <>
        <div role="cell" className="cal-club-needs">{!its ? <Bone width="12ch" /> : its.wrong.map((w) => <span key={w} className="bad">{w}</span>)}</div>
        <div role="cell">{its ? its.planned > 0 && count(its.planned) : <Bone width="3ch" />}</div><div role="cell">{its ? count(its.n) : <Bone width="3ch" />}</div><div role="cell">{its ? its.places > 0 && `${Math.round((its.taken / its.places) * 100)}%` : <Bone width="3ch" />}</div>
        {its?.by.map((h, k) => <div role="cell" key={k} title={h.n ? `${hourOf(FROM + k)}: ${many(h.n, "class", "classes")}, ${count(h.taken)} of ${count(h.places)} booked` : undefined}>{h.n > 0 && <><i style={{ opacity: 0.05 + 0.3 * (h.taken / Math.max(1, h.places)) }} /><span>{h.n}</span></>}</div>)}
      </>}
    </div>
  );
});
