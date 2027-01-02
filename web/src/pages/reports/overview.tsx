import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Navigate, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { clock, count, many, weekdayDate } from "../../format";
import { useSearch } from "../../kept";
import type { List } from "../../lists";
import { useByRegion, useClubAsked, useScope } from "../../scope";
import { useMay } from "../../session";
import { Bone, type Col, ColumnsButton, Icon, Loading, Page, Panel, Pop, Slow, State, Table, useLayout, ViewLine } from "../../ui";
import { addDays } from "../../ui/dates";
import { Balances, ClubBalances } from "../balances";
import { SetUpToday, useSetup } from "../set-up";
import { NothingYet } from "../today";
import { useWhoCharges, WhoCharges } from "../who-charges";
import { Attention } from "./attention";
import { DayPicker } from "./day";
import { type Against, against, change, type Compared, type Figure, fill, median, moved, type NumberOf, share, useNumbers, whyNot, whyNotShort } from "./numbers";
import { Rows } from "./rows";
import "./reports.css";

type Club = Schemas["ReportClub"];
/** Where a page looks: the club of a row, or nothing for all of them. */
const ALL = "all";

/** How yesterday went, at every club and at each of them. */
export function Overview() {
  const { all, clubs } = useScope(), begun = useBegun(), asked = useClubAsked(), balances = useSearchParams()[0].get("view") === "balances";
  const reports = useMay("reports.read"), counted = useMay("memberships.read", "schedule.read"), bills = useMay("billing.read"), silent = useWhoCharges();
  useByRegion();
  if (asked) return <Navigate to={balances ? BALANCES : "/"} replace />;
  if (begun === undefined || !silent) return <Page title="Overview" fill={clubs.length !== 1}><div className="report-top"><Loading rows={6} /></div></Page>;
  if (!all.length || !begun) return <NothingYet clubs={all.length} />;
  const day = reports && counted, views = day && bills ? <ViewLine views={[{ key: "day", name: "Yesterday", to: "/", on: !balances }, { key: "balances", name: "Balances", to: BALANCES, on: balances }]} /> : undefined;
  return day && !(bills && balances) ? <Day views={views} /> : <Standing views={views} bills={bills} />;
}
const BALANCES = "/?view=balances";

/** What is owed at each club, and what waits for somebody. */
function Standing({ views, bills }: { views?: ReactNode; bills: boolean }) {
  const { all, clubs, param } = useScope(), one = onlyOf(clubs), top = <><WhoCharges /><SetUpToday /></>;
  if (one) return <Page title="Overview" views={views}><div className="report-top">{top}{bills && <ClubBalances scope={param} />}<Attention club={one.id} /></div></Page>;
  return (
    <Page title="Overview" views={views} fill>
      <div className="balances whole-text">
        <div className="report-top">{top}<Attention club="" scope={param} /></div>
        {bills && <Balances all={all} clubs={clubs} scope={param} />}
      </div>
    </Page>
  );
}

/** The one club that is shown: the one chosen, or the only one somebody looks after. */
const onlyOf = (clubs: Schemas["Club"][]) => (clubs.length === 1 ? clubs[0] : undefined);

/** Whether anybody is a member yet. Only whoever still sets Harbor up is asked, since the guide is their first page until then. */
function useBegun() {
  const setup = useSetup(), left = Boolean(setup.data?.next), [late, setLate] = useState(false);
  const people = useQuery({ queryKey: ["people", "any"], queryFn: () => ask(api.GET("/v1/people", { params: { query: { limit: 1 } } })), enabled: left });
  // The steps stand above the numbers, so they are waited for, but a slow answer holds nothing up.
  useEffect(() => { const t = setTimeout(() => setLate(true), 1500); return () => clearTimeout(t); }, []);
  if ((setup.isLoading && !setup.isFetched && !late) || (left && people.isPending)) return undefined;
  return !left || !people.data || people.data.people.length > 0;
}

