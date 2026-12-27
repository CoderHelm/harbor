import { useMemo } from "react";
import { Link } from "react-router";
import type { Schemas } from "../api";
import { count, money } from "../format";
import { useMay } from "../session";
import { type Col, ListPart, Section } from "../ui";
import { billsElsewhere, billsSome } from "./billing/nobody";
import { whichFirst } from "./lists/shared";

type Club = Schemas["ClubRow"];
const number = (n?: number | null) => (n ? count(n) : <span className="quiet">{n === 0 ? "0" : ""}</span>);
const people = (c: Club, n: number | null | undefined, standing: string, what: string) => (n ? <Link className="number" to={`/members?club=${c.id}&standing=${standing}`} aria-label={`${count(n)} ${what} at ${c.name}`}>{count(n)}</Link> : number(n));
/** To the unit in a table of many, and to the cent for whoever rests the mouse on it. */
const whole = (minor: number | null | undefined, currency: string) => (typeof minor === "number" ? <span title={money(minor, currency)} className={minor ? undefined : "quiet"}>{money(minor, currency, true)}</span> : null);
const elsewhere = (c: Club) => { const says = billsElsewhere[c.billed_by ?? ""]; return says && <span className="quiet">{says}</span>; };
/** What Harbor knows is shown, wherever members are billed. The words only stand in place of nothing: here, or else under what is billed. */
const overdue = (c: Club) => (c.overdue_minor == null ? elsewhere(c) : c.billed_by === "some_members" ? <span className="worded" title={billsSome.more}>{whole(c.overdue_minor, c.currency)}<small>{billsSome.says}</small></span> : whole(c.overdue_minor, c.currency));
const waits: Col<Club>[] = [
  { key: "overdue", name: "Overdue", width: 180, right: true, sort: "overdue", cell: overdue, phone: "right", small: (c) => (c.overdue_minor ? overdue(c) : null) },
  { key: "owing", name: "Payers who owe", width: 130, right: true, sort: "owing", cell: (c) => number(c.owing), phone: "below", small: (c) => { const owe = c.owing ? `${count(c.owing)} owe` : null, says = billsElsewhere[c.billed_by ?? ""]; return says ? (owe ? `${owe}. ${says}` : says) : owe; } },
  { key: "no_way_to_pay", name: "No payment method", width: 150, right: true, sort: "no_way_to_pay", cell: (c) => number(c.no_way_to_pay) },
];
const members: Col<Club>[] = [
  { key: "active", name: "Active", width: 110, spare: 2, right: true, sort: "active", cell: (c) => people(c, c.active, "active", "active members"), phone: "below", small: (c) => `${count(c.active ?? 0)} active` },
  { key: "frozen", name: "Frozen", width: 110, spare: 1, right: true, sort: "frozen", cell: (c) => people(c, c.frozen, "frozen", "frozen members") },
];
const billed: Col<Club> = { key: "monthly", name: "Billed a month", width: 180, right: true, sort: "monthly", cell: (c) => (c.monthly_minor == null && c.overdue_minor != null ? elsewhere(c) : whole(c.monthly_minor, c.currency)) };

/** What is owed, who is a member and what is billed at each club of `scope`, or at every club. Those with the most to do come first. */
export function Balances({ clubs: all, scope }: { clubs: Pick<Schemas["Club"], "currency">[]; scope?: string }) {
  const bills = useMay("billing.read");
  const columns = useMemo(() => {
    const first = whichFirst(all);
    return bills ? [...waits.map((c) => (c.key === "overdue" ? { ...c, first } : c)), ...members, { ...billed, first }] : members;
  }, [all, bills]);
  return (
    <Section title="Clubs">
      <ListPart<Club> list="clubs" scope={scope} title="Clubs" noun={["club", "clubs"]} hint="Name of a club" first={{ name: "Club", width: 260, sort: "name", cell: (c) => c.name }} columns={columns} always={open} sort={bills ? "-overdue" : "-active"} to={(c) => `/?club=${c.id}`} />
      {bills && <p className="hint">A yearly price counts as a twelfth. Frozen memberships are not in the amount. No payment method counts the members who are at home at the club.</p>}
    </Section>
  );
}
const open = ["state:none:closed"];
