import { type ReactNode, useState } from "react";
import type { Schemas } from "../../api";
import { count, date, dayOf, many, money } from "../../format";
import { LinkButton, Now } from "../../ui";

/** What stands in place of an amount at a club that Harbor does not bill. */
export const billsElsewhere: Partial<Record<string, string>> = { other_system: "Billed in your other system", nobody_said: "Nobody has said who bills" };
/** Said with the amounts of a club where Harbor bills only some. */
export const billsSome = { says: "Some members", more: "Harbor bills some members of this club. The rest are billed in your other system." };

/** The largest by name and the others one press away, since an organization can have hundreds of clubs. */
export function Largest<T>({ clubs, size, most = 3, each }: { clubs: T[]; size?: (club: T) => number; most?: number; each: (club: T) => ReactNode }) {
  const [all, setAll] = useState(false);
  const sorted = size ? [...clubs].sort((a, b) => size(b) - size(a)) : clubs, rest = sorted.slice(most), theirs = size ? rest.reduce((n, c) => n + size(c), 0) : 0;
  if (all || rest.length < 2) return <>{sorted.map(each)}</>;
  return <>{sorted.slice(0, most).map(each)}<p className="who-charges">The same at {many(rest.length, "more club")}{theirs > 0 && `, with ${many(theirs, "membership")}`}. <button type="button" className="link" onClick={() => setAll(true)}>Show them</button></p></>;
}

/** A club whose members nobody charges. No payment fails there, so nothing else would say it. */
export const NobodyCharges = ({ of: n }: { of: Schemas["NobodyCharges"] }) => (
  <Now problem title={`Nobody charges ${count(n.memberships)} memberships at ${n.club}`} action={<LinkButton to="/move">Open the move</LinkButton>}>
    <p>They come to {money(n.monthly_minor, n.currency)} a month. {n.why === "nobody_said" ? "They came from another system, and no move to Harbor is planned." : `Harbor took over on ${date(dayOf(n.since))}, and nobody confirmed that the other system stopped.`}</p>
  </Now>
);
