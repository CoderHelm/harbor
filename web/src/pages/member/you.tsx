import type { ReactNode } from "react";
import type { Schemas } from "../../api";
import { every, many, money, phone } from "../../format";
import { Failed } from "../../ui";
import { date, dayAt, due, longDay, type Membership, said, type Undecided, useBalance, useChildren, useMe, useMemberships, usePapers, useVisit } from "./data";
import { both, Fact, Part, Row, Waits } from "./parts";
import { everything, PayButton } from "./pay";
import { Due, Receipts, useReceipts } from "./receipts";

export const states: Record<string, string> = { active: "Active", frozen: "Frozen", pending: "Not started yet", ended: "Ended" };

/** What is to pay, with the one button of the page, or that there is nothing. */
export function ToPay() {
  const balance = useBalance(), zone = useVisit().data!.club.time_zone, owes = due(balance.data), here = balance.data?.filter((b) => !b.kept_elsewhere) ?? [], open = useReceipts().data?.pages[0]?.receipts.filter((r) => r.state === "open") ?? [];
  if (balance.error) return <Failed error={balance.error} again={() => balance.refetch()} />;
  if (balance.isPending) return <Waits rows={1} />;
  return (
    <>
      {owes.map((b) => {
        const first = open.filter((r) => r.club_id === b.club_id && r.total.currency === b.currency).map((r) => r.due_on).filter((d) => d !== undefined).sort()[0];
        return <section key={b.club_id + b.currency} className="m-pay"><div><h2>{money(b.owes_minor, b.currency)} to pay</h2><p className="m-note">{first && <Due on={first} zone={zone} />}{owes.length > 1 && `${first ? ", " : ""}${b.club}`}</p></div><PayButton bill={everything(b)} /></section>;
      })}
      {balance.data.map((b) => ({ ...b, open: (b as Undecided).undecided_minor ?? 0 })).filter((b) => b.open > 0).map((b) => <p key={`undecided ${b.club_id}${b.currency}`} className="m-note">{money(b.open, b.currency)} is for a place that ended. The club is still working out what you owe, and there is nothing to pay until then.</p>)}
      {!owes.length && here.length > 0 && <h2 className="m-paid">Nothing to pay</h2>}
      {balance.data.filter((b) => b.kept_elsewhere).map((b) => <p key={b.club_id + b.currency} className="m-note">To see what you owe {b.club}, please see the front desk.</p>)}
    </>
  );
}

/** The next payment of each membership, as the club's own books have it. It says no day on which a card is charged, because that is another one. */
export function Ahead({ all, balance }: { all: Membership[]; balance: Schemas["Balance"][] }) {
  const some = all.filter((m) => m.next_payment), zone = useVisit().data!.club.time_zone, today = dayAt(new Date(), zone);
  return some.map((m) => {
    const card = balance.find((b) => b.club_id === m.club_id)?.pays_with;
    return <p key={m.id} className="m-note">Next payment {m.next_payment!.on.slice(0, 4) === today.slice(0, 4) ? longDay(m.next_payment!.on) : date(m.next_payment!.on)}, {money(m.next_payment!.amount.amount_minor, m.next_payment!.amount.currency)}{some.length > 1 && ` for ${m.plan}`}{card && `, from ${card}`}</p>;
  });
}

/** What a membership is, in a few lines. */
export function Plan({ m, more }: { m: Membership; more?: ReactNode }) {
  return (
    <dl className="m-dl">
      <Fact name="State">{states[m.state]}</Fact>
      {m.price && <Fact name="Price">{money(m.price.amount_minor, m.price.currency)} {every[m.billing_cadence]}</Fact>}
      <Fact name="Covers">{m.covers.join(", ")}</Fact>
      {more}
    </dl>
  );
}

/** Everything about the member that is no class: what is to pay, and the way to the rest with the one fact that matters. */
export function You() {
  const me = useMe().data, children = useChildren().data, papers = usePapers().data, balance = useBalance(), plans = useMemberships();
  const now = plans.data?.filter((m) => m.state !== "ended") ?? [], owes = due(balance.data);
  return (
    <>
      <h1 tabIndex={-1}>{me ? `${me.preferred_name || me.first_name} ${me.last_name}` : "You"}</h1>
      <div className="m-two">
        <div>
          <div className="m-sums"><ToPay /><Ahead all={now} balance={balance.data ?? []} /></div>
          <ul>
            <Row title="Family" end={children && (children.length ? many(children.length, "person", "people") : "Nobody yet")} to="/my/family" />
            <Row title="Membership" end={plans.data && (now.map((m) => m.plan).join(", ") || "None")} to="/my/membership" />
            <Row title="Bills" end={owes.length ? undefined : balance.data?.find((b) => b.pays_with)?.pays_with} to="/my/bills" />
            <Row title="Papers" end={papers && (papers.length ? <span className="m-ink">{papers.length} to sign</span> : "All signed")} to="/my/papers" />
            <Row title="Messages" to="/my/messages" />
            <Row title="Your details" end={me && (me.phone ? phone(me.phone) : "No phone number")} to="/my/details" />
          </ul>
        </div>
        <aside className="m-only-wide">
          {now.map((m) => <Part key={m.id} title={said(m.plan, now.length > 1 && m.club)} asked={both(plans)}><Plan m={m} /></Part>)}
          <Receipts few />
        </aside>
      </div>
    </>
  );
}
