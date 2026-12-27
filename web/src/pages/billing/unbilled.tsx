import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, date, many, money, month } from "../../format";
import { Area, Button, type Col, Dialog, Empty, Failed, Loading, Page, Problem, Rows, toast, ViewLine } from "../../ui";
import { type ClubLine, OneClub, priceWords, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Month = Schemas["UnbilledMonth"];

const clubs = {
  sort: "-not_billed,name", views: [{ id: "waiting", name: "Waiting for somebody", where: ["not_billed:empty:no"] }, { id: "all", name: "All" }],
  columns: [
    { key: "not_billed", name: "Not billed", width: 120, right: true, sort: "not_billed", cell: (c: ClubLine) => { const all = c.left_out.reduce((n, l) => n + l.payers, 0); return all ? count(all) : null; }, phone: "right" as const },
    { key: "months", name: "Months", width: 380, cell: (c: ClubLine) => [...new Set(c.left_out.map((l) => l.month))].map((m) => month(m, true)).join(", ") || <span className="quiet">None</span>, phone: "below" as const },
  ],
};

/** The months nobody was billed for, until each is billed or somebody decides not to. */
export const Unbilled = () => <OneClub title="Months not billed" every={clubs}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

type Line = Month & { id: string };
/** What a person was asked about it and nobody has answered yet. */
const asks = (m: Month) => [...m.raised.map((p) => priceWords(p, m.currency)), ...(m.large ? ["Far more than others pay"] : [])].join(", ");
const who = (m: Month) => m.person ?? m.payer ?? "Unknown";
const what = (m: Month) => (m.joining_fee ? `${m.plan}, joining fee` : m.plan);
const columns: Col<Line>[] = [
  { key: "month", name: "Month", width: 150, sort: "month", cell: (m) => month(m.month, true), phone: "below", small: (m) => <>{month(m.month, true)}{m.cannot_bill && <span className="late">, Harbor cannot bill it</span>}{asks(m) && <span className="late">, {asks(m)}</span>}</> },
  { key: "plan", name: "Membership", width: 160, spare: 2, cell: what },
  { key: "payer", name: "Paid by", width: 200, spare: 1, sort: "payer", cell: (m) => (m.payer === m.person ? <span className="quiet">The member</span> : m.payer ?? "Unknown") },
  { key: "why", name: "Look at", width: 340, held: (m) => m.cannot_bill || asks(m), cell: (m) => (m.cannot_bill || asks(m)) && <span className="late">{[m.cannot_bill, asks(m)].filter(Boolean).join(" ")}</span> },
  { key: "amount", name: "Amount", width: 120, right: true, sort: "amount", cell: (m) => money(m.amount_minor, m.currency), phone: "right" },
];
const by = { name: who, month: (m: Line) => m.month, payer: (m: Line) => m.payer, amount: (m: Line) => m.amount_minor };
const words = (m: Line) => `${who(m)} ${m.payer ?? ""} ${what(m)}`;

function Those({ club }: { club: Schemas["Club"] }) {
  const can = useCan(club.id), [params, setParams] = useSearchParams(), only = params.get("month"), open = params.get("open");
  const q = useQuery({ queryKey: ["billing", "unbilled", club.id], queryFn: () => ask(api.GET("/v1/billing/unbilled", { params: { query: { club_id: club.id } } })) });
  const all = useMemo(() => q.data?.months.map((m): Line => ({ ...m, id: `${m.membership_id} ${m.month}${m.joining_fee ? " fee" : ""}` })) ?? [], [q.data]);
  const months = [...new Set(all.map((m) => m.month))].sort(), chosen = only && months.includes(only) ? only : null;
  const rows = useMemo(() => (chosen ? all.filter((m) => m.month === chosen) : all), [all, chosen]);
  if (q.error) return <Page title="Months not billed"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Months not billed"><Loading rows={8} /></Page>;
  const address = (next: Record<string, string>) => `/unbilled${Object.keys(next).length ? `?${new URLSearchParams(next)}` : ""}`, here: Record<string, string> = chosen ? { month: chosen } : {};
  const views = [{ key: "all", name: "All", to: address({}), on: !chosen }, ...months.map((m) => ({ key: m, name: month(m, true), to: address({ month: m }), on: m === chosen }))];
  const sum = q.data.count > all.length ? `The oldest ${count(all.length)} of ${count(q.data.count)}` : `${count(rows.length)} not billed, ${money(rows.reduce((n, m) => n + m.amount_minor, 0), club.currency)} before any tax that is added`;
  const row = all.find((m) => m.id === open);
  return (
    <Page title="Months not billed" about={club.name} views={months.length > 1 && <ViewLine views={views} />}>
      {!all.length ? <Empty title="Every month is billed">A month that a billing run leaves out is listed here.</Empty> : (
        <>
          <p className="quiet unbilled-sum">{sum}. Each stays here until it is billed or somebody decides not to.</p>
          <Rows<Line> name="unbilled" label="Months not billed" rows={rows} first={{ name: "Member", width: 220, sort: "name", cell: who }} columns={columns} by={by} sort="month" to={(m) => address({ ...here, open: m.id })} hint="Member, payer or membership" words={words} />
          <WhoCan to="bill a month or decide not to" needs={["billing.write"]} club={club.id} />
        </>
      )}
      {row && <Decide row={row} may={can("billing.write")} onClose={() => setParams((p) => { p.delete("open"); return p; }, { replace: true })} />}
    </Page>
  );
}

function Decide({ row: m, may, onClose }: { row: Month; may: boolean; onClose: () => void }) {
  const [letGo, setLetGo] = useState(false), [reason, setReason] = useState("");
  const amount = money(m.amount_minor, m.currency), path = { membership_id: m.membership_id, month: m.month }, name = who(m), sent = { amount_minor: m.amount_minor, joining_fee: m.joining_fee };
  const it = m.joining_fee ? "the joining fee" : month(m.month, true), It = m.joining_fee ? "The joining fee" : it, these = m.joining_fee ? "the joining fee" : "this month";
  const bill = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/bill", { params: { path }, headers: key, body: sent })), (made) => { toast(`Billed on ${many(made.invoices.length, "invoice")}.`); onClose(); });
  const drop = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/let-go", { params: { path }, headers: key, body: { ...sent, reason } })), () => { toast(`${It} will not be billed.`); onClose(); });
  const facts = <p>{m.person_id ? <Link to={`/members/${m.person_id}/payments`}>{name}</Link> : name}, {what(m)}, {date(m.from)}{m.to !== m.from && ` to ${date(m.to)}`}: {amount}, before any tax that is added.</p>;
  if (letGo) return (
    <Dialog title={`Do not bill ${it}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!drop.isPending) drop.mutate(); }}>
        {facts}
        <p>Nobody is billed for {m.joining_fee ? "it" : "these days"}, now or later. This cannot be taken back. Your name and the reason are kept in Activity.</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(drop.error, "reason")} />
        <Wrong error={drop.error} fields={["reason"]} />
        <footer><Button onClick={() => setLetGo(false)}>Back</Button><Button type="submit" kind="main" busy={drop.isPending} disabled={!reason.trim()}>Do not bill {these}</Button></footer>
      </form>
    </Dialog>
  );
  return (
    <Dialog title={`${It} is not billed`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!bill.isPending) bill.mutate(); }}>
        {facts}
        {asks(m) && <>
          <p><Problem>{asks(m)}.</Problem></p>
          <p>Nobody has said yet whether this is right. {may && !m.cannot_bill && `Bill ${amount} only if it is. `}{m.raised.some((p) => p.for_all) && "This bills one member. Everybody else with this price still waits for the answer. "}{m.run_id && <Link to={`/billing/${m.run_id}`} className="link">See the question</Link>}</p>
        </>}
        {m.cannot_bill ? <p><Problem>{m.cannot_bill}</Problem></p> : may && <p>Billing it makes an invoice for whoever pays. No card or bank account is charged now.</p>}
        <Wrong error={bill.error} />
        <footer>
          {may ? <Button onClick={() => setLetGo(true)}>Do not bill {these}</Button> : <Button onClick={onClose}>Close</Button>}
          {may && !m.cannot_bill && <Button type="submit" kind="main" busy={bill.isPending}>Bill {amount}</Button>}
        </footer>
      </form>
    </Dialog>
  );
}
