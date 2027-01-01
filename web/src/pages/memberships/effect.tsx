import { Fragment, type ReactNode } from "react";
import { Link } from "react-router";
import type { Schemas } from "../../api";
import { count, date, local, money } from "../../format";
import { Effect, Facts, Problem, stateWord } from "../../ui";
import { type Outlook, price } from "./data";

type Payment = NonNullable<Outlook["next_payment"]>;

/** The next sum, and what it is made of when that is more than one plain price. What a company pays comes on top, by its name where it is known. */
export function NextPayment({ of: p, currency, plan, company = "the company" }: { of: Payment; currency: string; /** Anything else that is paid for is named. */ plan?: string; company?: string }) {
  const one = p.parts.length === 1 && !p.parts[0]!.days ? p.parts[0]! : undefined, plain = one && !one.company_minor && (!plan || one.text === plan);
  if (one && !plain && !one.company_minor) return <>{money(p.amount_minor, currency)} on {date(p.on)}<small>{local(one.text)}</small></>;
  if (one && one.company_minor > 0) return <>{money(p.amount_minor, currency)} on {date(p.on)}<small>{company[0]!.toUpperCase() + company.slice(1)} pays {money(one.company_minor, currency)}</small></>;
  return (
    <>
      {money(p.amount_minor, currency)} on {date(p.on)}
      {!plain && p.parts.map((x, n) => (
        <small key={n}>
          {local(x.text)}{x.days ? `, ${count(x.days)} of ${count(x.of_days!)} days` : ""}: {money(x.amount_minor, currency)}{x.company_minor > 0 && `, ${company} pays ${money(x.company_minor, currency)}`}
        </small>
      ))}
      {p.tax_included_minor != null && <small>Includes {money(p.tax_included_minor, currency)} tax</small>}
    </>
  );
}

const Lines = ({ children }: { children: ReactNode[] }) => <>{children.map((c, n) => <Fragment key={n}>{n > 0 && <br />}{c}</Fragment>)}</>;

/** Exactly what a change would do, before it is saved. */
export function WhatChanges({ effect: e }: { effect: Schemas["Effect"] }) {
  const { before, after, currency } = e;
  const later = after.moments.filter((m) => m.on >= e.on);
  const moments = (later.length ? later : after.moments.slice(0, 1)).slice(0, 4);
  const plan = before?.moments[0]?.plan;
  const next = after.next_payment, was = before?.next_payment;
  const moved = was && next && (was.amount_minor !== next.amount_minor || was.on !== next.on);
  const rows: [string, ReactNode][] = moments.map((m) => {
    if (m.state === "ended") return after.ends_on ? ["Last day", date(after.ends_on)] : [date(m.on), "Called off. Nothing is owed."];
    const pays = price(m.pays_minor, currency, m.cadence);
    return [date(m.on), [m.plan !== plan && m.plan, m.state !== "active" && stateWord(m.state), pays].filter(Boolean).join(", ")];
  });
  if (before && after.ends_on !== before.ends_on && !moments.some((m) => m.state === "ended")) rows.push(["Last day", after.ends_on ? date(after.ends_on) : "None. It goes on."]);
  if (before && after.commitment_ends_on !== before.commitment_ends_on && after.commitment_ends_on) rows.push(["Commitment", `Until ${date(after.commitment_ends_on)}`]);
  if (e.fee_minor !== 0) rows.push(["Fee", `${money(e.fee_minor, currency)}, once`]);
  if (e.paid_ahead_minor > 0) rows.push([next ? "Less on the next bill" : "Given back as credit", `${money(e.paid_ahead_minor, currency)}, for days billed already`]);
  if (e.paid_ahead_minor < 0) rows.push(["More on the next bill", `${money(-e.paid_ahead_minor, currency)}, for days billed already`]);
  for (const h of e.held_back) rows.push([h.amount_minor == null ? "Other club" : h.amount_minor > 0 ? "Back later" : "More later", <>{local(h.text)}{h.person_id && <> <Link className="link" to={`/members/${h.person_id}/payments`}>Open Payments</Link></>}</>]);
  if (e.paid_elsewhere_minor) rows.push([e.paid_elsewhere_minor > 0 ? "To give back by hand" : "To take by hand", `${money(Math.abs(e.paid_elsewhere_minor), currency)}, for days that another system billed`]);
  rows.push(["Next payment", next ? <><NextPayment of={next} currency={currency} />{moved && <small>It was {money(was.amount_minor, currency)} on {date(was.on)}.</small>}</> : "None"]);
  if (e.no_way_to_pay) rows.push(["Payment method", <Problem key="method">{local(e.no_way_to_pay)}</Problem>]);
  if (e.lost.length) rows.push(["Lost", <Lines key="lost">{e.lost.map(local)}</Lines>]);
  if (e.set_aside.length) rows.push(["Will not happen", <Lines key="aside">{e.set_aside.map((s) => `${s.title} on ${date(s.on)}. ${local(s.why)}`)}</Lines>]);
  if (e.terms.length) rows.push(["Terms", <Lines key="terms">{e.terms.map((t) => (t.ok ? local(t.text) : <Problem key={t.text}>{local(t.text)}</Problem>))}</Lines>]);
  return <Effect><Facts rows={rows} /></Effect>;
}
