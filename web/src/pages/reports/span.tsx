import { type ReactNode, useState } from "react";
import { count, date, many } from "../../format";
import { Bone, Button, DateField, Dialog, Icon, Menu, State } from "../../ui";
import { addDays, weekdayOf } from "../../ui/dates";
import { Line, type Point } from "./line";
import { dayOfWeek, shortDay } from "./numbers";

const spans: [days: string, name: string][] = [["7", "Last 7 days"], ["28", "Last 4 weeks"], ["84", "Last 12 weeks"], ["364", "Last 52 weeks"]];
type Put = (next: Record<string, string | undefined>) => void;
type Asked = { days: string; from?: string; to?: string; against: "before" | "year" };

/** The span and what it is held against, out of the address of a report. */
export function askedOf(params: URLSearchParams): Asked {
  const from = params.get("from") ?? undefined, to = params.get("to") ?? undefined;
  return { days: params.get("days") ?? "28", against: params.get("vs") === "year" ? "year" : "before", ...(from && to ? { from, to } : {}) };
}
/** The same as the server wants it. */
export const queryOf = (a: Asked) => ({ against: a.against, ...(a.from ? { from: a.from, to: a.to } : { days: Number(a.days) }) });
/** What a change is against, in words behind it. */
/** One for all the reports: against the same time just before, or a year before. The earlier days are moved by whole weeks, so that a Monday meets a Monday. */
export function Compare({ asked, put }: { asked: Asked; put: Put }) {
  const days = asked.from && asked.to ? Math.round((Date.parse(asked.to) - Date.parse(asked.from)) / 86_400_000) + 1 : Number(asked.days), weeks = Math.ceil(days / 7);
  const before = days % 7 ? `vs ${many(weeks, "week")} earlier` : weeks === 1 ? "vs previous week" : `vs previous ${weeks} weeks`;
  return <fieldset className="switch"><legend className="hidden">Compare with</legend>{([["before", before], ["year", "vs last year"]] as const).map(([v, name]) => <button type="button" key={v} aria-pressed={asked.against === v} onClick={() => put({ vs: v === "year" ? v : undefined })}>{name}</button>)}</fieldset>;
}
export const earlierOf = (a: Asked) => (a.against === "year" ? "a year before" : a.from ? "before" : a.days === "7" ? "the week before" : `the ${Number(a.days) / 7} weeks before`);

/** Days of a short span as they are, and those of a longer one by the week, counted back from its last day so that every week is whole. */
export function pointsOf<D extends { day: string }>(days: D[], today: string, of: (its: D[]) => Pick<Point, "now" | "before" | "also">): { points: Point[]; weekly: boolean } {
  if (days.length <= 35) return { weekly: false, points: days.map((d, n) => ({ key: d.day, name: dayOfWeek(d.day, today), mark: days.length <= 7 || weekdayOf(d.day) === 1 || (n === 0 && weekdayOf(d.day) !== 0) ? shortDay(d.day) : undefined, ...of([d]) })) };
  const weeks: Point[] = [];
  for (let end = days.length; end >= 7; end -= 7) {
    const its = days.slice(end - 7, end);
    weeks.unshift({ key: its[0]!.day, name: `${shortDay(its[0]!.day)} to ${date(its[6]!.day)}`, mark: shortDay(its[0]!.day), ...of(its) });
  }
  return { weekly: true, points: weeks };
}

/** Days in the words of a calendar. */
const inWords = (days: number) => (days % 7 ? many(days, "day") : many(days / 7, "week"));

/** Chooses the days of a report. `most` is what can be shown at once, and `what` is shown: only days that work are offered, with the reason. */
export function Dates({ asked, put, today, shown, most = 364, what }: { asked: Asked; put: Put; today: string; shown?: { from: string; to: string }; most?: number; what?: string }) {
  const [picking, setPicking] = useState(false), { days, from } = asked;
  const why = most < 364 && what ? `${what} are read class by class. For these clubs that works for up to ${inWords(most)}.` : undefined;
  return (
    <>
      <Menu look="button plain with-icon" label={`Dates: ${shown ? `${date(shown.from)} to ${date(shown.to)}` : ""}`} words={<>{from ? "Chosen dates" : spans.find(([n]) => n === days)?.[1] ?? `Last ${days} days`}<Icon name="calendar" size={16} /></>}
        items={[...spans.filter(([n]) => Number(n) <= most).map(([n, name]) => ({ name, on: !from && n === days, do: () => put({ days: n === "28" ? undefined : n, from: undefined, to: undefined }) })), { name: "Choose dates", note: why, line: true, do: () => setPicking(true) }]} />
      {picking && <PickDates today={today} from={shown?.from} to={shown?.to} most={most} why={why} onClose={() => setPicking(false)} onChoose={(a, b) => { put({ from: a, to: b, days: undefined }); setPicking(false); }} />}
    </>
  );
}

