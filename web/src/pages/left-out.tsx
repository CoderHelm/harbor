import { useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { Link } from "react-router";
import type { Schemas } from "../api";
import { count, many, money } from "../format";
import { LinkButton, Now, Problem } from "../ui";
import { price } from "./memberships/data";
import { useMoves, viewOf } from "./moving/use";

type Out = Schemas["MoneyOut"];
const nothing: Out = { memberships: 0, prices: [], price_unknown: 0, owed: [], owed_unknown: 0, club_ids: [], club_unknown: false, as_before: 0, balances: 0, balances_sum: [], balances_unknown: 0 };

const and = (parts: string[]) => parts.join(" and ");
const owes = (sums: Schemas["OwedOut"][]) => and(sums.filter((s) => s.owed_minor > 0).map((s) => money(s.owed_minor, s.currency)));
const credit = (sums: Schemas["OwedOut"][]) => and(sums.filter((s) => s.credit_minor > 0).map((s) => money(s.credit_minor, s.currency)));

function prices(out: Out) {
  const known = out.memberships - out.price_unknown;
  if (!known) return out.memberships === 1 ? "No price can be read for it." : "No price can be read for any of them.";
  const sums = and(out.prices.map((p) => (p.cadence ? price(p.amount_minor, p.currency, p.cadence) : `${money(p.amount_minor, p.currency)} on a plan that is not in Harbor`)));
  const unread = out.price_unknown > 0 ? ` For ${count(out.price_unknown)} more no price can be read, so the sum is higher.` : "";
  return `${known === 1 ? "Its price is" : `The prices of ${out.price_unknown ? count(known) : "all"} together are`} ${sums}.${unread}`;
}

function owed(out: Out) {
  const known = out.memberships - out.owed_unknown;
  const sum = owes(out.owed), over = credit(out.owed);
  const said = [
    sum && `Whoever pays for ${out.memberships === 1 ? "it" : "them"} owes ${sum}, and that did come in.`,
    over && `There is credit of ${over}, and that did come in too.`,
    known > 0 && !sum && !over && "The balances that came in show nothing owed by whoever pays.",
    out.owed_unknown > 0 && (known > 0 ? `For ${count(out.owed_unknown)} of them your files do not say who pays or what is owed.` : "Your files do not say what is owed for them."),
  ];
  return said.filter(Boolean).join(" ");
}

/** Balances that no sum on the page has in it. */
function Balances({ out }: { out: Out }) {
  if (!out.balances) return null;
  const sum = owes(out.balances_sum), over = credit(out.balances_sum);
  const said = [
    sum && `${sum} owed`,
    over && `${over} in credit`,
    out.balances_unknown > 0 && `${count(out.balances_unknown)} with an amount that cannot be read`,
  ].filter(Boolean).join(", ");
  return <p><Problem>{many(out.balances, "balance")} did not come in: {said}.</Problem> The club cannot switch until somebody decides about {out.balances === 1 ? "it" : "each"}. <a className="link" href="#balances">Go to {out.balances === 1 ? "it" : "them"}</a></p>;
}

/** What an import did, and the money of what it could not bring. */
export function Outcome({ import: i, refused, missing }: { import: Schemas["Import"]; refused: number; missing: string }) {
  const { agrees, money: compared } = i.reconcile!;
  const out = i.reconcile!.out ?? nothing;
  // One from before the money was worked out says at least that memberships are missing.
  const unknown = !i.reconcile!.out && i.counts.some((c) => c.file === "memberships" && c.refused > 0);
  const moves = useMoves().data?.filter((m) => i.whole && m.source === i.source && m.state === "preparing" && (out.club_unknown || (m.club_id && out.club_ids.includes(m.club_id)))) ?? [];
  // The first load of a club gives its move that club, after the moves were read.
  const client = useQueryClient();
  useEffect(() => { client.invalidateQueries({ queryKey: ["moves"] }); }, [client, i.id]);
  const every = agrees
    ? `Every ${refused ? "other " : ""}row is accounted for${compared.length === 0 ? "" : refused ? ", and its money agrees" : " and all money agrees"}`
    : "Harbor does not agree with your files";
  const wrong = <p>{missing}Load again, and ask for help if it stays.</p>;
  if (out.memberships > 0) {
    const one = out.memberships === 1;
    return (
      <Now problem title={`${many(out.memberships, "membership")} did not come in`}>
        <p>{prices(out)} {owed(out)}</p>
        <p>
          Harbor bills nobody for {one ? "it" : "them"} until somebody decides.{" "}
          {moves.map((m) => <span key={m.id}><Link className="link" to={viewOf(m.id, "switch")}>Decide{moves.length > 1 && ` for ${m.name}`}</Link>{" "}</span>)}
        </p>
        <p>
          Put {one ? "it" : "them"} right in your old system's export and send the files again, or say why nobody pays.{" "}
          <a className="link" href="#rows">See the rows</a>
        </p>
        <Balances out={out} />
        <AsBefore out={out} />
        <p>{agrees ? `${every}.` : <Problem>{every}.</Problem>}</p>
        {!agrees && wrong}
      </Now>
    );
  }
  return (
    <Now problem={!agrees || unknown} title={refused && agrees ? `${many(refused, "row was", "rows were")} refused` : every} action={agrees && <LinkButton to="/members">See your members</LinkButton>}>
      <Balances out={out} />
      <AsBefore out={out} />
      {unknown && <p><Problem>Memberships are among them.</Problem> Load the files again to see their money.</p>}
      {!agrees ? wrong : refused ? <p>{every}. <a className="link" href="#rows">See the rows</a></p> : <p>Nothing was refused.</p>}
    </Now>
  );
}

const AsBefore = ({ out }: { out: Out }) => (out.as_before > 0
  ? <p><Problem>{many(out.as_before, "membership")} came in earlier and not this time.</Problem> Harbor keeps {out.as_before === 1 ? "it" : "them"} as {out.as_before === 1 ? "it was" : "they were"}.</p>
  : null);
