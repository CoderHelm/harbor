import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, date, many, money, month } from "../../format";
import { Area, type Bulk, Button, type Chosen, ChosenBar, type Col, Dialog, Empty, Failed, howMany, Icon, Loading, Many, nobody, Page, Problem, Rows, type Selected, TextButton, toast, ViewLine } from "../../ui";
import { type ClubLine, OneClub, priceWords, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";
import { LastDay } from "./last-day";

type Month = Schemas["UnbilledMonth"];

const clubs = {
  sort: "-not_billed,name", views: [{ id: "waiting", name: "To decide", empty: "No months to decide on", where: ["not_billed:empty:no"] }, { id: "all", name: "All" }],
  columns: [
    { key: "not_billed", name: "Not billed", width: 120, right: true, sort: "not_billed", cell: (c: ClubLine) => { const all = c.left_out.reduce((n, l) => n + l.payers, c.no_last_day); return all ? count(all) : null; }, phone: "right" as const },
    { key: "months", name: "Months", width: 380, cell: (c: ClubLine) => [...[...new Set(c.left_out.map((l) => l.month))].map((m) => month(m, true)), ...(c.no_last_day ? [`${many(c.no_last_day, "member")} without a last billed day`] : [])].join(", ") || <span className="quiet">None</span>, phone: "below" as const },
  ],
};

/** The months nobody was billed for, until each is billed or somebody decides not to. */
export const Unbilled = () => <OneClub title="Months not billed" every={clubs}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

/** Members another system had, when nobody knows until when it billed them. */
const NotKnown = ({ rows, onDay }: { rows: Schemas["BilledUntilUnknown"][]; onDay?: (row: Schemas["BilledUntilUnknown"]) => void }) => (
  <section className="unbilled-unknown">
    <h2>Not known until when the other system billed</h2>
    <p className="quiet">These members came from another system without a last billed day, so Harbor can't tell which days are still to be billed. It bills none of those days until you add the last billed day, here or in your memberships file. If none of it was billed there, enter the day before the membership began.</p>
    <ul>
      {rows.map((m) => (
        <li key={m.membership_id}>
          {m.person_id ? <Link className="link" to={`/members/${m.person_id}/payments`}>{m.person}</Link> : m.payer ?? "Unknown"}, {m.plan}, since {date(m.starts_on)}{m.ends_on && `, left on ${date(m.ends_on)}`}{m.payer && m.payer !== m.person && m.person_id && `, paid by ${m.payer}`}{Boolean(m.month_minor) && `, ${money(m.month_minor!, m.currency)} for the month before tax`}
          {onDay && !m.billed_here && <TextButton aria-label={`Add last billed day for ${m.person ?? m.payer ?? "this member"}`} onClick={() => onDay(m)}>Add last billed day</TextButton>}
        </li>
      ))}
    </ul>
  </section>
);

type Line = Month & { id: string };
/** What a person was asked about it and nobody has answered yet. */
const asks = (m: Month) => [...m.raised.map((p) => priceWords(p, m.currency)), ...(m.large ? ["Far more than others pay"] : [])].join(", ");
const none: Schemas["UnbilledIn"][] = [];
const who = (m: Month) => m.person ?? m.payer ?? "Unknown";
const what = (m: Month) => (m.joining_fee ? `${m.plan}, joining fee` : m.plan);
const columns: Col<Line>[] = [
  { key: "month", name: "Month", width: 150, sort: "month", cell: (m) => month(m.month, true), phone: "below", small: (m) => <>{month(m.month, true)}{m.cannot_bill && <span className="late">, Harbor cannot bill it</span>}{asks(m) && <span className="late">, {asks(m)}</span>}</> },
  { key: "plan", name: "Membership", width: 160, spare: 2, cell: what },
  { key: "payer", name: "Paid by", width: 200, spare: 1, sort: "payer", cell: (m) => (m.payer === m.person ? <span className="quiet">The member</span> : m.payer ?? "Unknown") },
  { key: "ended", name: "Left on", width: 130, sort: "ended", held: (m) => m.ended_on, cell: (m) => m.ended_on && date(m.ended_on) },
  { key: "why", name: "Look at", width: 340, held: (m) => m.cannot_bill || asks(m), cell: (m) => (m.cannot_bill || asks(m)) && <span className="late">{[m.cannot_bill, asks(m)].filter(Boolean).join(" ")}</span> },
  { key: "amount", name: "Amount", width: 120, right: true, sort: "amount", cell: (m) => money(m.amount_minor, m.currency), phone: "right" },
];
const by = { name: who, month: (m: Line) => m.month, payer: (m: Line) => m.payer, ended: (m: Line) => m.ended_on, amount: (m: Line) => m.amount_minor };
const words = (m: Line) => `${who(m)} ${m.payer ?? ""} ${what(m)}`;

function Those({ club }: { club: Schemas["Club"] }) {
  const can = useCan(club.id), [params, setParams] = useSearchParams(), only = params.get("month"), open = params.get("open");
  const read = (month?: string) => ({ queryKey: ["billing", "unbilled", club.id, month], queryFn: () => ask(api.GET("/v1/billing/unbilled", { params: { query: { club_id: club.id, month } } })) });
  const q = useQuery(read()), months = q.data?.in_months ?? none, its = months.find((m) => m.month === only), chosen = its?.month;
  // The oldest of all are here already. The whole of one month is asked for.
  const one = useQuery({ ...read(chosen), enabled: Boolean(chosen) }), shown = chosen ? one : q, left = Boolean(its?.ended) && params.get("who") === "left";
  const [typed, setTyped] = useState(""), [selected, setSelected] = useState<Selected>(nobody), [doing, setDoing] = useState<{ what: Chosen<Line>; bill: boolean }>(), [unknown, setUnknown] = useState<Schemas["BilledUntilUnknown"]>();
  const rows = useMemo(() => {
    const asked = typed.toLowerCase().split(/\s+/).filter(Boolean);
    return shown.data?.months.map((m): Line => ({ ...m, id: `${m.membership_id} ${m.month}${m.joining_fee ? " fee" : ""}` })).filter((m) => (!left || m.ended_on) && asked.every((w) => words(m).toLowerCase().includes(w)));
  }, [shown.data, typed, left]);
  useEffect(() => setSelected(nobody), [rows]);
  if (q.error || one.error) return <Page title="Months not billed"><Failed error={q.error ?? one.error} again={() => { void q.refetch(); if (chosen) void one.refetch(); }} /></Page>;
  if (!q.data) return <Page title="Months not billed"><Loading rows={8} /></Page>;
  const address = (next: Record<string, string>) => `/unbilled${Object.keys(next).length ? `?${new URLSearchParams(next)}` : ""}`, here: Record<string, string> = chosen ? { month: chosen, ...(left && { who: "left" }) } : {};
  const views = [{ key: "all", name: "All", to: address({}), on: !chosen }, ...months.map((m) => ({ key: m.month, name: month(m.month, true), to: address({ month: m.month }), on: m.month === chosen }))];
  const gone = months.filter((m) => m.ended), total = months.reduce((n, m) => n + m.count, 0), amount = (minor: number) => money(minor, club.currency);
  const sum = its ? (left ? `${many(its.ended, "member")} who left, ${amount(its.ended_minor)}` : `${count(its.count)} not billed, ${amount(its.amount_minor)}`) : `${count(total)} not billed, ${amount(months.reduce((n, m) => n + m.amount_minor, 0))}`;
  const fewer = shown.data && shown.data.count > shown.data.months.length ? ` This page shows the ${chosen ? "first" : "oldest"} ${count(shown.data.months.length)}.` : "";
  const row = rows?.find((m) => m.id === open), may = can("billing.write"), ticks = Boolean(chosen) && may;
  const run = (bill: boolean) => (what: Chosen<Line>) => setDoing({ what, bill });
  const bulk: Bulk<Line>[] = [{ name: "Bill", action: "unbilled.bill", run: run(true) }, { name: "Don't bill", action: "unbilled.let-go", run: run(false) }];
  const picked = howMany(selected, rows?.length ?? 0);
  return (
    <Page title="Months not billed" about={club.name} views={months.length > 1 && <ViewLine views={views} />}>
      {!total ? !q.data.not_known.length && <Empty title="No months to decide on">If a billing run misses a month, the month shows up here.</Empty> : (
        <>
          <p className="quiet unbilled-sum">{sum} before any added tax.{fewer} Each month stays on this list until you bill it or decide not to.</p>
          {!chosen && gone.length > 0 && (
            <ul className="unbilled-left" aria-label="Members who left">
              {gone.map((m) => <li key={m.month}><Link className="link" to={address({ month: m.month, who: "left" })}>{month(m.month, true)}: {many(m.ended, "member")} who left, {amount(m.ended_minor)}</Link></li>)}
            </ul>
          )}
          {its && its.ended > 0 && its.ended < its.count && <p className="unbilled-sum">{left ? <Link className="link" to={address({ month: its.month })}>Show all {count(its.count)} for {month(its.month, true)}</Link> : <Link className="link" to={address({ month: its.month, who: "left" })}>Show only the {many(its.ended, "member")} who left</Link>}</p>}
          <div className="tool-row plain" role={picked ? "region" : "search"} aria-label={picked ? "Chosen rows" : "Months not billed"}>
            {picked > 0 && rows ? <ChosenBar selected={selected} onSelected={setSelected} total={{ count: rows.length, exact: true }} bulk={bulk} what={() => ({ question: { search: "", where: [], sort: "" }, rows })} />
              : <span className="search-in"><Icon name="search" size={16} /><input type="search" aria-label="Search months not billed" placeholder="Member, payer or membership" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} /></span>}
          </div>
          {!rows ? <Loading rows={8} /> : <Rows<Line> name="unbilled" label="Months not billed" rows={rows} empty={<p className="quiet">No members match.</p>} first={{ name: "Member", width: 220, sort: "name", cell: who }} columns={columns} by={by} sort={chosen ? "name" : "month"} to={(m) => address({ ...here, open: m.id })} selected={ticks ? selected : undefined} onSelected={ticks ? setSelected : undefined} />}
          <WhoCan to="bill a month or decide not to" needs={["billing.write"]} club={club.id} />
        </>
      )}
      {!chosen && q.data.not_known.length > 0 && <NotKnown rows={q.data.not_known} onDay={may ? setUnknown : undefined} />}
      {unknown && <LastDay row={unknown} onClose={() => setUnknown(undefined)} />}
      {row && <Decide row={row} may={may} onClose={() => setParams((p) => { p.delete("open"); return p; }, { replace: true })} />}
      {doing && chosen && <Together {...doing} month={chosen} club={club.id} onClose={() => setDoing(undefined)} />}
    </Page>
  );
}

