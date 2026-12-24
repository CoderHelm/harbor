import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { clock, count, date, many } from "../../format";
import type { List } from "../../lists";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { type Col, ColumnsButton, Icon, Page, Panel, Slow, State, Table, useLayout } from "../../ui";
import { change } from "./numbers";
import { Rows } from "./rows";
import { askedOf, Dates, earlierOf, OverTime, pointsOf, queryOf } from "./span";
import { Staying } from "./staying";
import "./reports.css";

type Sums = Schemas["ReportMemberSums"];
type Row = Schemas["ReportMembersRow"];
type Day = Schemas["ReportMembersDay"];
type By = "plan" | "club";
const ways: Record<By, { name: string; one: string; many: string }> = { plan: { name: "Plan", one: "plan", many: "plans" }, club: { name: "Club", one: "club", many: "clubs" } };

const plus = (n: number) => (n > 0 ? `+${count(n)}` : n < 0 ? `−${count(-n)}` : "0");
const versus = (s: Sums, what: "members" | "joined" | "left") => (s.against ? change(s.against[what]) : undefined);
const cell = (s: Sums, what: "members" | "joined" | "left") => <><b>{count(s[what])}</b><span className={versus(s, what) ? "by" : "by quiet"}>{versus(s, what) ?? "No data"}</span></>;
const flow = (its: Day[]) => ({ now: its.reduce((n, d) => n + d.joined, 0), before: its.reduce((n, d) => n + d.left, 0), also: { count: its.at(-1)!.members, words: "memberships at the end" } });

/** What there is to know about memberships: how many there are, who came and went, and how long they stay. */
export function Members() {
  const scope = useScope(), [params, setParams] = useSearchParams(), at = params.get("by");
  const views: [key: string, name: string][] = [["plan", "By plan"], ...(scope.kind === "club" ? [] : [["club", "By club"] as [string, string]]), ["stay", "How long they stay"]], on = views.some(([k]) => k === at) ? at : "plan";
  // The days stay when somebody goes from one to another and back.
  const line = <nav className="view-line" aria-label="Views">{views.map(([k, name]) => <button type="button" key={k} aria-current={on === k ? "true" : undefined} onClick={() => setParams((p) => { for (const x of ["sort", "search", "open", "show"]) p.delete(x); if (k === "plan") p.delete("by"); else p.set("by", k); return p; }, { replace: true })}>{name}</button>)}</nav>;
  return on === "stay" ? <Staying views={line} /> : <Counts key={on} views={line} />;
}

