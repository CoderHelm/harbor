import { useQueries, type UseQueryResult } from "@tanstack/react-query";
import { useCallback, useMemo } from "react";
import api from "../../../api";
import { count, many } from "../../../format";
import { Bone } from "../../../ui";
import { ask, dayName, longDay, spanKey } from "../data";
import { dayOf, monday, type Session, shift, type Timetable } from "../plan";
import { brief, type Kinds, wrongWith } from "./block";
import { grouped } from "./layout";
import { withClosed } from "./plans";
import { counted, has, type Trouble } from "./view";

const monthOf = (day: string) => day.slice(0, 7);
/** The first of the month so many months away. */
export const turnMonth = (day: string, by: number) => { const d = new Date(`${monthOf(day)}-01T00:00:00Z`); d.setUTCMonth(d.getUTCMonth() + by); return d.toISOString().slice(0, 10); };
/** The Mondays of the weeks a month lies in. */
function mondays(day: string) {
  const out: string[] = [];
  for (let d = monday(`${monthOf(day)}-01`); monthOf(d) <= monthOf(day); d = shift(d, 7)) out.push(d);
  return out;
}

/** The weeks of a month, each as it comes. They are the same the week shows, so going from one to the other asks for nothing. */
export function useMonth(club: string, day: string, on: boolean) {
  const from = mondays(day), key = from.join();
  const combine = useCallback((its: UseQueryResult<Timetable>[]) => ({ weeks: key.split(",").map((d, n) => ({ from: d, data: its[n]?.data })), error: its.find((q) => q.error)?.error, again: () => { for (const q of its) if (q.error) void q.refetch(); } }), [key]);
  return useQueries({
    combine,
    queries: on && club ? from.map((d) => ({ queryKey: spanKey(club, d, shift(d, 6)), queryFn: () => ask(api.GET("/v1/schedule", { params: { query: { club_id: club, from: d, to: shift(d, 6) } } })), staleTime: 30_000 })) : [],
  });
}
type Weeks = ReturnType<typeof useMonth>["weeks"];
export const monthSessions = (weeks: Weeks) => weeks.flatMap((w) => (w.data ? withClosed(w.data) : []));

const FEW = 4;
/** What a day has: its classes where there are few, or else how many of each kind, and what needs somebody. */
export function Month({ label, day, weeks, sessions, now, kinds, onDay }: { label: string; day: string; weeks: Weeks; sessions: Session[]; now: string; kinds: Kinds; onDay: (day: string) => void }) {
  const by = useMemo(() => grouped(sessions, (s) => dayOf(s.starts_local)), [sessions]), small = useMemo(() => [...by.values()].every((x) => x.length <= FEW), [by]);
  // The kinds stand in one order, so that days can be compared.
  const order = [...kinds.keys()];
  const cell = (d: string, ready: boolean) => {
    const other = monthOf(d) !== monthOf(day), on = (by.get(d) ?? []).filter((s) => s.state !== "cancelled"), ahead = on.filter((s) => s.starts_local > now), planned = ahead.filter((s) => s.state === "planned").length, taken = on.reduce((k, s) => k + s.taken, 0), places = on.reduce((k, s) => k + s.capacity, 0);
    const wrong = (["cover", "coach", "closed"] as Trouble[]).flatMap((t) => { const k = ahead.filter((s) => has(s, t)).length; return k ? [`${count(k)} ${counted(t, k)}`] : []; });
    const rest = planned > 0 ? `${count(planned)} not published` : `${Math.round((taken / Math.max(1, places)) * 100)}% booked`;
    return (
      <div role="cell" key={d} className={[other ? "other" : "", d === dayOf(now) ? "now-day" : ""].join(" ").trim() || undefined}>
        <button type="button" onClick={() => onDay(d)} aria-description={[longDay(d), ready ? on.length ? many(on.length, "class", "classes") : "No classes" : "Loading", ...(other ? [] : [...wrong, on.length ? rest : ""])].filter(Boolean).join(", ")}>
          <span className="cal-month-top"><b>{Number(d.slice(8))}</b>{!ready ? <Bone width="7ch" /> : on.length > 0 && <span>{many(on.length, "class", "classes")}</span>}</span>
          {!other && (small ? on.map((s) => { const w = s.starts_local > now ? wrongWith(s) : null; return <span key={s.id} className="cal-month-line"><i className={`cal-mark kind-${kinds.get(s.group_id)?.color ?? 0}`} /><span>{brief(s.starts_local)} {s.name}</span>{w ? <em>{w}</em> : <span>{s.taken}/{s.capacity}</span>}</span>; })
            : [...grouped(on, (s) => s.group_id)].toSorted((a, b) => order.indexOf(a[0]) - order.indexOf(b[0])).map(([g, its]) => <span key={g} className="cal-month-line"><i className={`cal-mark kind-${kinds.get(g)?.color ?? 0}`} /><span>{kinds.get(g)?.name ?? "Other"}</span><span>{count(its.length)}</span></span>))}
          {!other && on.length > 0 && <span className="cal-month-foot">{wrong.length > 0 && <em>{wrong.join(", ")}</em>}<span>{rest}</span></span>}
        </button>
      </div>
    );
  };
  return (
    <div className="cal-month" role="table" aria-label={label}>
      <div role="row" className="cal-month-heads">{Array.from({ length: 7 }, (_, n) => <span role="columnheader" key={n}>{dayName(shift(weeks[0]!.from, n), true)}</span>)}</div>
      {weeks.map((w) => <div role="row" key={w.from}>{Array.from({ length: 7 }, (_, n) => cell(shift(w.from, n), w.data !== undefined))}</div>)}
    </div>
  );
}
