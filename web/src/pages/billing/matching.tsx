import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { date, dayIn, many, money } from "../../format";
import { Area, Button, Choose, type Col, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, MoneyField, Page, type Someone, PersonField, Problem, Section, Sum, Tick, toast } from "../../ui";
import { SharedLink } from "./shared-payouts";
import { type ClubLine, how, OneClub, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Line = Schemas["PayoutLine"];
type Deposit = Schemas["DepositRow"];
const what: Record<string, string> = { payment: "Payment", refund: "Refund", dispute: "Dispute", fee: "Fee", other: "Other" };
const problem: Record<string, string> = { unknown: "Harbor does not know this payment", amount: "Another amount than Harbor recorded", again: "Paid out before", not_paid_here: "Not paid in Harbor", sum: "The lines do not add up to the payout" };

/** Something to bring to the bank: a payment, or money from the desk. */
type Bring = { id: string; desk: boolean; name: string; how: string; reference?: string | null; amount_minor: number; currency: string; taken_on: string };
const toBring = (m: Schemas["Matching"]): Bring[] => [
  ...m.desk.map((d) => ({ ...d, desk: true, name: d.number ? `Sale ${d.number}` : `Drawer at ${d.desk ?? "the desk"}` })),
  ...m.by_hand.map((p) => ({ ...p, id: p.payment_id, desk: false, name: p.payer ?? "Unknown" })),
].sort((a, b) => a.taken_on.localeCompare(b.taken_on));

/** With all clubs chosen: what is not matched yet at each. */
const say = (c: ClubLine) => [c.unmatched > 0 && `${many(c.unmatched, "line")} that ${c.unmatched === 1 ? "does" : "do"} not match`, c.late > 0 && `${many(c.late, "payment")} in no payout yet`].filter(Boolean).join(", ");
const unmatched = {
  sort: "-to_match,name",
  views: [{ id: "all", name: "All" }, { id: "look", name: "To look at", where: ["to_match:empty:no"] }],
  columns: [
    { key: "to_match", name: "To look at", width: 360, sort: "to_match", cell: (c) => say(c) || <span className="quiet">Nothing</span>, phone: "below" },
    { key: "last_payout", name: "Last payout", width: 140, sort: "last_payout", held: (c) => c.last_payout_on, cell: (c) => c.last_payout_on && date(c.last_payout_on) },
    { key: "to_deposit", name: "To deposit", width: 140, right: true, held: (c) => c.to_deposit, cell: (c) => (c.to_deposit ? money(c.to_deposit_minor, c.currency) : null), phone: "right" },
  ] satisfies Col<ClubLine>[],
};

/** What the bank got, held against what Harbor recorded. */
export const Matching = () => <OneClub title="Payouts" every={unmatched} actions={<SharedLink />}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

function Those({ club }: { club: Schemas["Club"] }) {
  const [line, setLine] = useState<Line>(), [wire, setWire] = useState<Deposit>(), [adding, setAdding] = useState(false), writes = useCan(club.id)("billing.write");
  const q = useQuery({ queryKey: ["billing", "matching", club.id], queryFn: () => ask(api.GET("/v1/billing/matching", { params: { query: { club_id: club.id } } })) });
  if (q.error) return <Page title="Payouts"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Payouts"><Loading rows={8} /></Page>;
  const m = q.data, bring = toBring(m), waiting = m.deposits.filter((d) => d.state === "waiting"), open = m.problems.length + m.late.length + waiting.length + m.reading.filter((r) => r.late).length + m.not_read.length;
  const late = m.reading.filter((r) => r.late), being = m.reading.filter((r) => !r.late);
  return (
    <Page title="Payouts" about={open ? `${many(open, "thing")} to look at.` : m.reading.length ? "Harbor is still reading what reached the bank." : "Everything the bank got is accounted for."} actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Record a deposit</Button>}>
      <WhoCan to={open ? "settle these or record a deposit" : "record a deposit"} needs={["billing.write"]} club={club.id} />
      {m.reading.length + m.not_read.length > 0 && <Section title="Payout reports">
        {m.not_read.map((n, i) => <p key={i}><Problem>{n.read_to ? `No payouts could be read from ${n.provider} since ${date(n.read_to)}.` : `No payouts could be read from ${n.provider} yet.`}</Problem> Some may be missing below. {n.why ? `It answered: ${n.why}` : "It gave no answer."}</p>)}
        {late.map((r) => <p key={r.id}><Problem>A payout report from {date(dayIn(r.arrived_at, club.time_zone))} was not read to its end.</Problem> Payouts of it may be missing below. {r.why ?? "Whoever runs Harbor finds the reason in the log."}</p>)}
        {being.length > 0 && <p className="quiet">{being.length === 1 ? `A payout report from ${date(dayIn(being[0]!.arrived_at, club.time_zone))} is still being read.` : `${being.length} payout reports are still being read, the first from ${date(dayIn(being[0]!.arrived_at, club.time_zone))}.`}</p>}
      </Section>}
      {m.problems.length > 0 && (
        <Section title="Does not match">
          <List label="Does not match" rows={m.problems} id={(l) => l.id} name={(l) => problem[l.problem ?? ""] ?? "To look at"} sub={(l) => `${what[l.kind] ?? l.kind}${l.provider_ref ? `, ${l.provider_ref}` : ""}`} open={writes ? setLine : undefined} columns={[
            { name: "Payout", cell: (l) => <>{date(l.arrived_on)}<small>{l.payout_ref}</small></> }, { name: "Payer", cell: (l) => l.payer }, { name: "Amount", right: true, phone: true, cell: (l) => money(l.unmatched_minor || l.gross_minor, l.currency) },
          ]} />
        </Section>
      )}
      {waiting.length > 0 && <Section title="Whose money is this?"><List label="Whose money is this?" rows={waiting} id={(d) => d.id} name={(d) => d.reference ?? how[d.kind]} sub={(d) => how[d.kind]} open={writes ? setWire : undefined} columns={[{ name: "Received", cell: (d) => date(d.received_on) }, { name: "Amount", right: true, phone: true, cell: (d) => money(d.amount_minor, d.currency) }]} /></Section>}
      <Section title="Paid, and in no payout yet">{!m.reports ? <p className="quiet">No payout reports have come from the payment provider, so nobody can say yet which payments are missing.</p> : !m.late.length ? <p className="quiet">None.</p> : <List label="Paid, and in no payout yet" rows={m.late} id={(p) => p.payment_id} name={(p) => p.payer ?? "Unknown"} sub={(p) => date(p.taken_on)} to={(p) => `/payments?open=${p.payment_id}`} columns={[{ name: "Waiting", cell: (p) => <>{many(p.days, "day")}{p.usual_days != null && <small>Usually {many(p.usual_days, "day")} here</small>}</> }, { name: "Amount", right: true, phone: true, cell: (p) => money(p.amount_minor, p.currency) }]} />}</Section>
      <Section title="Cash and checks to deposit">{bring.length ? <List label="Cash and checks to deposit" rows={bring} id={(b) => b.id} name={(b) => b.name} sub={(b) => [how[b.how], b.reference].filter(Boolean).join(", ")} to={(b) => (b.desk ? "/sales" : `/payments?open=${b.id}`)} columns={[{ name: "Taken", cell: (p) => date(p.taken_on) }, { name: "Amount", right: true, phone: true, cell: (p) => money(p.amount_minor, p.currency) }]} /> : <p className="quiet">None.</p>}</Section>
      <Section title="Payouts">{m.payouts.length ? (
        <div className="listed"><List label="Payouts" first="Arrived" rows={m.payouts} id={(p) => p.id} name={(p) => date(p.arrived_on)} sub={(p) => p.provider_ref} to={(p) => `/matching/${p.id}`} columns={[
          { name: "Payments", right: true, cell: (p) => <>{p.payments}{p.problems > 0 && <small><Problem>{p.problems} to look at</Problem></small>}</> }, { name: "Taken", right: true, cell: (p) => money(p.gross_minor, p.currency) }, { name: "Fees", right: true, cell: (p) => money(-p.fee_minor, p.currency) }, { name: "In the bank", right: true, phone: true, cell: (p) => money(p.net_minor, p.currency) },
        ]} /></div>
      ) : <p className="quiet">None yet. Harbor asks the provider every night.</p>}</Section>
      {line && <Settle line={line} onClose={() => setLine(undefined)} />}
      {wire && <Whose deposit={wire} onClose={() => setWire(undefined)} />}
      {adding && <Add club={club} waiting={bring} onClose={() => setAdding(false)} />}
    </Page>
  );
}

