import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask } from "../api";
import { useClub } from "../club";
import { many, money } from "../format";
import { useMay } from "../session";
import { Largest } from "./billing/nobody";
import "./moving-payments.css";

const silentQuery = { queryKey: ["nobody-charges"], queryFn: () => ask(api.GET("/v1/billing/nobody-charges")), staleTime: 60_000 };
const byQuery = { queryKey: ["run-by"], queryFn: () => ask(api.GET("/v1/run-by")), staleTime: 60_000 };
/** Whether it is known what stands there, so that a page can wait and is not pushed down later. Once it was asked it stays so: the line itself asks again after a failure, and may not take the page away with it. */
export function useWhoCharges(on = true) {
  const enabled = useMay("billing.read") && on, a = useQuery({ ...silentQuery, enabled }), b = useQuery({ ...byQuery, enabled });
  return !enabled || [a, b].every((q) => q.isFetched || q.failureCount > 0);
}

/** One line for each club whose members Harbor does not charge yet. Without it, a month that looks calm could be one nobody was billed for. */
export function WhoCharges() {
  const { clubs, id } = useClub(), enabled = useMay("billing.read");
  const nobody = useQuery({ ...silentQuery, enabled });
  const q = useQuery({ ...byQuery, enabled });
  const at = (club: string) => !id || club === id;
  const silent = (nobody.data ?? []).filter((n) => at(n.club_id));
  const there = !nobody.data ? [] : (q.data ?? []).filter((r) => r.area === "payments" && r.runner === "there" && at(r.club_id) && !silent.some((n) => n.club_id === r.club_id));
  const name = (club: string) => clubs.find((c) => c.id === club)?.name ?? "this club";
  const move = (club: string) => (q.data ?? []).find((r) => r.club_id === club && r.move_id)?.move_id;
  return (
    <div role="status">
      <Largest clubs={silent} size={(n) => n.memberships} each={(n) => (
        <p key={n.club_id} className="who-charges">
          <strong>{n.why === "nobody_said" ? `Nobody has said who charges at ${n.club}.` : `Nobody has confirmed that the other system stopped at ${n.club}.`}</strong>{" "}
          Harbor does not charge {many(n.memberships, "membership")} there, worth {money(n.monthly_minor, n.currency)} a month.{" "}
          <Link to={move(n.club_id) ? `/move/club/${move(n.club_id)}` : "/move"}>{move(n.club_id) ? "Go to the move" : "Say who charges"}</Link>
        </p>
      )} />
      <Largest clubs={there} each={(r) => (
        <p key={r.club_id} className="who-charges">
          The other system still charges the members of {name(r.club_id)}, and Harbor charges none of them.{" "}
          <Link to={r.move_id ? `/move/club/${r.move_id}` : "/move"}>{r.move_id ? "Go to the move" : "Start the move"}</Link>
        </p>
      )} />
    </div>
  );
}
