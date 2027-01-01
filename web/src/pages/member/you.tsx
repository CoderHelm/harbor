import { Link } from "react-router";
import type { Schemas } from "../../api";
import { date, money, phone } from "../../format";
import { Failed } from "../../ui";
import { dayAt, due, longDay, type Membership, useBalance, useChildren, useFamily, useLook, useMe, useMemberships, usePapers, useVisit } from "./data";
import { both, Face, Photo, Row, Waits } from "./parts";
import { everything, PayButton } from "./pay";
import { Receipts } from "./receipts";

export const states: Record<string, string> = { active: "Active", frozen: "Frozen", pending: "Not started yet", ended: "Ended" };
const month = (day: string) => new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric", timeZone: "UTC" }).format(new Date(`${day}T00:00:00Z`));

/** The membership as a card, with the faces of whoever it is for. */
export function Pass({ m }: { m: Membership }) {
  const { people } = useFamily(), covered = people.filter((p) => m.covers.includes(p.name));
  return (
    <section className="m-pass">
      <Photo id={useLook()?.picture} />
      <p><b>{m.club}</b><span>{states[m.state]}</span></p>
      <div><div><h2>{m.plan}</h2><small>{m.state === "pending" ? `From ${date(m.starts_on)}` : `Since ${month(m.starts_on)}`}</small></div>{covered.length > 1 && <span className="m-faces">{covered.map((p) => <Face key={p.id} who={p} />)}</span>}</div>
    </section>
  );
}

/** The next payment of each membership, as the club's own books have it. It says no day on which a card is charged, because that is another one. */
export function Ahead({ all, balance }: { all: Membership[]; balance: Schemas["Balance"][] }) {
  const some = all.filter((m) => m.next_payment), zone = useVisit().data?.club.time_zone;
  if (!zone) return null;
  const today = dayAt(new Date(), zone);
  return some.map((m) => {
    const card = balance.find((b) => b.club_id === m.club_id)?.pays_with;
    return <p key={m.id} className="m-ahead">Next payment {m.next_payment!.on.slice(0, 4) === today.slice(0, 4) ? longDay(m.next_payment!.on) : date(m.next_payment!.on)}, {money(m.next_payment!.amount.amount_minor, m.next_payment!.amount.currency)}{some.length > 1 && ` for ${m.plan}`}{card && `, from ${card}`}</p>;
  });
}

/** A club whose current system keeps the balance. */
export const AskClub = ({ all }: { all: Schemas["Balance"][] }) => all.map((b) => <p key={b.club_id + b.currency} className="m-paid">Ask {b.club} what you owe and which card is on file.</p>);

/** Everything about the member that is no class: what they have, what is to pay, and the way to the rest. */
export function You() {
  const me = useMe().data, children = useChildren().data, papers = usePapers().data, balance = useBalance(), plans = useMemberships(), sums = both(balance, plans);
  const now = plans.data?.filter((m) => m.state !== "ended") ?? [], owes = due(balance.data), card = balance.data?.find((b) => b.pays_with)?.pays_with, elsewhere = balance.data?.filter((b) => b.kept_elsewhere) ?? [], here = (balance.data?.length ?? 0) - elsewhere.length;
  return (
    <>
      <h1 tabIndex={-1}>{me ? `${me.preferred_name || me.first_name} ${me.last_name}` : "You"}</h1>
      <div className="m-halves">
        <div>
          {plans.error ? null : plans.isPending ? <div className="m-pass m-wait" /> : now.map((m) => <Link key={m.id} className="m-to-pass" to="/my/membership"><Pass m={m} /></Link>)}
          {sums.error ? <Failed error={sums.error} again={() => sums.refetch()} /> : sums.isPending ? <Waits rows={1} /> : (
            <>
              {owes.length ? owes.map((b) => <section key={b.club_id + b.currency} className="m-due"><div><h2>To pay now</h2><p className="m-sum">{money(b.owes_minor, b.currency)}</p>{balance.data!.length > 1 && <small>{b.club}</small>}</div><PayButton bill={everything(b)} /></section>) : here > 0 && <p className="m-paid">Everything is paid.</p>}
              <AskClub all={elsewhere} />
              <Ahead all={now} balance={balance.data ?? []} />
            </>
          )}
          <div className="m-only-wide"><Receipts few /></div>
        </div>
        <ul className="m-list">
          <Row icon="family" title="Family" text={children && (children.length ? children.map((c) => c.first_name).join(", ") : "Nobody is linked to you")} to="/my/family" />
          <Row icon="paper" title="Papers" text={papers && (papers.length ? papers.map((p) => p.title).slice(0, 2).join(", ") : "Everything is signed")} end={papers?.length ? <span className="m-tag">{papers.length} to sign</span> : undefined} to="/my/papers" />
          <Row icon="bill" title="Bills and card" text={balance.data && (card ?? (here || !elsewhere.length ? "No card on file" : undefined))} to="/my/bills" />
          <Row icon="pause" title="Freeze, change or end" text={plans.data && (now.map((m) => m.plan).join(", ") || "You have no membership")} to="/my/membership" />
          <Row icon="mail" title="Messages" text="From the club" to="/my/messages" />
          <Row icon="you" title="Your details" text={me && (me.phone ? phone(me.phone) : "No phone number")} to="/my/details" />
        </ul>
      </div>
    </>
  );
}
