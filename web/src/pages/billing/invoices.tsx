import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import { choose, useClub, useOnly, useToday } from "../../club";
import { date, dayOf, many, money } from "../../format";
import { addMonths } from "../../ui/dates";
import { Area, Button, Choose, DateField, Dialog, Empty, Facts, Failed, LinkButton, List, Loading, Menu, MoneyField, Page, Problem, Search, Section, Sum, TextButton, toast, Views } from "../../ui";
import { useMay } from "../../session";
import { PaymentPanel, TakePayment } from "./payment";
import { how, NothingHere, sums, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Invoice = Schemas["Invoice"];
const word: Record<string, string> = { paid: "Paid", open: "Not paid yet", overdue: "Overdue", credited: "Taken back", credit_note: "Credit note" };
const views: [string, string][] = [["", "All"], ["open", "Not paid"], ["overdue", "Overdue"], ["paid", "Paid"], ["credit_notes", "Credit notes"]];
const stateOf = (state: string) => (state === "overdue" ? <Problem>Overdue</Problem> : word[state] ?? state);

export function Invoices() {
  const { id: club, clubs } = useClub(), all = !club && clubs.length > 1;
  // Every club counts its invoices from one, so with all clubs the number alone names nothing.
  const [params] = useSearchParams();
  const [search, setSearch] = useState("");
  const state = params.get("state") ?? "";
  const q = useInfiniteQuery({
    queryKey: ["billing", "invoices", club, state, search.trim()], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/invoices", { params: { query: { club_id: club || undefined, state: state || undefined, search: search.trim() || undefined, after: pageParam, limit: 50 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const first = q.data?.pages[0], rows = q.data?.pages.flatMap((p) => p.invoices) ?? [];
  const open = first?.open.filter((s) => s.amount_minor > 0) ?? [];
  return (
    <Page title="Invoices" about={first && `${many(first.count, "invoice")}${open.length ? `, ${sums(open)} not paid` : ""}.`}>
      <Views label="Invoices" items={views.map(([key, name]) => ({ to: key ? `?state=${key}` : ".", name, on: state === key }))} />
      <Search label="Find an invoice" hint="Number or name" value={search} onChange={setSearch} />
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? (state || search ? <NothingHere /> : <p className="quiet">None yet. A billing run makes them.</p>) : (
        <List label="Invoices" first="Number" rows={rows} id={(i) => i.id} to={(i) => `/invoices/${i.id}`} name={(i) => i.number} sub={(i) => i.payer} short={(i) => (all || i.state !== "paid") && <>{all && i.club}{i.state !== "paid" && <>{all && ", "}{stateOf(i.state)}</>}</>} more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined} columns={[
          ...(all ? [{ name: "Club", cell: (i: (typeof rows)[number]) => i.club }] : []),
          { name: "Date", cell: (i) => date(i.issued_on) },
          { name: "Status", cell: (i) => <>{stateOf(i.state)}{i.open_minor > 0 && i.state !== "overdue" && <small>Due {date(i.due_on)}</small>}</> },
          { name: "Not paid", right: true, cell: (i) => (i.open_minor > 0 ? money(i.open_minor, i.currency) : null) },
          { name: "Total", right: true, phone: true, cell: (i) => money(i.total_minor, i.currency) },
        ]} />
      )}
    </Page>
  );
}

const writtenOffOf = (i: Invoice) => i.settlements.filter((s) => s.kind === "write_off").reduce((sum, s) => sum + s.amount_minor, 0);
/** How a bill with nothing left to pay came to its end. One that was written off is not called paid. */
function ended(i: Invoice) {
  const off = writtenOffOf(i), paid = i.total_minor - i.credited_minor - off;
  if (off <= 0) return (word[i.state] ?? i.state).toLowerCase();
  if (off === i.total_minor) return "written off";
  const parts = [paid > 0 && `${money(paid, i.currency)} paid`, i.credited_minor > 0 && `${money(i.credited_minor, i.currency)} taken off`, `${money(off, i.currency)} written off`].filter(Boolean);
  return parts.length < 3 ? parts.join(" and ") : `${parts[0]}, ${parts[1]} and ${parts[2]}`;
}

const settledBy: Record<string, string> = { payment: "Payment", credit: "Account credit", balance: "Paid ahead", refund: "Refund", dispute: "Disputed payment", write_off: "Written off", to_credit: "Kept as credit", gift_card: "Gift card" };

export function InvoicePage() {
  const { id = "" } = useParams();
  const [asking, setAsking] = useState<"pay" | "credit" | "parts">();
  const q = useQuery({ queryKey: ["billing", "invoice", id], queryFn: () => ask(api.GET("/v1/invoices/{id}", { params: { path: { id } } })) });
  const account = useQuery({ queryKey: ["billing", "account", q.data?.account_id], enabled: Boolean(q.data), queryFn: () => ask(api.GET("/v1/billing/accounts/{id}", { params: { path: { id: q.data!.account_id } } })) });
  const go = useNavigate(), list = useMay("billing.read"), [payment, setPayment] = useState<string>();
  useOnly(q.data?.club_id ?? "", (id) => { choose(id); go(list ? "/invoices" : "/members"); });
  const can = useCan(q.data?.club_id ?? ""), writes = can("billing.write"), today = useToday(q.data?.club_id);
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such invoice" action={<LinkButton to={list ? "/invoices" : "/members"}>{list ? "Go to invoices" : "Go to members"}</LinkButton>} /></Page>;
  if (q.error) return <Page title="Invoice"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Invoice"><Loading rows={8} /></Page>;
  const i = q.data, bill = i.kind === "invoice", open = bill && i.open_minor > 0;
  const kept = -i.settlements.filter((s) => s.kind === "to_credit").reduce((sum, s) => sum + s.amount_minor, 0);
  const payer = i.person_id ? <Link className="link" to={`/members/${i.person_id}/payments`}>{i.payer}</Link> : i.payer;
  return (
    <Page title={i.number} about={bill ? (open ? <>{money(i.open_minor, i.currency)}{i.open_minor < i.total_minor && <> of {money(i.total_minor, i.currency)}</>} is not paid, due {date(i.due_on)}.</> : `${money(i.total_minor, i.currency)}, ${ended(i)}.`) : `Credit note for ${money(i.total_minor, i.currency)}.`} actions={
      <>
        {writes && bill && i.state !== "credited" && <Menu words="More" items={[{ name: "Take an amount off", do: () => setAsking("credit") }, ...(open && !i.installments.length ? [{ name: "Pay in parts", do: () => setAsking("parts" as const) }] : []), ...(open ? [{ name: "Print", do: () => setTimeout(() => window.print()) }] : [])]} />}
        {!(writes && open) && <Button onClick={() => window.print()}>Print</Button>}
        {writes && open && <Button kind="blue" disabled={!account.data} onClick={() => setAsking("pay")}>Take payment</Button>}
      </>
    }>
      {bill && i.state !== "credited" && <WhoCan to={open ? "take a payment or change what is owed" : "take an amount off"} needs={["billing.write"]} club={i.club_id} />}
      {i.installments.length > 0 && <Section title="Paid in parts"><Facts rows={i.installments.map((p) => [date(p.due_on), <>{money(p.amount_minor, i.currency)}<small>{p.paid_minor >= p.amount_minor ? "Paid" : p.paid_minor > 0 ? `${money(p.paid_minor, i.currency)} paid` : p.due_on < today ? <Problem>Overdue</Problem> : "Not due yet"}</small></>])} /></Section>}
      {(i.settlements.length > 0 || i.credit_notes.length > 0) && (
        <Section title="What was paid">
          <Facts rows={[
            ["For", payer],
            ...i.settlements.map((s): [string, ReactNode] => [date(dayOf(s.created_at)), <>{money(s.amount_minor, i.currency)}<small>{s.kind === "payment" && s.source_id ? (can("billing.read") ? <Link className="link" to={`/payments?open=${s.source_id}`}>{s.label ?? how[s.how ?? ""] ?? "Payment"}</Link> : <TextButton onClick={() => setPayment(s.source_id!)}>{s.label ?? how[s.how ?? ""] ?? "Payment"}</TextButton>) : settledBy[s.kind] ?? s.kind}</small></>]),
            ...i.credit_notes.map((c): [string, ReactNode] => [date(c.issued_on), <><Link className="link" to={`/invoices/${c.id}`}>{c.number}</Link>, {money(c.total_minor, i.currency)}<small>{c.reason}</small></>]),
          ]} />
          {kept > 0 && <p className="quiet">{money(kept, i.currency)} was paid and then taken off, and went to the account as credit, which pays the next bills. A refund of the payment uses up that credit first.</p>}
        </Section>
      )}
      <Paper invoice={i} />
      {asking === "pay" && account.data && <TakePayment account={account.data} invoice={i} amount={i.open_minor} onClose={() => setAsking(undefined)} />}
      {payment && <PaymentPanel key={payment} id={payment} onClose={() => setPayment(undefined)} />}
      {asking === "credit" && <Credit invoice={i} onClose={() => setAsking(undefined)} />}
      {asking === "parts" && <Parts invoice={i} onClose={() => setAsking(undefined)} />}
    </Page>
  );
}

type Named = { name?: string; club?: string; address?: string | null; tax_number?: string | null; po_number?: string | null; note?: string | null };
const rate = (ppm: number) => `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 4 }).format(ppm / 10_000)}%`;

/** The invoice the way the payer gets it. Only this is printed. */
function Paper({ invoice: i }: { invoice: Invoice }) {
  const from = i.bill_from as Named, to = i.bill_to as Named, bill = i.kind === "invoice";
  return (
    <article className="paper" aria-label={`${bill ? "Invoice" : "Credit note"} ${i.number}`}>
      <header><div><h2 className="paper-title">{bill ? "Invoice" : "Credit note"}</h2><p>{i.number}</p></div><div><strong>{from.name}</strong>{from.address && <address>{from.address}</address>}{from.tax_number && <small>Tax number {from.tax_number}</small>}</div></header>
      <div className="to">
        <div><h2>To</h2><p>{to.name}</p>{to.address && <address>{to.address}</address>}{to.tax_number && <small>Tax number {to.tax_number}</small>}{to.po_number && <small>Order {to.po_number}</small>}</div>
        <div><p>Date: {date(i.issued_on)}</p>{bill && <p>Due: {date(i.due_on)}</p>}{i.period_start && i.period_end && <p>For {date(i.period_start)} to {date(i.period_end)}</p>}{i.reason && <p>{i.reason}</p>}</div>
      </div>
      <table>
        <thead><tr><th scope="col">What</th><th scope="col" className="right">Amount</th></tr></thead>
        <tbody>{i.lines.map((l) => <tr key={l.id}><th scope="row">{l.description}<small>{[l.person, l.detail, l.period_start && l.period_end && `${date(l.period_start)} to ${date(l.period_end)}`].filter(Boolean).join(", ")}</small></th><td className="right">{money(l.net_minor, i.currency)}</td></tr>)}</tbody>
      </table>
      <Sum lines={[["Before tax", money(i.net_minor, i.currency)], ...i.taxes.map((t): [ReactNode, ReactNode] => [`${t.name}, ${rate(t.rate_ppm)} of ${money(t.base_minor, i.currency)}`, money(t.tax_minor, i.currency)])]} total={["Total", money(i.total_minor, i.currency)]} />
      {from.note && <p className="end">{from.note}</p>}
    </article>
  );
}

function Credit({ invoice: i, onClose }: { invoice: Invoice; onClose: () => void }) {
  const most = i.can_come_off_minor, waits = i.disputed_minor + i.going_back_minor > 0;
  const [minor, setMinor] = useState<number | null>(most), [reason, setReason] = useState("");
  const send = useDo((_: void, key) => sure(() => api.POST("/v1/invoices/{id}/credit", { params: { path: { id: i.id } }, headers: key, body: { amount_minor: minor, reason } })), () => { toast("Taken off the invoice."); onClose(); });
  const settled = Math.max(0, (minor ?? 0) - i.open_minor);
  const writtenOff = Math.min(settled, writtenOffOf(i));
  const back = settled - writtenOff;
  const [refund, setRefund] = useState(false), go = useNavigate();
  const paid = i.settlements.filter((s) => s.kind === "payment" && s.source_id && s.amount_minor > 0);
  const given = i.settlements.filter((s) => s.kind === "refund" || s.kind === "dispute").reduce((sum, s) => sum - s.amount_minor, 0);
  const [payment, setPayment] = useState(paid[0]?.source_id ?? "");
  const canRefund = back > 0 && paid.reduce((sum, s) => sum + s.amount_minor, 0) > given, refunding = refund && canRefund;
  return (
    <Dialog title={`Take an amount off ${i.number}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (refunding) go(`/payments?open=${payment}&refund=${back}`); else if (!send.isPending && minor) send.mutate(); }}>
        <MoneyField label="Amount with tax" currency={i.currency} value={minor} onChange={setMinor} error={wrong(send.error, "amount_minor")} hint={most ? `Up to ${money(most, i.currency)}${waits ? " now" : ""}.` : "Nothing can come off this bill now."} />
        <StillWaits invoice={i} />
        {canRefund && (
          <Choose label={`${money(back, i.currency)} of it was paid already`} value={refund ? "refund" : "credit"} onChange={(e) => setRefund(e.target.value === "refund")} hint="One or the other. The money is never given twice.">
            <option value="credit">Keep it as credit on the account</option><option value="refund">Give the money back</option>
          </Choose>
        )}
        {back > 0 && !canRefund && <p>{money(back, i.currency)} of it was paid already, and is kept as credit.</p>}
        {writtenOff > 0 && !refunding && <p>{back > 0 ? "The other " : ""}{money(writtenOff, i.currency)} was written off and never paid. It does not become credit.</p>}
        {refunding && paid.length > 1 && <Choose label="Payment" value={payment} onChange={(e) => setPayment(e.target.value)}>{paid.map((s) => <option key={s.source_id} value={s.source_id!}>{money(s.amount_minor, i.currency)}, {date(dayOf(s.created_at))}</option>)}</Choose>}
        {refunding ? <p>{money(back, i.currency)} is refunded and taken off the bill, so no credit is left on the account.{(minor ?? 0) > back && ` The ${money((minor ?? 0) - back, i.currency)} that is not paid stays on the invoice.`}</p> : <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(send.error, "reason")} hint="Printed on the credit note." />}
        <Wrong error={send.error} fields={["amount_minor", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending} disabled={!minor || minor > most}>{refunding ? "Go to the refund" : "Make a credit note"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Why a part cannot come off the bill yet, and what settles it. */
function StillWaits({ invoice: i }: { invoice: Invoice }) {
  return (
    <>
      {i.disputed_minor > 0 && <p>The payer disputes {money(i.disputed_minor, i.currency)} of what was paid for this bill. That can come off once the dispute has ended.</p>}
      {i.going_back_minor > 0 && <p>A refund of {money(i.going_back_minor, i.currency)} is on its way. That can come off once the refund has gone out or has failed.</p>}
    </>
  );
}

/** Shares what is left over some months. The cents that do not divide go on the first part. */
function Parts({ invoice: i, onClose }: { invoice: Invoice; onClose: () => void }) {
  const today = useToday(i.club_id);
  const [n, setN] = useState(3), [from, setFrom] = useState<string | null>(today);
  const each = Math.floor(i.open_minor / n);
  const parts = from ? Array.from({ length: n }, (_, k) => ({ due_on: addMonths(from, k), amount_minor: k ? each : i.open_minor - each * (n - 1) })) : [];
  const save = useDo((_: void, key) => ask(api.POST("/v1/invoices/{id}/installments", { params: { path: { id: i.id } }, headers: key, body: { parts } })), () => { toast("Agreed. Each part is charged on its day."); onClose(); });
  return (
    <Dialog title={`Pay ${i.number} in parts`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && parts.length) save.mutate(); }}>
        <div className="two">
          <div className="field"><label htmlFor="parts">How many</label><select id="parts" value={n} onChange={(e) => setN(Number(e.target.value))}>{[2, 3, 4, 6, 9, 12].map((x) => <option key={x} value={x}>{x} parts</option>)}</select></div>
          <DateField label="First on" from={today} value={from} onChange={setFrom} />
        </div>
        <Sum lines={parts.map((p) => [date(p.due_on), money(p.amount_minor, i.currency)])} total={["Total", money(i.open_minor, i.currency)]} />
        <Wrong error={save.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!parts.length}>Agree to these parts</Button></footer>
      </form>
    </Dialog>
  );
}
