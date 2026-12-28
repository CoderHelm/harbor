import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { count, money } from "../format";
import { Bone, type Col, ListPart, State } from "../ui";
import { billsElsewhere, billsSome } from "./billing/nobody";
import { whichFirst } from "./lists/shared";

type Club = Schemas["ClubRow"];
const number = (n?: number | null) => (n ? count(n) : <span className="quiet">{n === 0 ? "0" : ""}</span>);
/** A number opens the list of exactly those it counts. */
const list = (c: Club, n: number | null | undefined, to: string, what: string) => (n ? <Link className="number" to={to} aria-label={`${count(n)} ${what} at ${c.name}`}>{count(n)}</Link> : number(n));
const owing = (c: Club) => `/owed?club=${c.id}`, noWay = (c: Club) => `/members?club=${c.id}&own=1&where=needs:any:way_to_pay&where=club_id:any:${c.id}`, standing = (c: Club, is: string) => `/members?club=${c.id}&standing=${is}`;
/** To the unit in a table of many, and to the cent for whoever rests the mouse on it. */
const whole = (minor: number | null | undefined, currency: string) => (typeof minor === "number" ? <span title={money(minor, currency)} className={minor ? undefined : "quiet"}>{money(minor, currency, true)}</span> : null);
const elsewhere = (c: Club) => { const says = billsElsewhere[c.billed_by ?? ""]; return says && <span className="quiet">{says}</span>; };
/** What Harbor knows is shown, wherever members are billed. The words only stand in place of nothing: here, or else under what is billed. */
const overdue = (c: Club) => (c.overdue_minor == null ? elsewhere(c) : c.billed_by === "some_members" ? <span className="worded" title={billsSome.more}>{whole(c.overdue_minor, c.currency)}<small>{billsSome.says}</small></span> : whole(c.overdue_minor, c.currency));
const waits: Col<Club>[] = [
  { key: "overdue", name: "Overdue", width: 180, right: true, sort: "overdue", cell: overdue, phone: "right", small: (c) => (c.overdue_minor ? overdue(c) : null) },
  { key: "owing", name: "Payers who owe", width: 130, right: true, sort: "owing", cell: (c) => list(c, c.owing, owing(c), "payers owe"), phone: "below", small: (c) => { const owe = c.owing ? `${count(c.owing)} owe` : null, says = billsElsewhere[c.billed_by ?? ""]; return says ? (owe ? `${owe}. ${says}` : says) : owe; } },
  { key: "no_way_to_pay", name: "No payment method", width: 150, right: true, sort: "no_way_to_pay", cell: (c) => list(c, c.no_way_to_pay, noWay(c), "people have no payment method") },
];
const members: Col<Club>[] = [
  { key: "active", name: "Active", width: 110, spare: 2, right: true, sort: "active", cell: (c) => list(c, c.active, standing(c, "active"), "active members"), phone: "below", small: (c) => `${count(c.active ?? 0)} active` },
  { key: "frozen", name: "Frozen", width: 110, spare: 1, right: true, sort: "frozen", cell: (c) => list(c, c.frozen, standing(c, "frozen"), "frozen members") },
];
const billed: Col<Club>[] = [{ key: "monthly", name: "Memberships a month", width: 190, right: true, sort: "monthly", cell: (c) => (c.monthly_minor == null && c.overdue_minor != null ? elsewhere(c) : whole(c.monthly_minor, c.currency)) }];

type Paid = Pick<Schemas["Club"], "currency">[];
const columns = [...waits, ...members, ...billed];

/** The same of one club: its numbers, and no table of one row. */
export function ClubBalances({ scope }: { scope?: string }) {
  const q = useQuery({ queryKey: ["clubs", "balances", scope], queryFn: () => ask(api.GET("/v1/clubs/page", { params: { query: { scope, where: [], limit: 1 } } })) });
  const c = q.data?.rows[0];
  if (q.error && !c) return <State error={q.error} again={() => q.refetch()} />;
  const full = (minor?: number | null) => (minor == null ? undefined : c && money(minor, c.currency));
  const tile = (name: string, value: ReactNode, to?: string, also?: string) => {
    const its = <><span className="name">{name}</span><b>{q.isPending ? <Bone width="5ch" /> : value ?? <small>{(c && elsewhere(c)) ?? "No data"}</small>}</b><span className="vs"><span>{also}</span></span></>;
    return <li key={name}>{to && value !== "0" ? <Link className="tile" to={to}>{its}</Link> : <div className="tile">{its}</div>}</li>;
  };
  return (
    <ul className="report-numbers of-club" aria-label="Balances" aria-busy={q.isPending}>
      {tile("Overdue", full(c?.overdue_minor), undefined, c?.billed_by === "some_members" ? billsSome.says : undefined)}
      {tile("Payers who owe", count(c?.owing ?? 0), c && owing(c))}
      {tile("No payment method", count(c?.no_way_to_pay ?? 0), c && noWay(c))}
      {tile("Active", count(c?.active ?? 0), c && standing(c, "active"))}
      {tile("Frozen", count(c?.frozen ?? 0), c && standing(c, "frozen"))}
      {tile("Memberships a month", full(c?.monthly_minor), undefined, hint)}
    </ul>
  );
}
const hint = "A yearly price counts as a twelfth. Frozen memberships are not in the amount.";

/** What is owed, who is a member and what the memberships come to at each club of `scope`, or at every club. Those with the most to do come first. */
export function Balances({ all, clubs, scope }: { all: Paid; /** Those of `scope`. */ clubs: Paid; scope?: string }) {
  const its = useMemo(() => { const first = whichFirst(all, clubs); return columns.map((c) => (c.key === "overdue" ? { ...c, first } : c)); }, [all, clubs]);
  return (
    <>
      <ListPart<Club> list="clubs" scope={scope} title="Clubs" noun={["club", "clubs"]} hint="Name of a club" first={{ name: "Club", width: 300, sort: "name", cell: (c) => c.name }} columns={its} always={open} sort="-overdue" to={(c) => `/?club=${c.id}&view=balances`} />
      <p className="hint">{hint} No payment method counts the members who are at home at the club.</p>
    </>
  );
}
const open = ["state:none:closed"];
