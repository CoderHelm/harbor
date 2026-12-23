import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask, once, type Schemas } from "../../api";
import { local } from "../../format";
import { useMay } from "../../session";
import { Button, Section, toast } from "../../ui";

type Difference = Schemas["ContentDifference"];
const places: Record<string, [name: string, address: string]> = { debt_policy: ["Billing setup", "/billing-setup/debts"], booking_policy: ["Schedule setup", "/schedule-setup"], account_map: ["Billing setup", "/billing-setup/accounts"] };

/** Published once, and not what Harbor does. Told until somebody has seen it. */
export function Differences() {
  const may = useMay("content.publish");
  const q = useQuery({ queryKey: ["content", "differences"], queryFn: () => ask(api.GET("/v1/content/differences")), enabled: may, retry: false });
  return <>{q.data?.map((d) => <One key={d.version_id} it={d} />)}</>;
}

function One({ it }: { it: Difference }) {
  const client = useQueryClient();
  const [place, to] = places[it.kind] ?? ["Setup", "/setup"];
  const seen = useMutation({
    mutationFn: () => ask(api.POST("/v1/content/differences/{version_id}/seen", { params: { path: { version_id: it.version_id } }, headers: once() })),
    onSuccess: () => void client.invalidateQueries({ queryKey: ["content", "differences"] }),
    onError: (e) => toast(e.message),
  });
  return (
    <Section title={`${it.title} is set in ${place}`} aside={<Button small busy={seen.isPending} onClick={() => seen.mutate()}>I have seen this</Button>}>
      <p>What was published here is not what Harbor does. Nothing was changed. <a className="link" href={to}>Open {place}</a></p>
      <dl className="was-now">
        {it.lines.map((l) => (
          <div key={l.places.join() + l.published}>
            <dt>{l.places.length > 3 ? `${l.places.slice(0, 2).join(", ")} and ${l.places.length - 2} more` : l.places.join(", ")}</dt>
            <dd>Published: {local(l.published)}<br />Harbor does: {local(l.applied)}</dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}
