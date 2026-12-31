import { useState } from "react";
import { Navigate, useSearchParams } from "react-router";
import { count, date, many, money, phone } from "../../format";
import { useClub } from "../../club";
import { useClubAsked } from "../../scope";
import { useMay } from "../../session";
import { type Bulk, type Chosen, type Col, type FilterField, ListPage, Panel, type View } from "../../ui";
import { Balances } from "../billing/balance";
import { Collecting, useBesides } from "../billing/owed";
import { club, first, options, type Person, plan, Contact, useColumns, useCurrency, Write } from "./shared";

/** One person or company that owes, with why. */
type Debt = Person & { kind: string; owes_minor: number; late_days: number; why: string | null; tries: number; told_on: string | null; card: string | null; invoices: number };
const whys: Record<string, string> = { declined: "Card declined", expired: "Card expired", funds: "Not enough money", closed: "Account closed", no_method: "No payment method", invoice: "Pays by invoice" };

// The question is whom to go after first, and what is in the way.
const all: Col<Debt>[] = [
  { key: "club", name: "Club", width: 165, sort: "club", cell: (r) => r.club, phone: "below" },
  { key: "owes", name: "Owes", width: 120, right: true, sort: "owes", cell: (r) => r.currency && money(r.owes_minor, r.currency), phone: "right" },
  { key: "late_days", name: "Days late", width: 100, right: true, sort: "late_days", cell: (r) => (r.late_days ? count(r.late_days) : null), phone: "below", small: (r) => (r.late_days ? `${many(r.late_days, "day")} late` : null) },
  { key: "why", name: "Why", width: 165, sort: "why", cell: (r) => (r.why ? whys[r.why] ?? r.why : r.late_days ? null : "Not due yet") },
  { key: "card", name: "Payment method", width: 170, off: true, cell: (r) => r.card },
  { key: "tries", name: "Tries", width: 75, spare: 2, right: true, sort: "tries", cell: (r) => r.tries || null },
  { key: "told_on", name: "Last reminder", width: 130, spare: 3, sort: "told_on", cell: (r) => r.told_on && date(r.told_on) },
  { key: "phone", name: "Phone", width: 150, spare: 1, cell: (r) => r.phone && phone(r.phone) },
  { key: "plan", name: "Membership", width: 150, off: true, cell: (r) => r.plan },
  { key: "invoices", name: "Invoices", width: 90, right: true, off: true, cell: (r) => r.invoices },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "refused", name: "Card declined", empty: "No declined cards", where: ["why:any:declined,expired,funds"] },
  { id: "no", name: "No payment method", empty: "No payers without a payment method", where: ["why:any:no_method,closed"] }, { id: "late", name: "Over 60 days", empty: "No bills are more than 60 days overdue", where: ["late_days:over:60"], sort: "-late_days", later: true },
  { id: "untold", name: "Not reminded", where: ["told_on:empty:yes"], later: true },
];
const before: Record<string, string> = { declined: "refused", no_method: "no", all: "all" };

const pageOf = (r: Debt) => (r.kind === "company" ? `/companies/${r.id}` : `/members/${r.id}/payments`);

/** Every person and company that owes, and what waits for somebody at the club. */
export function Unpaid() {
  const [params] = useSearchParams(), filter = params.get("filter"), asked = useClubAsked();
  if (asked) return <Navigate to="/owed" replace />;
  if (filter && before[filter]) return <Navigate to={`/owed?view=${before[filter]}`} replace />;
  return filter ? <Collecting key={filter} filter={filter} views={views} /> : <Owing />;
}

function Owing() {
  const sends = useMay("messages.send"), currency = useCurrency(), columns = useColumns(all), [doing, setDoing] = useState<Chosen<Debt>>(), besides = useBesides(useClub().id);
  const bulk: Bulk<Debt>[] = sends ? [{ name: "Send a reminder", action: "unpaid.remind", key: "r", run: setDoing }] : [];
  const fields: FilterField[] = [
    { key: "kind", name: "Payer", kind: "choice", options: options({ person: "People", company: "Companies" }) }, club, { key: "late_days", name: "Days late", kind: "number", unit: "days" }, { key: "owes", name: `Owes, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) }, { key: "why", name: "Why", kind: "choice", options: options(whys) }, { key: "tries", name: "Tries", kind: "number" },
    { key: "told_on", name: "Last reminder", kind: "day" }, plan,
  ];
  return (
    <>
      <ListPage<Debt>
        jump list="unpaid" adds={(_, n) => (n === 1 ? " owes:" : " owe:")} title="Unpaid" noun={["payer", "payers"]} hint="Name, number, phone or email" sort="-owes" first={first} columns={columns} views={views} besides={besides} fields={fields} to={pageOf} bulk={bulk}
        empty={{ title: "Nobody owes anything", children: "Whoever does not pay on time is listed here the next morning." }}
        panel={(r, close) => <Panel key={r.id} title={r.name} about={[r.number, r.club].filter(Boolean).join(", ")} to={pageOf(r)} follows onClose={close}><Balances of={r.id} company={r.kind === "company"} full /><Contact row={r} /></Panel>}
      />
      {doing && <Write what={doing} list="unpaid" reminder onClose={() => setDoing(undefined)} />}
    </>
  );
}
