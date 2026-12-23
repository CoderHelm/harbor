import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask } from "../api";
import { useClub } from "../club";
import { many, money } from "../format";
import { useMay } from "../session";
import "./moving-payments.css";

/** One line for each club whose members Harbor does not charge yet. Without it, a month that looks calm could be one nobody was billed for. */
export function WhoCharges({ alarms = false }: { /** Only clubs nobody charges, and not the ones another system still charges. */ alarms?: boolean }) {
  const { clubs, id } = useClub(), enabled = useMay("billing.read", "people.read");
  const nobody = useQuery({ queryKey: ["nobody-charges"], enabled, queryFn: () => ask(api.GET("/v1/billing/nobody-charges")), staleTime: 60_000 });
  const q = useQuery({ queryKey: ["run-by"], enabled, queryFn: () => ask(api.GET("/v1/run-by")), staleTime: 60_000 });
  const at = (club: string) => !id || club === id;
  const silent = (nobody.data ?? []).filter((n) => at(n.club_id));
  const there = alarms || !nobody.data ? [] : (q.data ?? []).filter((r) => r.area === "payments" && r.runner === "there" && at(r.club_id) && !silent.some((n) => n.club_id === r.club_id));
  const name = (club: string) => clubs.find((c) => c.id === club)?.name ?? "this club";
  const move = (club: string) => (q.data ?? []).find((r) => r.club_id === club && r.move_id)?.move_id;
  return (
    <div role="status">
      {silent.map((n) => (
        <p key={n.club_id} className="who-charges">
          <strong>{n.why === "nobody_said" ? `Nobody has said who charges at ${n.club}.` : `Nobody has confirmed that the other system stopped at ${n.club}.`}</strong>{" "}
          Harbor does not charge {many(n.memberships, "membership")} there, worth {money(n.monthly_minor, n.currency)} a month.{" "}
          <Link to={move(n.club_id) ? `/move/club/${move(n.club_id)}` : "/move"}>{move(n.club_id) ? "Go to the move" : "Say who charges"}</Link>
        </p>
      ))}
      {there.map((r) => (
        <p key={r.club_id} className="who-charges">
          The other system still charges the members of {name(r.club_id)}, and Harbor charges none of them.{" "}
          <Link to={r.move_id ? `/move/club/${r.move_id}` : "/move"}>{r.move_id ? "Go to the move" : "Start the move"}</Link>
        </p>
      ))}
    </div>
  );
}