function Day({ views }: { views?: ReactNode }) {
  const scope = useScope(), today = useToday();
  const [params, setParams] = useSearch();
  const asked = params.get("day") ?? undefined, by: Against = params.get("vs") === "year" ? "year" : "week";
  const put = (next: Record<string, string | undefined>) => setParams((p) => { for (const [k, v] of Object.entries(next)) if (v) p.set(k, v); else p.delete(k); return p; }, { replace: true });
  const query = { scope: scope.param, day: asked };
  // Before the clubs are known, one club would be taken for all of them.
  const q = useQuery({ queryKey: ["reports", "overview", query], queryFn: () => ask(api.GET("/v1/reports/overview", { params: { query } })), enabled: scope.all.length > 0, placeholderData: keepPreviousData, staleTime: 60_000 });
  const usual = addDays(today, -1), day = asked ?? q.data?.day ?? usual;
  // It looks at a whole year, so it comes after the numbers and never holds them up.
  const odd = useQuery({ queryKey: ["reports", "unusual", scope.param, day], queryFn: () => ask(api.GET("/v1/reports/unusual", { params: { query: { scope: scope.param, day } } })), enabled: Boolean(q.data) && !q.isPlaceholderData, staleTime: 300_000 });
  const about = useNumbers();
  const its = onlyOf(scope.clubs), one = its !== undefined, number = params.get("number") ?? "", open = params.get("open");
  const unusual = (code: string, club?: string) => odd.data?.find((u) => u.code === code && (u.club_id ?? undefined) === (club ?? (scope.kind === "club" ? scope.id : undefined)))?.unusual;
  const show = (club: string, code: string) => put({ open: club, number: code });

  const numbers = q.data?.numbers, first = numbers?.find((n) => n.code === number) ?? numbers?.[0];
  const compared = q.data ? comparedAt(q.data) : { week: 0, year: 0 };
  const strip = q.error && !q.data ? <State error={q.error} again={() => q.refetch()} /> : (
    <ul className={q.isPlaceholderData ? "report-numbers old" : "report-numbers"} aria-label={weekdayDate(day)} aria-busy={!numbers || q.isPlaceholderData}>
      {numbers ? numbers.map((f) => <Tile key={f.code} of={f} its={about.find((n) => n.code === f.code)} compared={compared} unusual={unusual(f.code)} pressed={one ? first?.code === f.code : open === ALL && number === f.code} onPress={() => (one ? put({ number: f.code }) : show(ALL, f.code))} />)
        : about.map((n) => <li key={n.code}><div className="tile"><span className="name">{n.name}</span><b><Bone width="5ch" /></b><span className="vs"><Bone width="16ch" /></span>{n.code === "attendance" && <span className="vs"><Bone width="15ch" /></span>}</div></li>)}
    </ul>
  );
  // The largest changes stand first, so the table comes with what is unusual and is never put in another order under the hand.
  const kept = useRef<{ clubs: Club[]; odd?: Schemas["ReportUnusual"][] }>(undefined), settled = Boolean(q.data) && !q.isPlaceholderData && odd.isFetched;
  if (settled) kept.current = { clubs: q.data!.clubs, odd: odd.data };
  const table = kept.current;
  const row = q.data?.clubs.find((c) => c.id === open);
  return (
    <Page title="Overview" views={views} fill={!one} beside={q.data && !one && <ComparedClubs of={q.data} />} actions={<DayPicker day={day} today={today} usual={usual} onChange={(d) => put({ day: d })} />}>
      <div className="report-top">
        <WhoCharges />
        <SetUpToday />
        {strip}
        <Attention club={its?.id ?? ""} scope={its ? undefined : scope.param} />
      </div>
      {one ? first && (
        <section className="report-one">
          <h2>{about.find((n) => n.code === first.code)?.name}</h2>
          <Rows number={first.code} day={day} scope={scope.param} clubs={false} wide />
        </section>
      ) : <Clubs clubs={table?.clubs} old={!settled} error={q.data ? undefined : q.error} again={() => q.refetch()} numbers={about} by={by} onBy={(v) => put({ vs: v === "year" ? v : undefined })} odd={table?.odd} open={open ?? undefined} onOpen={(id, code) => show(id, code ?? (number || first?.code || ""))} updated={q.data?.as_of} />}
      {!one && open && first && (open === ALL || row) && (
        <Panel title={open === ALL ? scope.name : row!.name} about={weekdayDate(day)} follows onClose={() => put({ open: undefined, number: undefined })}>
          <Beside figures={open === ALL ? numbers! : row!.numbers} its={about} number={number} onNumber={(code) => put({ number: code })} day={day} scope={open === ALL ? scope.param : `club:${open}`} clubs={open === ALL} />
        </Panel>
      )}
    </Page>
  );
}

