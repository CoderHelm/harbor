import type { Schemas } from "../../api";
import { money } from "../../format";
import { Failed } from "../../ui";
import { Asked, useRequests } from "./asked";
import { Changes } from "./change";
import { dated, dayAt, type Membership as Its, useClubs, useMemberships, useVisit } from "./data";
import { Back, both, Fact, Nothing, Part, Row, Waits } from "./parts";
import { Plan } from "./you";

const sum = (m: Schemas["Money"]) => money(m.amount_minor, m.currency);

export function Membership() {
  const all = useMemberships(), clubs = useClubs(), visit = useVisit(), asked = both(all, clubs, visit), now = all.data?.filter((m) => m.state !== "ended") ?? [], old = all.data?.filter((m) => m.state === "ended") ?? [];
  const day = (on: string) => dated(on, dayAt(new Date(), visit.data!.club.time_zone));
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Membership</h1>
      <Asked about="membership" />
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : asked.isPending || !visit.data ? <Waits rows={5} /> : !now.length ? <Nothing>You have no membership. To get one, please see the front desk.</Nothing> : now.map((m) => /* A club that has closed is not among the clubs any more. */ <One key={m.id} m={m} zone={clubs.data?.find((c) => c.id === m.club_id)?.time_zone ?? visit.data.club.time_zone} />)}
      {old.length > 0 && visit.data && <Part title="Ended"><ul>{old.map((m) => <Row key={m.id} title={m.plan} text={`${day(m.starts_on)} to ${m.ends_on ? day(m.ends_on) : ""}, ${m.club}`} />)}</ul></Part>}
    </>
  );
}

function One({ m, zone }: { m: Its; zone: string }) {
  // Until the club has answered, nothing else can be asked for.
  const asked = useRequests().data?.some((r) => r.result_id === m.id);
  const today = dayAt(new Date(), zone), day = (on: string) => dated(on, today);
  return (
    <div className="m-two">
      <Part title={m.plan}>
        <Plan m={m} more={<>
          <Fact name="Club">{m.club}</Fact>
          <Fact name={m.state === "pending" ? "Starts" : "Since"}>{day(m.starts_on)}</Fact>
          {m.commitment_ends_on && m.commitment_ends_on >= today && <Fact name="Runs at least until">{day(m.commitment_ends_on)}</Fact>}
          {m.freeze && <Fact name="Frozen">{day(m.freeze.starts_on)}{m.freeze.ends_on ? ` to ${day(m.freeze.ends_on)}` : ", with no end yet"}</Fact>}
          {m.next_payment && <Fact name="Next payment">{day(m.next_payment.on)}, {sum(m.next_payment.amount)}</Fact>}
          {m.ends_on && <Fact name="Last day">{day(m.ends_on)}</Fact>}
        </>} />
      </Part>
      {m.pays && !asked && <Changes m={m} zone={zone} />}
    </div>
  );
}
