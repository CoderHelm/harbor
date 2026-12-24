import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useToday } from "../../club";
import { clock, count, date, many, money } from "../../format";
import type { List } from "../../lists";
import { useScope } from "../../scope";
import { type Col, ColumnsButton, Icon, Page, Panel, Slow, State, Table, useLayout } from "../../ui";
import { change } from "./numbers";
import { Rows } from "./rows";
import { askedOf, Dates, earlierOf } from "./span";
import "./reports.css";

type Sums = Schemas["ReportTaught"];
type Row = Schemas["ReportTaughtRow"];
type By = "coach" | "club";
const ways: Record<By, { name: string; one: string; many: string }> = { coach: { name: "Coach", one: "coach", many: "coaches" }, club: { name: "Club", one: "club", many: "clubs" } };

const tenth = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
const hours = (minutes: number) => tenth.format(minutes / 60);
/** A small change is said in hours, as minutes would seem much. */
const by_ = (s: Sums) => {
  if (s.before === null || s.before === undefined || (s.percent !== null && s.percent !== undefined)) return change(s);
  const n = s.now - s.before;
  return n ? `${n > 0 ? "+" : "−"}${hours(Math.abs(n))}` : "0";
};
const pay = (s: Sums) => s.pay.map((p) => money(p.amount_minor, p.currency)).join(" + ");

