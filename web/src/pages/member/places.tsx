import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { date, money } from "../../format";
import { useKept } from "../../kept";
import { Button, Dialog, Failed } from "../../ui";
import { call, dayAt, renew, say, useMe, useNames } from "./data";
import { Fact, Nothing, Part, Row } from "./parts";
import { ProgramSheet, span } from "./programs";

/** A place in a program that was bought, or one that somebody waits for. The bill is only there for whoever pays it. */
export type Place = {
  id: string; program_id: string; person_id: string; state: "held" | "waiting" | "ended"; name: string; club_id: string; time_zone: string; first_on: string; last_on: string; part_ids: string[];
  in_line: number | null; free: boolean; ended_at: string | null;
  bill: { id: string; total_minor: number; open_minor: number; off_minor: number; currency: string; decided: "waits" | "kept" | "taken_off" | "changed" | null } | null;
};

export const usePlaces = () => useQuery({ queryKey: ["my", "places"], queryFn: () => call<Place[]>("/places") });

/** What an ended place still costs, once the club has said so. */
function after({ bill: b }: Place) {
  if (!b) return undefined;
  const sum = (minor: number) => money(minor, b.currency);
  if (b.decided === "waits") return "The club is deciding what you get back. Nothing more is charged automatically.";
  return b.off_minor > 0 ? `${sum(b.off_minor)} came off the bill.` : `The bill stays: ${sum(b.total_minor)}.`;
}

/** Everything the member and the children have a place in or wait for, and what has ended. */
export function Places() {
  const places = usePlaces(), names = useNames(), all = places.data ?? [];
  const [taking, setTaking] = useState<Place>(), [leaving, setLeaving] = useState<Place>();
  const of = (state: Place["state"]) => all.filter((p) => p.state === state);
  const held = of("held"), waiting = of("waiting"), ended = of("ended"), me = useMe().data?.id, who = (p: Place) => (p.person_id === me ? undefined : names.get(p.person_id));
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Your places</h1><Link className="link" to="/my/programs">All programs</Link></header>
      <Part title="Programs" asked={places} rows={3}>
        {held.length ? <ul>{held.map((p) => <Row key={p.id} title={p.name} text={`For ${who(p) ?? "you"}, ${span(p.first_on, p.last_on)}`} end={p.bill && <Link className="link" to={`/my/bills/${p.bill.id}`} aria-label={`Bill for ${p.name}, ${who(p) ?? "you"}`}>{p.bill.open_minor > 0 ? `${money(p.bill.open_minor, p.bill.currency)} to pay` : "Paid"}</Link>} />)}</ul> : <Nothing>No places yet.</Nothing>}
        {held.length > 0 && <p className="quiet m-note">To give up a place, please see the front desk.</p>}
      </Part>
      {waiting.length > 0 && (
        <Part title="Waitlist">
          <ul>{waiting.map((p) => <Row key={p.id} title={p.name} text={p.free ? `A place is free for ${who(p) ?? "you"}. Take it here.` : `${who(p) ? `${who(p)} is` : "You are"} number ${p.in_line ?? 1} on the waitlist. Nothing is charged while you wait.`}
            end={<span className="m-goes">{p.free && <Button kind="main" onClick={() => setTaking(p)}>See the price</Button>}<Button aria-label={`Leave waitlist for ${p.name}, ${who(p) ?? "you"}`} onClick={() => setLeaving(p)}>Leave waitlist</Button></span>} />)}</ul>
        </Part>
      )}
      {ended.length > 0 && (
        <Part title="Ended">
          <ul>{ended.map((p) => <Row key={p.id} title={p.name} text={<>{who(p) ? `${who(p)}'s` : "Your"} place ended on {date(dayAt(p.ended_at!, p.time_zone))}. {after(p)}</>} end={p.bill && <Link className="link" to={`/my/bills/${p.bill.id}`} aria-label={`Bill for ${p.name}, ${who(p) ?? "you"}`}>Bill</Link>} />)}</ul>
        </Part>
      )}
      {taking && <ProgramSheet id={taking.program_id} name={taking.name} waiting={taking} onClose={() => setTaking(undefined)} />}
      {leaving && <Leave p={leaving} who={who(leaving)} onClose={() => setLeaving(undefined)} />}
    </>
  );
}

function Leave({ p, who, onClose }: { p: Place; who?: string; onClose: () => void }) {
  const client = useQueryClient();
  const leave = useKept((_: void, key) => call(`/places/${p.id}`, undefined, key, "DELETE"), () => { void renew(client); say(`${who ?? "You"} left the waitlist for ${p.name}.`); onClose(); }, () => void renew(client));
  return (
    <Dialog title="Leave waitlist?" onClose={onClose}>
      <dl><Fact name="Program">{p.name}</Fact><Fact name="For">{who ?? "You"}</Fact></dl>
      <p className="m-about">Whoever joins again starts at the end of the line.</p>
      {leave.error && <Failed error={leave.error} />}
      <div className="m-foot"><Button onClick={onClose}>Stay on the waitlist</Button><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>Leave waitlist</Button></div>
    </Dialog>
  );
}
