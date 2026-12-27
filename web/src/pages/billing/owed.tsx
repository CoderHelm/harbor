import { useQueries, useQuery } from "@tanstack/react-query";
import { useEffect, useReducer, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, read, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count, date, many, money } from "../../format";
import type { Answer, List } from "../../lists";
import { type Col, ColumnsButton, Icon, Page, Panel, State, Table, useLayout, type View, ViewLine } from "../../ui";
import { useMay } from "../../session";
import { after, BalanceOf, happened } from "./balance";
import { ToDecide } from "./decide";
import { Contact, type Person } from "../lists/shared";

/** One payer at one club. A company is one as well. */
type Row = { id: string; its: Schemas["Debt"] };

/** What waits for somebody at the club. The list of who owes has no conditions for these. */
const besides = [["decide", "To decide"], ["person", "To call"], ["promised", "Promised"], ["blocked", "Asked at the door"], ["write_off", "Write offs"], ["all", "With companies"]].map(([filter, name]) => ({ to: `/owed?filter=${filter}`, name: name!, later: filter !== "decide" }));

/** The same, with how many payers have waited for more than a week until somebody decides. */
export function useBesides(club: string) {
  const sees = useMay("billing.read");
  const q = useQuery({ queryKey: ["billing", "failures", "long", club], enabled: sees, queryFn: () => ask(api.GET("/v1/billing/failures", { params: { query: { club_id: club || undefined, waits_long: true } } })) });
  const waits = new Set(q.data?.map((f) => f.account_id)).size;
  return besides.map((b) => ({ ...b, waits: b.later ? undefined : waits }));
}

const columns: Col<Row>[] = [
  { key: "club", name: "Club", width: 215, cell: ({ its: d }) => d.club, phone: "below" },
  { key: "owes", name: "Owes", width: 115, right: true, cell: ({ its: d }) => money(d.open_minor, d.currency), phone: "right" },
  { key: "due", name: "Due now", width: 100, right: true, off: true, cell: ({ its: d }) => money(d.due_minor, d.currency) },
  { key: "days", name: "Days late", width: 100, right: true, cell: ({ its: d }) => (d.days ? count(d.days) : null), phone: "below", small: ({ its: d }) => (d.days ? `${many(d.days, "day")} late` : null) },
  { key: "happened", name: "What happened", width: 190, cell: ({ its: d }) => happened(d) },
  { key: "next", name: "Next", width: 130, cell: ({ its: d }) => after(d)[0] },
  { key: "on", name: "When", width: 110, cell: ({ its: d }) => after(d)[1] },
  { key: "promised", name: "Promised for", width: 125, cell: ({ its: d }) => d.promised_on && date(d.promised_on) },
  { key: "tries", name: "Tries", width: 80, right: true, off: true, cell: ({ its: d }) => d.tries || null },
];
const PAGE = 200;

/** The debts of one kind, in the order they need somebody. It asks for the parts that are looked at. */
function useDebts(filter: string, club: string, search: string, on: boolean): List<Row> & { said?: string; first?: Schemas["DebtPage"] } {
  const answers = JSON.stringify([filter, club, search]);
  const asked = useRef({ answers, pages: new Set([0]) }), [, draw] = useReducer((n: number) => n + 1, 0);
  if (asked.current.answers !== answers) asked.current = { answers, pages: new Set([0]) };
  const pages = [...asked.current.pages];
  const all = useQueries({
    queries: pages.map((n) => ({
      queryKey: ["billing", "debts", club, filter, search, n], enabled: on, placeholderData: n ? undefined : (was: Schemas["DebtPage"] | undefined) => was,
      queryFn: () => ask(api.GET("/v1/billing/debts", { params: { query: { club_id: club || undefined, filter: filter === "all" ? undefined : filter, search: search || undefined, offset: n * PAGE, limit: PAGE } } })),
    })),
  });
  const first = all[0]!, total = first.data?.count ?? 0;
  const row = (n: number): Row | undefined => { const d = all[pages.indexOf(Math.floor(n / PAGE))]?.data?.debts[n % PAGE]; return d && { id: d.account_id, its: d }; };
  return {
    row, answers, ready: first.data !== undefined, busy: first.isPlaceholderData, error: first.error ?? undefined,
    total: first.data && { count: total, exact: true }, sums: first.data && { owes: first.data.total }, adding: undefined, add: () => undefined, said: first.data && who(first.data), first: first.data,
    need: (from, to) => { const has = asked.current.pages, was = has.size; for (let n = Math.floor(from / PAGE); n * PAGE <= Math.min(to, total - 1); n++) has.add(n); if (has.size > was) draw(); },
    markAt: () => undefined, placeOf: async () => 0, again: () => void first.refetch(), loaded: () => all.flatMap((q) => q.data?.debts ?? []).map((d) => ({ id: d.account_id, its: d })),
  };
}
const who = (q: Schemas["DebtPage"]) => [(q.people || !q.companies) && many(q.people, "person", "people"), q.companies > 0 && many(q.companies, "company", "companies")].filter(Boolean).join(" and ");