/** Bills one month for every member who is ticked, or decides not to. */
function Together({ what, bill, month: of, club, onClose }: { what: Chosen<Line>; bill: boolean; month: string; club: string; onClose: () => void }) {
  const [reason, setReason] = useState("");
  const said = (fee: boolean) => Object.fromEntries(what.rows.filter((m) => m.joining_fee === fee).map((m) => [m.membership_id, m.amount_minor]));
  const set = { club_id: club, month: of, amounts: said(false), joining_fees: said(true), ...(!bill && { reason: reason.trim() }) };
  const chosen = { ...what, rows: what.rows, selected: { ids: new Set(what.rows.map((m) => m.membership_id)) } };
  return (
    <Many title={bill ? `Bill ${month(of, true)}` : `Don't bill ${month(of, true)}`} list="unbilled" action={bill ? "unbilled.bill" : "unbilled.let-go"} set={set} what={chosen} noun={["member", "members"]} ready={bill || reason.trim() !== ""} button={(n) => `${bill ? "Bill" : "Don't bill"}${n ? ` ${many(n, "member")}` : ""}`} done={bill ? `${month(of, true)} is billed.` : `${month(of, true)} will not be billed.`} onClose={onClose}>
      {!bill && <><p>These members will never be billed for {month(of, true)}. You can't undo this. Activity keeps your name and the reason.</p><Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} /></>}
    </Many>
  );
}

function Decide({ row: m, may, onClose }: { row: Month; may: boolean; onClose: () => void }) {
  const [letGo, setLetGo] = useState(false), [reason, setReason] = useState("");
  const amount = money(m.amount_minor, m.currency), path = { membership_id: m.membership_id, month: m.month }, name = who(m), sent = { amount_minor: m.amount_minor, joining_fee: m.joining_fee };
  const it = m.joining_fee ? "the joining fee" : month(m.month, true), It = m.joining_fee ? "The joining fee" : it, these = m.joining_fee ? "the joining fee" : "this month";
  const bill = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/bill", { params: { path }, headers: key, body: sent })), (made) => { toast(`Billed on ${many(made.invoices.length, "invoice")}.`); onClose(); });
  const drop = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/let-go", { params: { path }, headers: key, body: { ...sent, reason } })), () => { toast(`${It} will not be billed.`); onClose(); });
  const facts = <p>{m.person_id ? <Link to={`/members/${m.person_id}/payments`}>{name}</Link> : name}, {what(m)}, {date(m.from)}{m.to !== m.from && ` to ${date(m.to)}`}: {amount} before any added tax.</p>;
  if (letGo) return (
    <Dialog title={`Don't bill ${it}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!drop.isPending) drop.mutate(); }}>
        {facts}
        <p>{name} will never be billed for {m.joining_fee ? "it" : "these days"}. You can't undo this. Activity keeps your name and the reason.</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(drop.error, "reason")} />
        <Wrong error={drop.error} fields={["reason"]} />
        <footer><Button onClick={() => setLetGo(false)}>Back</Button><Button type="submit" kind="main" busy={drop.isPending} disabled={!reason.trim()}>Don't bill {these}</Button></footer>
      </form>
    </Dialog>
  );
  return (
    <Dialog title={`${It} is not billed`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!bill.isPending) bill.mutate(); }}>
        {facts}
        {asks(m) && <>
          <p><Problem>{asks(m)}.</Problem></p>
          <p>No one has confirmed this price yet. {may && !m.cannot_bill && `Bill ${amount} only if the price is right. `}{m.raised.some((p) => p.for_all) && "You bill only this member. Everyone else with this price still waits for an answer. "}{m.run_id && <Link to={`/billing/${m.run_id}`} className="link">See the question</Link>}</p>
        </>}
        {m.cannot_bill ? <p><Problem>{m.cannot_bill}</Problem></p> : may && <p>The payer gets an invoice. No card or bank account is charged now.</p>}
        <Wrong error={bill.error} />
        <footer>
          {may ? <Button onClick={() => setLetGo(true)}>Don't bill {these}</Button> : <Button onClick={onClose}>Close</Button>}
          {may && !m.cannot_bill && <Button type="submit" kind="main" busy={bill.isPending}>Bill {amount}</Button>}
        </footer>
      </form>
    </Dialog>
  );
}
