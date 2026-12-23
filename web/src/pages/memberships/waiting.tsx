import { Link } from "react-router";
import { date, money } from "../../format";
import type { Schemas } from "../../api";
import { Facts, Section } from "../../ui";
import { price } from "./data";

/** Memberships somebody bought online and has not paid yet. They have not begun. */
export function Waiting({ of, person }: { of: Schemas["WaitingMembership"][]; person: string }) {
  return of.map((w) => (
    <Section key={w.id} title="Membership bought online">
      <Facts rows={[
        ["Plan", `${w.plan}, ${price(w.price_minor, w.currency, w.billing_cadence)}`],
        ["Status", <>Waiting for the first payment<small>{money(w.due_minor, w.currency)}{w.opened ? ". The page to pay is open" : ". The page to pay was not opened yet"}</small></>],
        ["Starts", <>{date(w.starts_on)}<small>Or on the day the payment arrives, when that is later. Without a payment nothing begins and nobody owes anything.</small></>],
        ["Covers", w.covers.join(", ")],
        ["Paid by", w.payer_id !== person && <Link className="link" to={`/members/${w.payer_id}`}>{w.payer_name}</Link>],
        ["Club", w.club],
      ]} />
    </Section>
  ));
}
