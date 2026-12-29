import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useDay } from "../../club";
import { date, many, money } from "../../format";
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

type Silent = Schemas["NobodyCharges"];
export const runByQuery = { queryKey: ["run-by"], queryFn: () => ask(api.GET("/v1/run-by")), staleTime: 60_000 };
/** One sentence, wherever it stands. */
export const nobodySaid = (n: Silent) => (n.why === "nobody_said" ? `Nobody has said who charges at ${n.club}` : `Nobody has confirmed that the other system stopped at ${n.club}`);
export const notCharged = (n: Silent) => `Harbor does not charge ${many(n.memberships, "membership")} there, worth ${money(n.monthly_minor, n.currency)} a month.`;
/** And one button, to the move of the club where there is one. */
export function SayWho({ of: n }: { of: Silent }) {
  const move = useQuery(runByQuery).data?.find((r) => r.club_id === n.club_id && r.move_id)?.move_id;
  return <LinkButton small to={move ? `/move/club/${move}` : "/move"}>{n.why === "nobody_said" ? "Say who charges" : "Go to the move"}</LinkButton>;
}

/** A club whose members nobody charges. No payment fails there, so nothing else would say it. */
export function NobodyCharges({ of: n }: { of: Silent }) {
  const day = useDay(n.club_id);
  return <Now problem title={nobodySaid(n)} action={<SayWho of={n} />}><p>{notCharged(n)}{n.why !== "nobody_said" && ` Harbor took over on ${date(day(n.since))}.`}</p></Now>;
}