/** How many memberships there are, and which came and went in a span, by plan or club. */
function Counts({ views }: { views: ReactNode }) {
  const scope = useScope(), today = useToday(), people = useMay("people.read");
  const [params, setParams] = useSearchParams();
  const put = (next: Record<string, string | undefined>) => setParams((p) => { for (const [k, v] of Object.entries(next)) if (v) p.set(k, v); else p.delete(k); return p; }, { replace: true });
  const by: By = params.get("by") === "club" && scope.kind !== "club" ? "club" : "plan", when = askedOf(params), sort = params.get("sort") ?? "-members", search = params.get("search") ?? "";
  const [typed, setTyped] = useState(search);
  const query = { scope: scope.param, by, ...queryOf(when), sort, search: search || undefined } as const;
  // Before the clubs are known, one club would be taken for all of them.
  const q = useQuery({ queryKey: ["reports", "members", query], queryFn: () => ask(api.GET("/v1/reports/members", { params: { query } })), enabled: scope.all.length > 0, placeholderData: keepPreviousData, staleTime: 60_000 });
  const r = q.data, old = q.isPlaceholderData, open = params.get("open"), row = r?.rows.find((x) => x.id === open), earlier = earlierOf(when), one = ways[by];
  const line = useMemo(() => pointsOf(r?.days ?? [], today, flow), [r, today]);
  const columns = useMemo((): Col<Row>[] => [
    { key: "members", name: "Memberships", width: 184, right: true, sort: "members", phone: "right", cell: (x) => cell(x.sums, "members") },
    { key: "joined", name: "Joined", width: 160, right: true, sort: "joined", phone: "below", cell: (x) => cell(x.sums, "joined"), small: (x) => `${count(x.sums.joined)} joined` },
    { key: "left", name: "Left", width: 160, right: true, sort: "left", phone: "below", cell: (x) => cell(x.sums, "left"), small: (x) => `${count(x.sums.left)} left` },
    { key: "moved", name: "Moved", width: 112, right: true, sort: "moved", cell: (x) => plus(x.sums.moved) },
    { key: "frozen", name: "Frozen", width: 112, right: true, sort: "frozen", cell: (x) => count(x.sums.frozen) },
    { key: "leaving", name: "Will leave", width: 120, right: true, sort: "leaving", cell: (x) => count(x.sums.leaving) },
    { key: "change", name: "Change", width: 112, right: true, off: true, sort: "change", cell: (x) => versus(x.sums, "members") },
    { key: "began", name: "Before the first day", width: 152, right: true, off: true, cell: (x) => count(x.sums.began) },
  ], []);
  const layout = useLayout("reports/members", columns);
  const rows = r?.rows ?? [], span = r && `${date(r.from)} to ${date(r.to)}`;
  const list: List<Row> = {
    row: (n) => rows[n], need: () => undefined, total: r && { count: rows.length, exact: true }, sums: undefined, markAt: () => undefined, placeOf: () => Promise.resolve(0),
    answers: JSON.stringify(query), ready: r !== undefined, busy: old, error: undefined, again: () => void q.refetch(), loaded: () => rows,
  };
  return (
    <Page title="Memberships" fill views={views}
      actions={<Dates asked={when} put={put} today={today} shown={r} />}>
      <div className="report-top">
        <OverTime what="Joined and left" pair={{ also: "Memberships at the end" }} line={line} ready={r !== undefined} old={old} error={q.error} again={() => q.refetch()} about={span} names={["Joined", "Left"]} says={["joined", "left"]}
          note={r && (!r.clubs_compared ? "There were no memberships then to compare with." : r.clubs_compared < r.clubs ? `The changes count only clubs that had memberships then: ${count(r.clubs_compared)} of ${many(r.clubs, "club")}.` : undefined)} />
      </div>
      <div className="tool-row" role="search" aria-label={one.name}>
        <form onSubmit={(e) => { e.preventDefault(); put({ search: typed.trim() || undefined }); }} className="search-in"><Icon name="search" size={16} /><input type="search" aria-label={`Search ${one.many}`} placeholder={`Search ${one.many}`} value={typed} onChange={(e) => { setTyped(e.target.value); if (!e.target.value) put({ search: undefined }); }} onBlur={() => put({ search: typed.trim() || undefined })} autoComplete="off" spellCheck={false} /></form>
        <fieldset className="switch"><legend className="hidden">Compare with</legend>{([["before", "vs before"], ["year", "vs last year"]] as const).map(([v, name]) => <button type="button" key={v} aria-pressed={when.against === v} onClick={() => put({ vs: v === "year" ? v : undefined })}>{name}</button>)}</fieldset>
        <span className="how-many" role="status">{r ? many(rows.length, one.one, one.many) : "\u00a0"}</span>{r && <span className="how-many wide-only">Updated {clock(r.as_of)}</span>}<Slow waits={q.isPending || old} />
        <span className="right-tools wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
      </div>
      {r && <button type="button" className="report-whole" onClick={() => put({ open: "all" })}>
        <span>All together</span><span><b>{count(r.total.members)}</b> memberships{versus(r.total, "members") && `, ${versus(r.total, "members")} vs ${earlier}`}</span><span><b>{count(r.total.joined)}</b> joined</span><span><b>{count(r.total.left)}</b> left</span><span><b>{count(r.total.frozen)}</b> frozen</span><span><b>{count(r.total.leaving)}</b> will leave</span>
      </button>}
      <div className="table-box">
        {q.error && !r ? null : r && !rows.length ? <State title={search ? `No ${one.one} fits` : "No memberships in this span"} action={search ? <button type="button" className="button" onClick={() => { setTyped(""); put({ search: undefined }); }}>Clear the search</button> : undefined} /> : (
          <Table label={one.name} list={list} first={{ name: one.name, width: 264, sort: "name", cell: (x) => x.name }} columns={layout.shown} layout={layout.layout} onLayout={layout.set}
            sort={sort} onSort={(s) => put({ sort: s })} current={open ?? undefined} onOpen={(x) => put({ open: x.id })} to={(x) => { const p = new URLSearchParams(params); p.set("open", x.id); return `?${p}`; }} />
        )}
      </div>
      {r && (open === "all" || row) && (
        <Panel title={row?.name ?? "All together"} about={span} follows onClose={() => put({ open: undefined, show: undefined })}>
          <Behind sums={row?.sums ?? r.total} earlier={earlier} moved={row && by === "plan" ? "Moved from or to another plan or club" : "Moved from or to another club"} from={r.from} to={r.to} />
          {people && <Who shown={params.get("show") === "left" ? "left" : "joined"} put={put}>{(number) => <Rows key={`${open} ${number}`} number={number} day={r.to} from={r.from} by={row && by} its={row?.id} scope={scope.param} clubs={scope.kind !== "club" && !(row && by === "club")} />}</Who>}
        </Panel>
      )}
    </Page>
  );
}

type Fact = [name: string, says: string | null | undefined | false];
/** The numbers of a span as one sum, so that anybody can follow how the last one came about. */
function Behind({ sums: s, earlier, moved, from, to }: { sums: Sums; earlier: string; moved: string; from: string; to: string }) {
  const by = (what: "members" | "joined" | "left") => s.against && `${count(s.against[what].now)} against ${count(s.against[what].before)}, ${versus(s, what)}`;
  const adds: Fact[] = [
    [`Before ${date(from)}`, count(s.began)], ["Joined", plus(s.joined)], ["Left", plus(-s.left)], [moved, s.moved !== 0 && plus(s.moved)], [`After ${date(to)}`, count(s.members)],
  ];
  const more: Fact[] = [
    ["Of these frozen", count(s.frozen)], ["Of these with a last day", count(s.leaving)],
    [`Memberships vs ${earlier}`, by("members") ?? "No data"], [`Joined vs ${earlier}`, by("joined")], [`Left vs ${earlier}`, by("left")],
  ];
  const list = (its: Fact[]) => its.filter(([, says]) => says).map(([name, says]) => <div key={name}><dt>{name}</dt><dd>{says}</dd></div>);
  return <><dl className="report-facts sum">{list(adds)}</dl><dl className="report-facts">{list(more)}</dl></>;
}

function Who({ shown, put, children }: { shown: "joined" | "left"; put: (next: Record<string, string | undefined>) => void; children: (number: string) => ReactNode }) {
  return <><nav className="view-line" aria-label="Who">{(["joined", "left"] as const).map((n) => <button type="button" key={n} aria-current={shown === n ? "true" : undefined} onClick={() => put({ show: n === "left" ? n : undefined })}>{n === "left" ? "Left" : "Joined"}</button>)}</nav>{children(shown)}</>;
}