/** One picture over time with its words and, on a press, its table. */
export function OverTime({ what, line, about, names, says, pair, old, error, again, ready, note }: {
  what: string; line: { points: Point[]; weekly: boolean }; about?: string; /** The two lines, in the legend and the table. */ names: [now: string, before: string]; /** The same behind a number. */ says: [now: string, before: string]; /** Two things of the same days, and not one thing now and before. */ pair?: { also: string };
  old: boolean; error?: unknown; again: () => void; ready: boolean; note?: ReactNode;
}) {
  const [asTable, setAsTable] = useState(false), each = line.weekly ? "week" : "day", two = line.points.some((p) => p.before !== null);
  return (
    <section className={pair ? "over-time two-lines" : "over-time"} aria-label="Over time">
      <header>
        <h2>{what}, by {each}</h2>
        <span className="quiet">{about ?? <Bone width="42ch" />}</span>
        <ul className="keys" aria-hidden="true"><li><i className="is" />{names[0]}</li>{(two || !ready) && <li><i className="was" />{names[1]}</li>}</ul>
        <button type="button" className="link" aria-pressed={asTable} onClick={() => setAsTable(!asTable)}>{asTable ? "As a line" : "As a table"}</button>
      </header>
      {error && !ready ? <State error={error} again={again} /> : !ready ? <div className="line-chart" aria-busy="true" /> : asTable ? (
        <div className="line-table" tabIndex={0} role="region" aria-label="The line as a table"><table><thead><tr><th scope="col">{line.weekly ? "Week" : "Day"}</th><th scope="col" className="right">{names[0]}</th><th scope="col" className="right">{names[1]}</th>{pair && <th scope="col" className="right">{pair.also}</th>}</tr></thead>
          <tbody>{line.points.map((p) => <tr key={p.key}><th scope="row">{p.name}</th><td className="right">{count(p.now)}</td><td className="right">{p.before === null ? <span className="quiet">No data</span> : count(p.before)}</td>{pair && <td className="right">{count(p.also!.count)}</td>}</tr>)}</tbody></table></div>
      ) : <Line label={`${what}${about ? `, ${about}` : ""}. Use the arrow keys to read each ${each}.`} points={line.points} now={says[0]} before={says[1]} old={old} />}
      <p className="quiet">{note ?? "\u00a0"}</p>
    </section>
  );
}

/** Up to 52 weeks, or what the split can show. The last day is one that is over. */
function PickDates({ today, from, to, most, why, onClose, onChoose }: { today: string; from?: string; to?: string; most: number; why?: string; onClose: () => void; onChoose: (from: string, to: string) => void }) {
  const last = addDays(today, -1), [first, setFirst] = useState<string | null>(from ?? null), [end, setEnd] = useState<string | null>(to ?? null);
  const wrong = first && end ? end < first ? "The last day lies before the first one." : addDays(first, Math.min(most, 364) - 1) < end ? `Choose at most ${inWords(Math.min(most, 364))}.` : undefined : undefined;
  return (
    <Dialog title="Choose dates" onClose={onClose}>
      <form className="pick-dates" onSubmit={(e) => { e.preventDefault(); if (first && end && !wrong) onChoose(first, end); }}>
        {why && <p className="quiet">{why}</p>}
        <DateField label="First day" value={first} max={last} onChange={setFirst} /><DateField label="Last day" value={end} max={last} error={wrong} onChange={setEnd} />
        <div className="actions"><Button type="button" onClick={onClose}>Cancel</Button><Button kind="main" type="submit" disabled={!first || !end || Boolean(wrong)}>Show</Button></div>
      </form>
    </Dialog>
  );
}