/** One number of the day. A press shows its rows, and the sign beside its name says what is counted. */
function Tile({ of: f, its, compared, unusual, pressed, onPress }: { of: Figure; its?: NumberOf; compared: Record<Against, number>; unusual?: string; pressed: boolean; onPress: () => void }) {
  const attended = f.code === "attendance";
  return (
    <li>
      <button type="button" className="tile" aria-pressed={pressed} onClick={onPress}>
        <span className="name">{its?.name}</span>
        <b>{count(f.value)}{unusual && <em className="unusual">Unusual</em>}</b>
        <span className="versus"><Versus of={f.week} words={against.week} all={compared.week} /><Versus of={f.year} words={against.year} all={compared.year} /></span>
        {attended && <span className="versus">
          <span className="vs">{share(fill(f)) ? <><b>{share(fill(f))}</b><span>fill rate</span></> : <span>No classes</span>}</span>
          {f.also.not_marked! > 0 && <span className="vs"><b>{count(f.also.not_marked!)}</b><span>not marked</span></span>}
        </span>}
      </button>
      {its?.about && <About of={its} />}
    </li>
  );
}

function Versus({ of: c, words, all }: { of: Compared; words: string; /** How many clubs the page says are compared. */ all: number }) {
  const by = change(c), named = <><span className="wide-only">{words}</span><span className="only-small">{words.replace("vs last ", "")}</span></>;
  return <span className="vs">{by ? <><b>{by}</b><span>{named}{c.clubs !== all && `, ${many(c.clubs, "club")}`}</span></> : <span>{named}: {c.why === "before_harbor" ? "No data" : whyNot(c)}</span>}</span>;
}

/** At how many clubs a day can be compared, by the number that has the most. */
const comparedAt = (o: Schemas["ReportOverview"]): Record<Against, number> => ({ week: Math.max(0, ...o.numbers.map((n) => n.week.clubs)), year: Math.max(0, ...o.numbers.map((n) => n.year.clubs)) });

/** Said once for the page when some clubs cannot be compared, with the reasons on a press and while the mouse or the keys are on it. */
function ComparedClubs({ of: o }: { of: Schemas["ReportOverview"] }) {
  const at = comparedAt(o);
  if (at.week >= o.clubs.length && at.year >= o.clubs.length) return null;
  const why = new Map<string, string[]>();
  for (const c of o.clubs) for (const k of ["week", "year"] as const) { const f = c.numbers[0]?.[k]; if (f?.why) why.set(whyNot(f), [...(why.get(whyNot(f)) ?? []), c.name]); }
  return <Said label="Why some clubs are not compared" says={<ul>{[...why].map(([says, its]) => <li key={says}>{says}: {its.length < 4 ? its.join(", ") : many(its.length, "club")}</li>)}</ul>}>Compared: {many(at.week, "club")} last week, {count(at.year)} last year</Said>;
}

/** What a number counts, on a press and while the keys are on it. */
const About = ({ of: its }: { of: NumberOf }) => <Said className="about-number" label={`What ${its.name} counts`} says={its.about} />;

