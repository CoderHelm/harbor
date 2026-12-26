import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, date, many, money, month } from "../../format";
import { Area, Button, Dialog, Empty, Failed, List, Loading, Page, Problem, toast } from "../../ui";
import { type ClubLine, OneClub, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Month = Schemas["UnbilledMonth"];

const missed = (c: ClubLine) => c.left_out.reduce((n, l) => n + l.payers, 0);
const clubs = {
  sort: "-waits,name", views: [{ id: "all", name: "All" }, { id: "waiting", name: "Waiting for somebody", where: ["waits:empty:no"] }],
  columns: [
    { key: "payers", name: "Payers not billed", width: 160, right: true, cell: (c: ClubLine) => (missed(c) ? count(missed(c)) : null), phone: "right" as const },
    { key: "months", name: "Months", width: 380, cell: (c: ClubLine) => [...new Set(c.left_out.map((l) => month(l.month, true)))].join(", ") || <span className="quiet">None</span>, phone: "below" as const },
  ],
};

/** The months nobody was billed for, until each is billed or somebody decides not to. */
export const Unbilled = () => <OneClub title="Months not billed" every={clubs}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

function Those({ club }: { club: Schemas["Club"] }) {
  const can = useCan(club.id), [open, setOpen] = useState<Month>();
  const q = useQuery({ queryKey: ["billing", "unbilled", club.id], queryFn: () => ask(api.GET("/v1/billing/unbilled", { params: { query: { club_id: club.id } } })) });
  if (q.error) return <Page title="Months not billed"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Months not billed"><Loading rows={8} /></Page>;
  const { months, count: all } = q.data;
  return (
    <Page title="Months not billed" about={club.name}>
      {!months.length ? <Empty title="Every month is billed">A month that a billing run leaves out is listed here.</Empty> : (
        <>
          <p className="quiet">Nobody was billed for these months. Each stays here until it is billed or somebody decides not to.</p>
          <List label="Months not billed" first="Member" rows={months} id={(m) => `${m.membership_id} ${m.month}`} name={(m) => m.person ?? m.payer ?? "Unknown"} sub={(m) => m.plan} short={(m) => <>{month(m.month, true)}{m.cannot_bill && <>. <Problem>{m.cannot_bill}</Problem></>}</>} open={setOpen} columns={[
            { name: "Month", cell: (m) => month(m.month, true) },
            { name: "Paid by", cell: (m) => m.payer },
            { name: "", cell: (m) => m.cannot_bill && <Problem>{m.cannot_bill}</Problem>, wraps: true },
            { name: "Amount", right: true, phone: true, cell: (m) => money(m.amount_minor, m.currency) },
          ]} />
          {all > months.length && <p className="quiet">The oldest {count(months.length)} of {count(all)}.</p>}
          <WhoCan to="bill a month or decide not to" needs={["billing.write"]} club={club.id} />
        </>
      )}
      {open && <Decide row={open} may={can("billing.write")} onClose={() => setOpen(undefined)} />}
    </Page>
  );
}

function Decide({ row: m, may, onClose }: { row: Month; may: boolean; onClose: () => void }) {
  const [letGo, setLetGo] = useState(false), [reason, setReason] = useState("");
  const amount = money(m.amount_minor, m.currency), path = { membership_id: m.membership_id, month: m.month }, who = m.person ?? m.payer ?? "Unknown";
  const bill = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/bill", { params: { path }, headers: key, body: { amount_minor: m.amount_minor } })), (made) => { toast(`Billed on ${many(made.invoices.length, "invoice")}.`); onClose(); });
  const drop = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/let-go", { params: { path }, headers: key, body: { amount_minor: m.amount_minor, reason } })), () => { toast(`${month(m.month, true)} will not be billed.`); onClose(); });
  const facts = <p>{m.person_id ? <Link to={`/members/${m.person_id}/payments`}>{who}</Link> : who}, {m.plan}, {date(m.from)} to {date(m.to)}: {amount}, before any tax that is added.</p>;
  if (letGo) return (
    <Dialog title={`Do not bill ${month(m.month, true)}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!drop.isPending) drop.mutate(); }}>
        {facts}
        <p>Nobody is billed for these days, now or later. This cannot be taken back. Your name and the reason are kept in Activity.</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(drop.error, "reason")} />
        <Wrong error={drop.error} fields={["reason"]} />
        <footer><Button onClick={() => setLetGo(false)}>Back</Button><Button type="submit" kind="main" busy={drop.isPending} disabled={!reason.trim()}>Do not bill this month</Button></footer>
      </form>
    </Dialog>
  );
  return (
    <Dialog title={`${month(m.month, true)} is not billed`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!bill.isPending) bill.mutate(); }}>
        {facts}
        {m.cannot_bill ? <p><Problem>{m.cannot_bill}</Problem></p> : may && <p>Billing it makes an invoice for whoever pays. No card or bank account is charged now.</p>}
        <Wrong error={bill.error} />
        <footer>
          {may ? <Button onClick={() => setLetGo(true)}>Do not bill this month</Button> : <Button onClick={onClose}>Close</Button>}
          {may && !m.cannot_bill && <Button type="submit" kind="main" busy={bill.isPending}>Bill {amount}</Button>}
        </footer>
      </form>
    </Dialog>
  );
}
