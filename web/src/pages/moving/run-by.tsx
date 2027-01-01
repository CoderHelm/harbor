import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../../api";
import { useClock } from "../../club";
import { ago } from "../../format";
import { Now } from "../../ui";

/** Says that a member is still run by the club's current system, how old this is, and where to change it. */
export function RunBy({ person, club }: { person: string; club: string | null | undefined }) {
  const at = useClock();
  const q = useQuery({ queryKey: ["run-by", person], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/run-by", { params: { query: { club_id: club!, person_id: person } } })) });
  const of = (area: string) => q.data?.find((r) => r.area === area && !r.activity_id);
  const people = of("people"), pays = of("payments");
  if (people?.runner === "there") {
    return (
      <Now title="Run by your current system" problem={people.late}>
        <p>{people.data_from ? `Kept up to date from there, last at ${at.moment(people.data_from, club ?? undefined)}, ${ago(people.data_from)}.` : "Nothing came from there yet."} Make changes there, and they arrive here with the next update.</p>
        {people.late && <p>The next update is overdue, so this may be old.</p>}
      </Now>
    );
  }
  if (pays?.waits_to_charge) return <Now title="Harbor does not charge this member yet"><p>Somebody has to confirm under Move data that the old system stopped billing here.</p></Now>;
  return null;
}
