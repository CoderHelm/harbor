import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask } from "../api";
import { useClub } from "../club";
import "./moving-payments.css";

/** One line for each club whose members Harbor does not charge yet. Without it, a month that looks calm could be one nobody was billed for. */
export function WhoCharges() {
  const { clubs, id } = useClub();
  const q = useQuery({ queryKey: ["run-by"], queryFn: () => ask(api.GET("/v1/run-by")), staleTime: 60_000 });
  const open = (q.data ?? []).filter((r) => r.area === "payments" && (r.runner === "there" || r.waits_to_charge) && (!id || r.club_id === id));
  const name = (club: string) => clubs.find((c) => c.id === club)?.name ?? "This club";
  return (
    <div role="status">
      {open.map((r) => (
        <p key={r.club_id} className="who-charges">
          {r.runner === "there" ? `The other system still charges the members of ${name(r.club_id)}, and Harbor charges none of them.` : `Harbor charges nobody at ${name(r.club_id)} until somebody confirms that the other system has stopped.`}{" "}
          <Link to={r.move_id ? `/move/club/${r.move_id}` : "/move"}>{r.move_id ? "Go to the move" : "Start the move"}</Link>
        </p>
      ))}
    </div>
  );
}