function Said({ label, says, className, children }: { label: string; says: ReactNode; className?: string; children?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const hover = children !== undefined;
  return (
    <span className={className}>
      <button
        type="button" ref={button} className={hover ? "tell-why" : "icon-button"} aria-label={hover ? undefined : label} aria-expanded={open} onClick={() => setOpen(true)} onBlur={() => setOpen(false)}
        onFocus={(e) => { if (e.currentTarget.matches(":focus-visible")) setOpen(true); }} onMouseEnter={hover ? () => setOpen(true) : undefined} onMouseLeave={hover ? () => setOpen(false) : undefined}
        onKeyDown={(e) => { if (e.key === "Escape" && open) { e.preventDefault(); setOpen(false); } }}
      >{children ?? <Icon name="help" size={15} />}</button>
      {open && <Pop at={button} className="says-number" role="status" onClose={() => setOpen(false)}>{says}</Pop>}
    </span>
  );
}

function Beside({ figures, its, number, onNumber, day, scope, clubs }: { figures: Figure[]; its?: NumberOf[]; number: string; onNumber: (code: string) => void; day: string; scope?: string; clubs: boolean }) {
  const f = figures.find((x) => x.code === number) ?? figures[0];
  if (!f) return null;
  const about = its?.find((n) => n.code === f.code);
  return (
    <>
      <nav className="view-line" aria-label="Numbers">{figures.map((x) => <button type="button" key={x.code} aria-current={x === f ? "true" : undefined} onClick={() => onNumber(x.code)}>{its?.find((n) => n.code === x.code)?.name} {count(x.value)}</button>)}</nav>
      <p className="report-says">{about?.about}</p>
      <dl className="report-facts">
        {([["week", f.week], ["year", f.year]] as const).map(([k, c]) => <div key={k}><dt>{against[k]}, {weekdayDate(c.on)}</dt><dd>{change(c) === undefined ? <span className="quiet">{whyNot(c)}</span> : <>{count(c.before!)}<b>{change(c)}</b></>}</dd></div>)}
        {about?.also.filter((a) => f.also[a.code] !== undefined).map((a) => <div key={a.code}><dt>{a.name}</dt><dd>{count(f.also[a.code]!)}</dd></div>)}
      </dl>
      <Rows key={`${f.code} ${scope}`} number={f.code} day={day} scope={scope} clubs={clubs} />
    </>
  );
}

/** What comes with class attendance and has a column of its own. */
const parts: [key: string, name: string, width: number, /** What leaves first where there is no room. */ spare: number][] = [["classes", "Classes", 104, 1], ["no_shows", "No-shows", 112, 4], ["late_cancellations", "Late cancellations", 152, 2], ["not_marked", "Not marked", 120, 3]];

/** The order without choosing one: what is unusual, then what changed the most. */
const LARGEST = "change";
const names = new Intl.Collator(undefined, { numeric: true });

function Clubs({ clubs, old, error, again, numbers, by, onBy, odd, open, onOpen, updated }: { clubs?: Club[]; old: boolean; error: unknown; again: () => void; numbers: NumberOf[]; by: Against; onBy: (by: Against) => void; odd?: Schemas["ReportUnusual"][]; open?: string; onOpen: (club: string, code?: string) => void; updated?: string }) {
  const { regions } = useScope();
  const [params, setParams] = useSearch();
  const sort = params.get("sort") ?? LARGEST, [typed, setTyped] = useState("");
  const figure = (c: Club, code: string) => c.numbers.find((n) => n.code === code);
  const regionOf = useMemo(() => new Map(regions.flatMap((r) => r.own.map((id) => [id, r.name]))), [regions]);
  const isOdd = useCallback((code: string, club: string) => Boolean(odd?.some((u) => u.code === code && u.club_id === club)), [odd]);
  const middle = useMemo(() => share(median((clubs ?? []).map((c) => fill(figure(c, "attendance"))))), [clubs]);

  const columns = useMemo((): Col<Club>[] => [
    ...(regionOf.size ? [{ key: "region", name: "Region", width: 140, spare: 5, sort: "region", cell: (c: Club) => regionOf.get(c.id) }] : []),
    ...numbers.map((n, at): Col<Club> => ({
      key: n.code, name: n.name, width: 176, right: true, sort: n.code, phone: at ? "below" : "right",
      ...(at ? { small: (c: Club) => <>{isOdd(n.code, c.id) && <em className="unusual">Unusual</em>}{n.name} <b>{count(figure(c, n.code)?.value ?? 0)}</b></> } : {}),
      cell: (c) => {
        const f = figure(c, n.code);
        return f && <span className="of-day">
          {isOdd(n.code, c.id) && <em className="unusual">Unusual</em>}
          <button type="button" className="number" onClick={() => onOpen(c.id, n.code)} aria-label={`${n.name} ${count(f.value)} at ${c.name}`}>{count(f.value)}</button>
          <span className={change(f[by]) === undefined ? "by quiet" : "by"} title={change(f[by]) === undefined ? whyNot(f[by]) : against[by]}>{change(f[by]) ?? whyNotShort(f[by])}</span>
        </span>;
      },
    })),
    ...(numbers.some((n) => n.code === "attendance") ? [
      { key: "fill", name: middle ? `Fill rate, median ${middle}` : "Fill rate", width: 176, right: true, sort: "fill", cell: (c: Club) => share(fill(figure(c, "attendance"))) },
      ...parts.map(([key, name, width, spare]): Col<Club> => ({ key, name, width, spare, right: true, sort: key, cell: (c) => { const n = figure(c, "attendance")?.also[key]; return n === undefined ? undefined : count(n); } })),
    ] : []),
    ...numbers.map((n): Col<Club> => ({ key: `${n.code}-change`, name: `${n.name}, change`, width: 176, right: true, off: true, sort: `${n.code}-change`, cell: (c) => { const f = figure(c, n.code); return f && (change(f[by]) ?? <span className="quiet">{whyNotShort(f[by])}</span>); } })),
  ], [regionOf, numbers, by, middle, isOdd, onOpen]);
  const layout = useLayout("reports/overview", columns);

  const rows = useMemo(() => {
    const words = typed.toLowerCase().split(/\s+/).filter(Boolean), found = (clubs ?? []).filter((c) => { const its = `${c.name} ${regionOf.get(c.id) ?? ""}`.toLowerCase(); return words.every((w) => its.includes(w)); });
    const value = (c: Club, key: string): number | string | undefined => {
      if (key === "name") return c.name;
      if (key === "region") return regionOf.get(c.id) ?? "";
      if (key === "fill") return fill(figure(c, "attendance"));
      if (key === LARGEST) return -moved(c.numbers, by) - (c.numbers.some((n) => isOdd(n.code, c.id)) ? 1e6 : 0);
      if (parts.some(([part]) => part === key)) return figure(c, "attendance")?.also[key];
      const f = figure(c, key.replace("-change", ""));
      return !key.endsWith("-change") ? f?.value : f && f[by].before !== null && f[by].before !== undefined ? f[by].now - f[by].before : undefined;
    };
    const order = sort.split(",").map((s) => [s.replace(/^-/, ""), s.startsWith("-") ? -1 : 1] as const);
    return found.toSorted((a, b) => {
      for (const [key, down] of [...order, ["name", 1] as const]) {
        const x = value(a, key), y = value(b, key);
        // What cannot be compared stands at the end, whichever way it is sorted.
        const n = x === undefined || y === undefined ? Number(x === undefined) - Number(y === undefined) : (typeof x === "string" ? names.compare(x, String(y)) : x - Number(y)) * down;
        if (n) return n;
      }
      return 0;
    });
  }, [clubs, regionOf, typed, sort, by, isOdd]);
  const list: List<Club> = {
    row: (n) => rows[n], need: () => undefined, total: clubs && { count: rows.length, exact: true }, sums: undefined, markAt: () => undefined, placeOf: () => Promise.resolve(0),
    answers: `${typed} ${sort}`, ready: clubs !== undefined, busy: old, error: undefined, again, loaded: () => rows,
  };
  return (
    <>
      <div className="tool-row" role="search" aria-label="Clubs">
        <span className="search-in"><Icon name="search" size={16} /><input type="search" aria-label="Search clubs" placeholder={regionOf.size ? "Club or region" : "Name of a club"} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} /></span>
        <fieldset className="switch"><legend className="hidden">Compare with</legend>{(["week", "year"] as const).map((v) => <button type="button" key={v} aria-pressed={by === v} onClick={() => onBy(v)}>{against[v]}</button>)}</fieldset>
        <button type="button" className="toggle" aria-pressed={sort === LARGEST} onClick={() => setParams((p) => { p.delete("sort"); return p; }, { replace: true })}>Largest change first</button>
        <span className="how-many" role="status">{clubs ? `${count(rows.length)} ${rows.length === 1 ? "club" : "clubs"}` : "\u00a0"}</span>{updated && <span className="how-many wide-only">Updated {clock(updated)}</span>}<Slow waits={!clubs && !error} />
        <span className="right-tools wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
      </div>
      <div className="table-box">
        {error ? <State error={error} again={again} /> : list.ready && !rows.length ? <State title="No clubs match" action={<button type="button" className="button" onClick={() => setTyped("")}>Clear the search</button>} /> : (
          <Table label="Clubs" list={list} first={{ name: "Club", width: 264, sort: "name", cell: (c) => c.name, also: (c) => (c.day_over ? undefined : "Day not over") }} columns={layout.shown} layout={layout.layout} onLayout={layout.set}
            sort={sort} onSort={(s) => setParams((p) => { p.set("sort", s); return p; }, { replace: true })} current={open} onOpen={(c) => onOpen(c.id)} to={(c) => `?open=${c.id}`} />
        )}
      </div>
    </>
  );
}
