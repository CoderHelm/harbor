import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask } from "../api";
import { count } from "../format";
import { useScope, useShowsRegions } from "../scope";
import { useMay } from "../session";
import { LinkButton } from "../ui";
import { Largest, nobodySaid, notCharged, runByQuery, SayWho } from "./billing/nobody";
import "./moving-payments.css";

const silentQuery = { queryKey: ["nobody-charges"], queryFn: () => ask(api.GET("/v1/billing/nobody-charges")), staleTime: 60_000 };
/** Whether it is known what stands there, so that a page can wait and is not pushed down later. Once it was asked it stays so: the line itself asks again after a failure, and may not take the page away with it. */
export function useWhoCharges(on = true) {
  const enabled = useMay("billing.read") && on, a = useQuery({ ...silentQuery, enabled }), b = useQuery({ ...runByQuery, enabled });
  return !enabled || [a, b].every((q) => q.isFetched || q.failureCount > 0);
}

/** One line for each club whose members Harbor does not charge yet. Without it, a month that looks calm could be one nobody was billed for. */
export function WhoCharges() {
  const scope = useScope(), clubs = scope.all, regional = useShowsRegions(), [all, setAll] = useState(false), enabled = useMay("billing.read");
  const nobody = useQuery({ ...silentQuery, enabled });
  const q = useQuery({ ...runByQuery, enabled });
  const at = (club: string) => scope.kind === "all" || (scope.kind === "region" && !regional) || scope.clubs.some((c) => c.id === club);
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
