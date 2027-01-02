import { useState } from "react";
import { Button, Dialog, Empty, Failed, Loading } from "../../ui";
import { useCan } from "../billing/shared";
import { ByTheRules } from "../memberships/ask";
import { ChangePlan, End, FreeDays } from "../memberships/changes";
import { covered, type Held, price, useHeld } from "../memberships/data";

const changes = { plan: ["Change the plan", ChangePlan], end: ["End the membership", End], free: ["Add free days", FreeDays] } as const;
export type What = keyof typeof changes;

/** The forms of the member's page, over the desk. Whoever has several memberships says which one is meant. */
export function ChangeNow({ what, person, club, onClose, onDone }: { what: What; person: { id: string; first_name: string }; club: string; onClose: () => void; onDone: () => void }) {
  const held = useHeld(person.id), can = useCan(club);
  const [picked, setPicked] = useState<Held>();
  const [title, Form] = changes[what];
  const theirs = held.data?.filter((m) => m.state !== "ended" && !m.void && m.club_id === club && (m.payer_id === person.id || covered(m).some((p) => p.person_id === person.id))) ?? [];
  const m = picked ?? (theirs.length === 1 ? theirs[0] : undefined);
  if (m && can("memberships.write")) return <ByTheRules onDone={onDone}><Form held={m} onClose={onClose} /></ByTheRules>;
  return (
    <Dialog title={`${title} for ${person.first_name}`} onClose={onClose}>
      {held.error ? <Failed error={held.error} again={() => held.refetch()} /> : !held.data ? <Loading rows={3} />
        : !theirs.length ? <Empty title="No membership at this club">To change a membership at another club, open the member's page.</Empty>
          : <ul className="lines">{theirs.map((x) => <li key={x.id}><span><strong>{x.plan}</strong><small>{price(x.price_minor, x.currency, x.cadence)}, for {covered(x).map((p) => p.name).join(", ")}</small></span><Button small aria-label={`Choose ${x.plan}`} onClick={() => setPicked(x)}>Choose</Button></li>)}</ul>}
    </Dialog>
  );
}
