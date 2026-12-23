import type { Schemas } from "../../api";
import { count, date, dayOf, money } from "../../format";
import { LinkButton, Now } from "../../ui";

/** A club whose members nobody charges. No payment fails there, so nothing else would say it. */
export const NobodyCharges = ({ of: n }: { of: Schemas["NobodyCharges"] }) => (
  <Now problem title={`Nobody charges ${count(n.memberships)} memberships at ${n.club}`} action={<LinkButton to="/move">Open the move</LinkButton>}>
    <p>They come to {money(n.monthly_minor, n.currency)} a month. {n.why === "nobody_said" ? "They came from another system, and no move to Harbor is planned." : `Harbor took over on ${date(dayOf(n.since))}, and nobody confirmed that the other system stopped.`}</p>
  </Now>
);