/** One payout, line by line. */
export function PayoutPage() {
  const { id = "" } = useParams();
  const q = useQuery({ queryKey: ["billing", "payout", id], queryFn: () => ask(api.GET("/v1/billing/payouts/{id}", { params: { path: { id } } })) });
  if (q.error) return <Page title="Payout"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Payout"><Loading rows={8} /></Page>;
  const rows = q.data, first = rows[0];
  if (!first) return <Page title="Payout"><Empty title="There is nothing in this payout" action={<LinkButton to="/matching">Go to matching</LinkButton>} /></Page>;
  const by = Object.keys(what).map((k) => ({ k, sum: rows.filter((r) => r.kind === k).reduce((s, r) => s + r.gross_minor, 0) })).filter((x) => x.sum), fees = rows.reduce((s, r) => s + r.fee_minor, 0), net = by.reduce((s, x) => s + x.sum, 0) - fees;
  return (
    <Page title={money(net, first.currency)} about={`Reached the bank on ${date(first.arrived_on)}. ${first.payout_ref}`}>
      <Section title="What it is made of"><div className="half"><Sum lines={[...by.map((x): [string, string] => [`${what[x.k]}s`, money(x.sum, first.currency)]), ["Kept by the provider", money(-fees, first.currency)]]} total={["In the bank", money(net, first.currency)]} /></div></Section>
      <Section title="Lines"><List headed first="Payer" short={(r) => r.problem && !r.settled_note && <Problem>{problem[r.problem]}</Problem>} label="Lines" rows={rows} id={(r) => r.id} name={(r) => r.payer ?? what[r.kind] ?? r.kind} sub={(r) => r.provider_ref} to={(r) => (r.payment_id ? `/payments?open=${r.payment_id}` : "/matching")} columns={[
        { name: "What", cell: (r) => <>{what[r.kind]}{r.problem && <small>{r.settled_note ? r.settled_note : <Problem>{problem[r.problem]}</Problem>}</small>}</> }, { name: "Fee", right: true, cell: (r) => (r.fee_minor ? money(-r.fee_minor, r.currency) : null) }, { name: "Amount", right: true, phone: true, cell: (r) => money(r.gross_minor, r.currency) },
      ]} /></Section>
    </Page>
  );
}

