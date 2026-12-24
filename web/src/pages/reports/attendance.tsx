import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useToday } from "../../club";
import { clock, count, date, many } from "../../format";
import type { List } from "../../lists";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { type Col, ColumnsButton, Icon, Page, Panel, Slow, State, Table, useLayout } from "../../ui";
import { change } from "./numbers";
import { Rows } from "./rows";
import { askedOf, Dates, earlierOf, OverTime, pointsOf, queryOf } from "./span";
import "./reports.css";

type Sums = Schemas["ReportAttended"];
type Row = Schemas["ReportAttendedRow"];
type Day = Schemas["ReportAttendedDay"];
type By = "class" | "room" | "hour" | "weekday" | "club" | "coach";
const ways: Record<By, { name: string; one: string; many: string }> = {
  class: { name: "Class", one: "class", many: "classes" }, room: { name: "Room", one: "room", many: "rooms" }, hour: { name: "Hour", one: "hour", many: "hours" },
  weekday: { name: "Weekday", one: "weekday", many: "weekdays" }, club: { name: "Club", one: "club", many: "clubs" }, coach: { name: "Coach", one: "coach", many: "coaches" },
};

const whole = new Intl.NumberFormat(undefined, { style: "percent", maximumFractionDigits: 0 }), tenth = new Intl.NumberFormat(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const rate = (s: Sums) => (s.places ? whole.format(s.booked / s.places) : undefined);
const average = (s: Sums) => (s.classes > s.not_marked ? tenth.format(s.came / (s.classes - s.not_marked)) : undefined);
const hour = new Intl.DateTimeFormat(undefined, { hour: "numeric", timeZone: "UTC" }), weekday = new Intl.DateTimeFormat(undefined, { weekday: "long", timeZone: "UTC" });
/** The server names hours and weekdays for programs. People read them the way they are used to. */
const nameOf = (r: Row, by: By) => (by === "hour" ? hour.format(Date.UTC(1970, 0, 1, Number(r.id))) : by === "weekday" ? weekday.format(Date.UTC(1970, 0, 4 + Number(r.id))) : r.name);

/** Only days that can be compared, where these are enough to speak for all. */
function cameOf(compared: boolean) {
  const had = (d: Day) => compared && d.before !== null && d.before !== undefined;
  return (its: Day[]) => ({ now: its.reduce((n, d) => n + (compared ? d.now : d.came), 0), before: its.some(had) ? its.reduce((n, d) => n + (d.before ?? 0), 0) : null });
}

/** Who came to the classes of a span, split one way, against an earlier span. */
export function Attendance() {
  const scope = useScope(), today = useToday(), leads = useMay("schedule.write");
  const [params, setParams] = useSearchParams();
  const put = (next: Record<string, string | undefined>) => setParams((p) => { for (const [k, v] of Object.entries(next)) if (v) p.set(k, v); else p.delete(k); return p; }, { replace: true });
  const known = (params.get("by") ?? "class") as By, by: By = known in ways && (known !== "coach" || leads) ? known : "class";
  const when = askedOf(params), { against, days, from } = when;
  const usual = by === "class" || by === "room" || by === "club" ? "-came" : "name", sort = params.get("sort") ?? usual, search = params.get("search") ?? "";
  const [typed, setTyped] = useState(search);
  const query = { scope: scope.param, by, ...queryOf(when), sort, search: search || undefined } as const;
  // Before the clubs are known, one club would be taken for all of them.
  const q = useQuery({ queryKey: ["reports", "attendance", query], queryFn: async () => ({ ...(await ask(api.GET("/v1/reports/attendance", { params: { query } }))), by }), enabled: scope.all.length > 0, placeholderData: keepPreviousData, staleTime: 60_000 });
  const r = q.data, old = q.isPlaceholderData, open = params.get("open");
  // While the next answer is on its way, the rows in sight are still those of the split before.
  const its = r?.by ?? by;
  // The server says when a split would read more classes than somebody should wait for.
  const less = q.error instanceof Failure && q.error.status === 422 ? q.error : undefined;
  const row = open === "all" ? undefined : r?.rows.find((x) => x.id === open);
  const earlier = earlierOf(when), compared = typeof r?.total.before === "number";
  const line = useMemo(() => pointsOf(r?.days ?? [], today, cameOf(compared)), [r, today, compared]);
  const shows = [...(["class", "room", "hour", "weekday"] as const), ...(scope.kind === "club" ? [] : ["club" as const]), ...(leads ? ["coach" as const] : [])];

  // Some splits read every class one by one. What they can show at once is said on them, and choosing one never asks for more.
  const most = (b: By) => r?.limits.find((l) => l.by === b)?.days ?? 364, length = from ? r?.days.length ?? 0 : Number(days);
  const short = (n: number) => (n % 7 ? many(n, "day") : n === 7 ? "1 week" : `${n / 7} weeks`);
  const fits = (b: By) => (most(b) < length ? { days: String(most(b)), from: undefined, to: undefined } : {});

  const middle = r?.median_fill === null || r?.median_fill === undefined ? "" : `, median ${whole.format(r.median_fill)}`;
  const columns = useMemo((): Col<Row>[] => [
    { key: "classes", name: "Classes", width: 104, right: true, sort: "classes", cell: (x) => count(x.sums.classes) },
    { key: "came", name: "Came", width: 168, right: true, sort: "came", phone: "right", cell: (x) => <><b>{count(x.sums.came)}</b><span className={change(x.sums) ? "by" : "by quiet"}>{change(x.sums) ?? "No data"}</span></> },
    { key: "average", name: "Average per class", width: 144, right: true, sort: "average", cell: (x) => average(x.sums) },
    { key: "fill", name: `Fill rate${middle}`, width: 176, right: true, sort: "fill", phone: "below", cell: (x) => rate(x.sums), small: (x) => <>{rate(x.sums)} fill rate</> },
    { key: "booked", name: "Booked", width: 104, right: true, sort: "booked", cell: (x) => count(x.sums.booked) },
    { key: "no_shows", name: "No-shows", width: 112, right: true, sort: "no_shows", phone: "below", cell: (x) => count(x.sums.no_shows), small: (x) => many(x.sums.no_shows, "no-show") },
    { key: "late_cancellations", name: "Late cancellations", width: 152, right: true, sort: "late_cancellations", cell: (x) => count(x.sums.late_cancellations) },
    { key: "not_marked", name: "Not marked", width: 120, right: true, sort: "not_marked", cell: (x) => count(x.sums.not_marked) },
    { key: "places", name: "Places", width: 104, right: true, off: true, sort: "places", cell: (x) => count(x.sums.places) },
    { key: "change", name: "Change", width: 104, right: true, off: true, sort: "change", cell: (x) => change(x.sums) },
  ], [middle]);
  const layout = useLayout("reports/attendance", columns);
  const rows = r?.rows ?? [];
  const list: List<Row> = {
    row: (n) => rows[n], need: () => undefined, total: r && { count: rows.length, exact: true }, sums: undefined, markAt: () => undefined, placeOf: () => Promise.resolve(0),
    answers: JSON.stringify(query), ready: r !== undefined, busy: old, error: undefined, again: () => void q.refetch(), loaded: () => rows,
  };
  const span = r && `${date(r.from)} to ${date(r.to)}`, one = ways[by];
  return (
    <Page title="Attendance" fill views={<nav className="view-line" aria-label="Split by">{shows.map((b) => <button type="button" key={b} aria-current={by === b ? "true" : undefined} onClick={() => { setTyped(""); put({ by: b === "class" ? undefined : b, sort: undefined, search: undefined, open: undefined, ...fits(b) }); }}>{ways[b].name}{most(b) < 364 && <>{" "}<small>up to {short(most(b))}</small></>}</button>)}</nav>}
      actions={<Dates asked={when} put={put} today={today} shown={r} most={most(by)} />}>
      {less ? (
        <State title={less.field === "scope" ? "Too much at once" : less.field === "sums" ? "These days are being added up" : "This cannot be shown"} action={days !== "7" || from ? <button type="button" className="button" onClick={() => put({ days: "7", from: undefined, to: undefined })}>Show the last 7 days</button> : undefined}>{less.message}</State>
      ) : <>
      <div className="report-top">
        <OverTime what="People who came" line={line} ready={r !== undefined} old={old} error={q.error} again={() => q.refetch()} about={r && (compared ? `${span}, against ${date(r.before_from)} to ${date(r.before_to)}` : span)}
          names={["These days", against === "year" ? "A year before" : "Before"]} says={["came", against === "year" ? "a year before" : "before"]}
          note={r && (r.clubs_compared < r.clubs || !compared) ? !r.clubs_compared ? "There were no classes then to compare with." : !compared ? `Fewer than half of these people came on days that can be compared with ${earlier}, so no change is shown.` : `The line and the changes count only days on which a club had classes in both spans: ${count(r.clubs_compared)} of ${many(r.clubs, "club")}.` : undefined} />
      </div>
      <div className="tool-row" role="search" aria-label={one.name}>
        <form onSubmit={(e) => { e.preventDefault(); put({ search: typed.trim() || undefined }); }} className="search-in"><Icon name="search" size={16} /><input type="search" aria-label={`Search ${one.many}`} placeholder={`Search ${one.many}`} value={typed} onChange={(e) => { setTyped(e.target.value); if (!e.target.value) put({ search: undefined }); }} onBlur={() => put({ search: typed.trim() || undefined })} autoComplete="off" spellCheck={false} /></form>
        <fieldset className="switch"><legend className="hidden">Compare with</legend>{([["before", "vs before"], ["year", "vs last year"]] as const).map(([v, name]) => <button type="button" key={v} aria-pressed={against === v} onClick={() => put({ vs: v === "year" ? v : undefined })}>{name}</button>)}</fieldset>
        <span className="how-many" role="status">{r ? r.found > rows.length ? `${count(rows.length)} of ${many(r.found, one.one, one.many)}. Search to find the others.` : many(r.found, one.one, one.many) : "\u00a0"}</span>{r && <span className="how-many wide-only">Updated {clock(r.as_of)}</span>}<Slow waits={q.isPending || old} />
        <span className="right-tools wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
      </div>
      {r && <button type="button" className="report-whole" onClick={() => put({ open: "all" })}>
        <span>All together</span><span><b>{count(r.total.came)}</b> came{change(r.total) && `, ${change(r.total)} vs ${earlier}`}</span><span><b>{count(r.total.classes)}</b> classes</span><span><b>{average(r.total) ?? "0"}</b> per class</span><span><b>{rate(r.total) ?? "0%"}</b> fill rate</span><span><b>{count(r.total.no_shows)}</b> no-shows</span>
      </button>}
      <div className="table-box">
        {q.error && r === undefined ? null : r && !rows.length ? <State title={search ? `No ${one.one} fits` : "No classes in this span"} action={search ? <button type="button" className="button" onClick={() => { setTyped(""); put({ search: undefined }); }}>Clear the search</button> : undefined} /> : (
          <Table label={one.name} list={list} first={{ name: one.name, width: by === "room" ? 320 : 264, sort: "name", cell: (x) => nameOf(x, its), also: (x) => x.club_name }} columns={layout.shown} layout={layout.layout} onLayout={layout.set}
            sort={sort} onSort={(s) => put({ sort: s })} current={open ?? undefined} onOpen={(x) => put({ open: x.id })} to={(x) => { const p = new URLSearchParams(params); p.set("open", x.id); return `?${p}`; }} />
        )}
      </div>
      </>}
      {r && (open === "all" || row) && (
        <Panel title={row ? nameOf(row, its) : "All together"} about={row?.club_name ? `${row.club_name}, ${span}` : span} follows onClose={() => put({ open: undefined })}>
          <Behind sums={row?.sums ?? r.total} earlier={earlier} />
          <Rows key={open} number="attendance" day={r.to} from={r.from} by={row && its} its={row?.id} scope={scope.param} clubs={scope.kind !== "club" && its !== "club"} />
        </Panel>
      )}
    </Page>
  );
}

function Behind({ sums: s, earlier }: { sums: Sums; earlier: string }) {
  const facts: [name: string, says: string][] = [
    ["Came", count(s.came)], [`Came vs ${earlier}`, s.before === null || s.before === undefined ? "No data" : `${count(s.now)} against ${count(s.before)}, ${change(s)}`], ["Classes", count(s.classes)], ["Average per class, of those marked", average(s) ?? "None marked"],
    ["Booked", `${count(s.booked)} of ${many(s.places, "place")}${rate(s) ? `, ${rate(s)}` : ""}`], ["No-shows", count(s.no_shows)], ["Late cancellations", count(s.late_cancellations)], ["Classes not marked", count(s.not_marked)],
  ];
  return <dl className="report-facts">{facts.map(([name, says]) => <div key={name}><dt>{name}</dt><dd>{says}</dd></div>)}</dl>;
}