/** Who has to be called, who promised to pay, and what somebody has to decide. */
export function Collecting({ filter, views }: { filter: string; views: View[] }) {
  const { id: club, clubs } = useClub(), [params, setParams] = useSearchParams(), search = params.get("search") ?? "";
  const also = useBesides(club);
  const line = (
    <ViewLine views={[...views.map((v, n) => ({ ...v, to: n ? `/owed?view=${v.id}` : "/owed" })), ...also].map((v) => ({ key: v.to, name: v.name, to: v.to, later: v.later, waits: "waits" in v ? v.waits : undefined, on: v.to.endsWith(`filter=${filter}`) }))} />
  );
  // Whoever has to be called has no day on which Harbor goes on.
  const its = columns.filter((c) => (c.key !== "club" || (!club && clubs.length !== 1)) && (c.key !== "on" || filter !== "person")), layout = useLayout("debts", its);
  const list = useDebts(filter, club, search, filter !== "decide");
  const [typed, setTyped] = useState(search), [open, setOpen] = useState<Row>();
  useEffect(() => {
    if (typed.trim() === search) return;
    const t = setTimeout(() => setParams((p) => { if (typed.trim()) p.set("search", typed.trim()); else p.delete("search"); return p; }, { replace: true }), 180);
    return () => clearTimeout(t);
  }, [typed, search, setParams]);
  if (filter === "decide") return <Page title="Unpaid" fill views={line}><div className="whole-text"><ToDecide club={club} /></div></Page>;
  const beside = open && (list.loaded().find((r) => r.id === open.id) ?? open);
  return (
    <Page title="Unpaid" fill views={line}>
      <div className="tool-row" role="search" aria-label="Unpaid">
        <span className="search-in"><Icon name="search" size={16} /><input type="search" aria-label="Find a payer" placeholder="Name of the payer" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} /></span>
        <span className="how-many" role="status">{list.said ?? "\u00a0"}</span>
        <span className="right-tools"><span className="wide-only"><ColumnsButton columns={its} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span></span>
      </div>
      {list.first && <Behind list={list.first} />}
      <div className="table-box">
        {list.error && !list.ready ? <State error={list.error} again={list.again} /> : list.ready && !list.total?.count ? <State title={search ? "No payer fits" : "Nobody right now"}>{search ? "Try another part of the name." : undefined}</State>
          : <Table label="Unpaid" list={list} first={{ name: "Payer", width: 210, cell: (r) => r.its.payer ?? "Unknown" }} columns={layout.shown.map((c) => (c.key === "owes" ? { ...c, sum: "owes" } : c))} layout={layout.layout} onLayout={layout.set} onSort={() => undefined} current={beside?.id} onOpen={setOpen} to={(r) => (r.its.person_id ? `/members/${r.its.person_id}/payments` : "/companies")} />}
      </div>
      {beside && <Panel key={beside.id} title={beside.its.payer ?? "Unknown"} about={beside.its.club} to={beside.its.person_id ? `/members/${beside.its.person_id}/payments` : undefined} follows onClose={() => setOpen(undefined)}><BalanceOf debt={beside.its} />{beside.its.person_id && <Reach person={beside.its.person_id} />}</Panel>}
    </Page>
  );
}

/** Says so while the clubs are worked out again after a change of their rules. */
function Behind({ list: q }: { list: Schemas["DebtPage"] }) {
  if (q.clubs_up_to_date === q.clubs) return null;
  return <p className="quiet table-note" role="status">{q.new_rules && "New rules are being applied. "}{q.clubs === 1 ? "Who needs a call is up to date again in a few minutes." : `This list is up to date for ${count(q.clubs_up_to_date)} of ${count(q.clubs)} clubs.`}</p>;
}

/** The number to call. */
function Reach({ person }: { person: string }) {
  const sees = useMay("people.read");
  const row = useQuery({ queryKey: ["people", "row", person], queryFn: () => read<Answer<Person>>("/v1/people/page", { where: [`id:any:${person}`], limit: 1 }), enabled: sees }).data?.rows[0];
  return row ? <Contact row={row} /> : null;
}