/** What coaches taught: their hours in class, what these come to, and how often they asked for cover. */
export function CoachesReport() {
  const scope = useScope(), today = useToday(), [params, setParams] = useSearchParams();
  const put = (next: Record<string, string | undefined>) => setParams((p) => { for (const [k, v] of Object.entries(next)) if (v) p.set(k, v); else p.delete(k); return p; }, { replace: true });
  const by: By = params.get("by") === "club" && scope.kind !== "club" ? "club" : "coach", asked = askedOf(params), chosen = params.has("days") || asked.from !== undefined;
  const sort = params.get("sort") ?? "name", search = params.get("search") ?? "", [typed, setTyped] = useState(search);
  // Without days the server shows as many as it can for these clubs, up to four weeks.
  const query = { scope: scope.param, by, against: asked.against, ...(asked.from ? { from: asked.from, to: asked.to } : chosen ? { days: Number(asked.days) } : {}), sort, search: search || undefined } as const;
  const q = useQuery({ queryKey: ["reports", "coaches", query], queryFn: async () => ({ ...(await ask(api.GET("/v1/reports/coaches", { params: { query } }))), by }), enabled: scope.all.length > 0, placeholderData: keepPreviousData, staleTime: 60_000 });
  // Clubs are never shown as coaches while the coaches are on their way.
  const r = q.data?.by === by ? q.data : undefined, old = q.isPlaceholderData, open = params.get("open"), row = r?.rows.find((x) => x.id === open), one = ways[by];
  const length = r ? Math.round((Date.parse(r.to) - Date.parse(r.from)) / 86_400_000) + 1 : 28, when = chosen ? asked : { ...asked, days: String(length) }, earlier = earlierOf(when);
  const less = q.error instanceof Failure && q.error.status === 422 ? q.error : undefined;
  const columns = useMemo((): Col<Row>[] => [
    { key: "minutes", name: "Hours in class", width: 176, right: true, sort: "minutes", phone: "right", cell: (x) => <><b>{hours(x.sums.minutes)}</b><span className={by_(x.sums) ? "by" : "by quiet"}>{by_(x.sums) ?? "No data"}</span></>, small: (x) => `${hours(x.sums.minutes)} h` },
    { key: "led", name: "Led", width: 96, right: true, sort: "led", phone: "below", cell: (x) => count(x.sums.led), small: (x) => `${count(x.sums.led)} led` },
    { key: "covered", name: "Covered", width: 112, right: true, sort: "covered", phone: "below", cell: (x) => count(x.sums.covered), small: (x) => `${count(x.sums.covered)} covered` },
    { key: "assisted", name: "Assisted", width: 112, right: true, sort: "assisted", cell: (x) => count(x.sums.assisted) },
    { key: "cover_asked", name: "Asked for cover", width: 144, right: true, sort: "cover_asked", cell: (x) => count(x.sums.cover_asked) },
    { key: "cover_found", name: "Cover found", width: 128, right: true, sort: "cover_found", cell: (x) => count(x.sums.cover_found) },
    { key: "pay", name: "Pay", width: 176, right: true, cell: (x) => pay(x.sums) || <span className="quiet">None</span> },
    { key: "no_rate", name: "Without a rate", width: 136, right: true, sort: "no_rate", cell: (x) => count(x.sums.no_rate) },
    { key: "change", name: "Change", width: 112, right: true, off: true, sort: "change", cell: (x) => by_(x.sums) },
  ], []);
  const layout = useLayout("reports/coaches", columns);
  const rows = r?.rows ?? [], span = r && `${date(r.from)} to ${date(r.to)}`;
  const list: List<Row> = {
    row: (n) => rows[n], need: () => undefined, total: r && { count: rows.length, exact: true }, sums: undefined, markAt: () => undefined, placeOf: () => Promise.resolve(0),
    answers: JSON.stringify(query), ready: r !== undefined, busy: old, error: undefined, again: () => void q.refetch(), loaded: () => rows,
  };
  const views = scope.kind === "club" ? undefined : <nav className="view-line" aria-label="Views">{(["coach", "club"] as const).map((b) => <button type="button" key={b} aria-current={by === b ? "true" : undefined} onClick={() => { setTyped(""); put({ by: b === "club" ? b : undefined, sort: undefined, search: undefined, open: undefined }); }}>By {b}</button>)}</nav>;
  return (
    <Page title="Coaches' hours" fill views={views} actions={<Dates asked={when} put={put} today={today} shown={r} most={r?.most_days ?? 364} />}>
      {less ? (
        <State title={less.field === "scope" ? "Too much at once" : "This cannot be shown"} action={chosen ? <button type="button" className="button" onClick={() => put({ days: undefined, from: undefined, to: undefined })}>Show as much as fits</button> : undefined}>{less.message}</State>
      ) : <>
        <div className="tool-row" role="search" aria-label={one.name}>
          <form onSubmit={(e) => { e.preventDefault(); put({ search: typed.trim() || undefined }); }} className="search-in"><Icon name="search" size={16} /><input type="search" aria-label={`Search ${one.many}`} placeholder={`Search ${one.many}`} value={typed} onChange={(e) => { setTyped(e.target.value); if (!e.target.value) put({ search: undefined }); }} onBlur={() => put({ search: typed.trim() || undefined })} autoComplete="off" spellCheck={false} /></form>
          <fieldset className="switch"><legend className="hidden">Compare with</legend>{([["before", "vs before"], ["year", "vs last year"]] as const).map(([v, name]) => <button type="button" key={v} aria-pressed={asked.against === v} onClick={() => put({ vs: v === "year" ? v : undefined })}>{name}</button>)}</fieldset>
          <span className="how-many" role="status">{r ? r.found > rows.length ? `${count(rows.length)} of ${many(r.found, one.one, one.many)}. Search to find the others.` : many(r.found, one.one, one.many) : "\u00a0"}</span>{r && <span className="how-many wide-only">Updated {clock(r.as_of)}</span>}<Slow waits={q.isPending || old} />
          <span className="right-tools wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
        </div>
        {r && <button type="button" className="report-whole" onClick={() => put({ open: "all" })}>
          <span>All together</span><span><b>{hours(r.total.minutes)}</b> hours in class{by_(r.total) && `, ${by_(r.total)} vs ${earlier}`}</span><span><b>{count(r.total.covered)}</b> covered</span><span><b>{count(r.total.cover_found)}</b> of {count(r.total.cover_asked)} asked for cover found it</span>{r.total.pay.length > 0 && <span><b>{pay(r.total)}</b> pay</span>}{r.total.no_rate > 0 && <span><b>{count(r.total.no_rate)}</b> without a rate</span>}
        </button>}
        <div className="table-box">
          {q.error && !r ? <State error={q.error} again={() => q.refetch()} /> : r && !rows.length ? <State title={search ? `No ${one.one} fits` : "Nobody taught in this span"} action={search ? <button type="button" className="button" onClick={() => { setTyped(""); put({ search: undefined }); }}>Clear the search</button> : undefined} /> : (
            <Table label={one.name} list={list} first={{ name: one.name, width: 264, sort: "name", cell: (x) => x.name }} columns={layout.shown} layout={layout.layout} onLayout={layout.set}
              sort={sort} onSort={(s) => put({ sort: s })} current={open ?? undefined} onOpen={(x) => put({ open: x.id })} to={(x) => { const p = new URLSearchParams(params); p.set("open", x.id); return `?${p}`; }} />
          )}
        </div>
        {r && (open === "all" || row) && (
          <Panel title={row?.name ?? "All together"} about={span} follows onClose={() => put({ open: undefined })}>
            <Behind sums={row?.sums ?? r.total} earlier={earlier} compared={r.clubs_compared < r.clubs ? `${count(r.clubs_compared)} of ${many(r.clubs, "club")}` : undefined} />
            {row && by === "coach" && <><p className="report-link"><Link to={`/coaches/${row.id}`}>Open the coach</Link></p><Rows key={row.id} number="taught" day={r.to} from={r.from} by="coach" its={row.id} scope={scope.param} clubs={scope.kind !== "club"} /></>}
          </Panel>
        )}
      </>}
    </Page>
  );
}

function Behind({ sums: s, earlier, compared }: { sums: Sums; earlier: string; compared?: string }) {
  const facts: [string, string | false | undefined][] = [
    ["Hours in class", hours(s.minutes)], [`Hours vs ${earlier}`, typeof s.before === "number" ? `${hours(s.now)} against ${hours(s.before)}, ${by_(s)}` : "No data"], ["Compared at", typeof s.before === "number" && compared],
    ["Led", count(s.led)], ["Covered for somebody else", count(s.covered)], ["Assisted", count(s.assisted)], ["Asked for cover", count(s.cover_asked)], ["Cover found", count(s.cover_found)],
    ["Pay, at the rate of each day", pay(s) || "None"], ["Classes without a rate, not in the pay", s.no_rate > 0 && count(s.no_rate)],
  ];
  return <><dl className="report-facts">{facts.filter(([, says]) => says).map(([name, says]) => <div key={name}><dt>{name}</dt><dd>{says}</dd></div>)}</dl><p className="quiet report-note">Classes, courses and appointments that were held and are over. Harbor does not know of work outside the schedule.</p></>;
}
