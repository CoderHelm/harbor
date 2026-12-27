import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask } from "../api";
import { useClub } from "../club";
import { useMay } from "../session";
import { count } from "../format";
import { LinkButton } from "../ui";
import { Largest, nobodySaid, notCharged, runByQuery, SayWho } from "./billing/nobody";
import "./moving-payments.css";

/** One line for each club whose members Harbor does not charge yet. Without it, a month that looks calm could be one nobody was billed for. */
export function WhoCharges() {
  const { clubs, id } = useClub(), [all, setAll] = useState(false), enabled = useMay("billing.read");
  const nobody = useQuery({ queryKey: ["nobody-charges"], enabled, queryFn: () => ask(api.GET("/v1/billing/nobody-charges")), staleTime: 60_000 });
  const q = useQuery({ ...runByQuery, enabled });
  const at = (club: string) => !id || club === id;
  const silent = (nobody.data ?? []).filter((n) => at(n.club_id));
  const there = !nobody.data ? [] : (q.data ?? []).filter((r) => r.area === "payments" && r.runner === "there" && at(r.club_id) && !silent.some((n) => n.club_id === r.club_id));
  const name = (club: string) => clubs.find((c) => c.id === club)?.name ?? "this club";
  return (
    <div role="status">
      <Largest clubs={silent} size={(n) => n.memberships} each={(n) => (
        <div key={n.club_id} className="who-charges"><p><strong>{nobodySaid(n)}.</strong> {notCharged(n)}</p><SayWho of={n} /></div>
      )} />
      {there.length > 1 && !all ? (
        <div className="who-charges"><p>The other system still charges the members of {count(there.length)} clubs, and Harbor charges none of them.</p><button type="button" className="link" onClick={() => setAll(true)}>Show them</button></div>
      ) : there.map((r) => (
        <div key={r.club_id} className="who-charges"><p>The other system still charges the members of {name(r.club_id)}, and Harbor charges none of them.</p><LinkButton small to={r.move_id ? `/move/club/${r.move_id}` : "/move"}>{r.move_id ? "Go to the move" : "Start the move"}</LinkButton></div>
      ))}
    </div>
  );
}
