import type { Schemas } from "../../api";
import { date, every, money } from "../../format";
import { Failed } from "../../ui";
import { Changes } from "./change";
import { dayAt, type Membership as Its, useClubs, useMe, useMemberships, useVisit } from "./data";
import { both, Fact, Nothing, Part, Row, Waits } from "./parts";

const sum = (m: Schemas["Money"]) => money(m.amount_minor, m.currency);
const words: Record<string, string> = { active: "Active", frozen: "Frozen", pending: "Not started yet", ended: "Ended" };

export function Membership() {
  const all = useMemberships(), clubs = useClubs(), visit = useVisit(), asked = both(all, clubs, visit), now = all.data?.filter((m) => m.state !== "ended") ?? [], old = all.data?.filter((m) => m.state === "ended") ?? [];
  return (
    <>
      <h1 tabIndex={-1}>Membership</h1>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : asked.isPending || !visit.data ? <Waits rows={2} tall /> : !now.length ? <Nothing>You have no membership. To get one, please see the front desk.</Nothing> : now.map((m) => /* A club that has closed is not among the clubs any more. */ <One key={m.id} m={m} zone={clubs.data?.find((c) => c.id === m.club_id)?.time_zone ?? visit.data.club.time_zone} />)}
      {old.length > 0 && <Part title="Ended"><ul>{old.map((m) => <Row key={m.id} title={m.plan} text={`${date(m.starts_on)} to ${m.ends_on ? date(m.ends_on) : ""}, ${m.club}`} />)}</ul></Part>}
    </>
  );
}

function One({ m, zone }: { m: Its; zone: string }) {
  const me = useMe().data, visit = useVisit().data;
  const picture = visit?.pictures[""];
  return (
    <div className="m-cols m-membership">
      <div>
        <section className="m-pass">
          {picture && <img src={picture} alt="" />}
          <p>{m.club}</p><h2>{m.plan}</h2><p className="m-ends"><span>{me && `${me.first_name} ${me.last_name}`}</span><span>{words[m.state]}</span></p>
        </section>
        <dl>
          {m.price && <Fact name="Price">{sum(m.price)} {every[m.billing_cadence]}</Fact>}
          <Fact name="Covers">{m.covers.join(", ")}</Fact>
          <Fact name="Since">{date(m.starts_on)}</Fact>
          {m.commitment_ends_on && m.commitment_ends_on >= dayAt(new Date(), zone) && <Fact name="Runs at least until">{date(m.commitment_ends_on)}</Fact>}
          {m.freeze && <Fact name="Frozen">{date(m.freeze.starts_on)}{m.freeze.ends_on ? ` to ${date(m.freeze.ends_on)}` : ", with no end yet"}</Fact>}
          {m.ends_on && <Fact name="Last day">{date(m.ends_on)}</Fact>}
        </dl>
      </div>
      {m.pays && <Changes m={m} zone={zone} />}
    </div>
  );
}