function Settle({ line: l, onClose }: { line: Line; onClose: () => void }) {
  const [to, setTo] = useState("differences"), [note, setNote] = useState("");
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/payout-lines/{id}/settle", { params: { path: { id: l.id } }, headers: key, body: { to, note } })), () => { toast("Settled."); onClose(); });
  return (
    <Dialog title={problem[l.problem ?? ""] ?? "To look at"} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        <p>{money(l.unmatched_minor, l.currency)} in the payout of {date(l.arrived_on)} is held apart until somebody says what it was.</p>
        <Choose label="Book it as" value={to} onChange={(e) => setTo(e.target.value)} error={wrong(save.error, "to")}><option value="differences">A difference</option><option value="fees">A fee</option><option value="other_income">Other income</option></Choose>
        <Area label="What it was" rows={2} value={note} onChange={(e) => setNote(e.target.value)} error={wrong(save.error, "note")} />
        <Wrong error={save.error} fields={["to", "note"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Settle it</Button></footer>
      </form>
    </Dialog>
  );
}

function Whose({ deposit: d, onClose }: { deposit: Deposit; onClose: () => void }) {
  const [who, setWho] = useState<Someone | null>(null), [company, setCompany] = useState("");
  const companies = useQuery({ queryKey: ["billing", "companies"], queryFn: () => ask(api.GET("/v1/billing/companies")) });
  const query = company ? { company_id: company } : { person_id: who?.id };
  const accounts = useQuery({ queryKey: ["billing", "accounts", query], enabled: Boolean(who || company), queryFn: () => ask(api.GET("/v1/billing/accounts", { params: { query } })) });
  const [chosen, setChosen] = useState(""), account = accounts.data?.find((a) => a.id === chosen) ?? accounts.data?.[0];
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/deposits/{id}/match", { params: { path: { id: d.id } }, headers: key, body: { account_id: account!.id, invoice_id: null } })), () => { toast("Put on the account."); onClose(); });
  return (
    <Dialog title={`Whose is ${money(d.amount_minor, d.currency)}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && account) save.mutate(); }}>
        <p className="quiet">{how[d.kind]} of {date(d.received_on)}{d.reference && `, ${d.reference}`}.</p>
        <PersonField label="Person" value={who} onChange={(p) => { setWho(p); if (p) setCompany(""); }} />
        {Boolean(companies.data?.length) && <Choose label="Or a company" value={company} onChange={(e) => { setCompany(e.target.value); setWho(null); }}><option value="">None</option>{companies.data?.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
        {(accounts.data?.length ?? 0) > 1 && <Choose label="Account" value={account?.id} onChange={(e) => setChosen(e.target.value)}>{accounts.data?.map((a) => <option key={a.id} value={a.id}>{a.club}</option>)}</Choose>}
        {accounts.data && (account ? <p>{account.owes_minor > 0 ? `Owes ${money(account.owes_minor, account.currency)}.` : "Owes nothing. It is kept as credit."}</p> : <p className="problem">There is no account to put it on.</p>)}
        <Wrong error={save.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!account}>Put it on the account</Button></footer>
      </form>
    </Dialog>
  );
}

/** Cash or checks brought to the bank, or a wire that arrived. */
function Add({ club, waiting, onClose }: { club: Schemas["Club"]; waiting: Bring[]; onClose: () => void }) {
  const today = useToday(club.id);
  const [kind, setKind] = useState("cash"), [picked, setPicked] = useState<string[]>(), [minor, setMinor] = useState<number | null>(null), [on, setOn] = useState<string | null>(today), [reference, setReference] = useState(""), [reason, setReason] = useState("");
  const here = waiting.filter((w) => w.how === kind), chosen = here.filter((w) => (picked ? picked.includes(w.id) : kind !== "wire")), sum = chosen.reduce((s, w) => s + w.amount_minor, 0);
  const amount = minor ?? (sum || null), off = amount !== null && chosen.length > 0 && amount !== sum;
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/deposits", { headers: key, body: { club_id: club.id, kind, amount_minor: amount ?? 0, received_on: on ?? today, reference: reference.trim() || null, payment_ids: chosen.filter((c) => !c.desk).map((c) => c.id), desk_ids: chosen.filter((c) => c.desk).map((c) => c.id), difference_reason: off ? reason : null } })), () => { toast("Deposit recorded."); onClose(); });
  const fields = ["amount_minor", "received_on", "reference", "difference_reason"];
  return (
    <Dialog title="Record a deposit" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && amount) save.mutate(); }}>
        <Choose label="What reached the bank" value={kind} onChange={(e) => { setKind(e.target.value); setPicked(undefined); setMinor(null); }}><option value="cash">Cash</option><option value="check">Checks</option><option value="wire">A wire</option></Choose>
        {here.length > 0 && <fieldset><legend>What is in it</legend>{here.map((w) => <Tick key={w.id} label={`${w.name}, ${money(w.amount_minor, w.currency)}`} checked={chosen.includes(w)} onChange={(e) => setPicked(e.target.checked ? [...chosen.map((c) => c.id), w.id] : chosen.filter((c) => c !== w).map((c) => c.id))} />)}</fieldset>}
        <div className="two"><MoneyField label="Amount" currency={club.currency} value={amount} onChange={setMinor} error={wrong(save.error, "amount_minor")} /><DateField label="Reached the bank on" from={today} value={on} onChange={setOn} error={wrong(save.error, "received_on")} /></div>
        {off && <Field label={`Why it is ${money(Math.abs(amount - sum), club.currency)} ${amount < sum ? "less" : "more"}`} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(save.error, "difference_reason")} />}
        <Field label="Bank reference" optional value={reference} onChange={(e) => setReference(e.target.value)} error={wrong(save.error, "reference")} />
        <Wrong error={save.error} fields={fields} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!amount}>Record {amount ? money(amount, club.currency) : ""}</Button></footer>
      </form>
    </Dialog>
  );
}
