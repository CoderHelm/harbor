import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { count, moment, money } from "../../format";
import { useMay } from "../../session";
import { Button, Now } from "../../ui";
import { Sure, useCan, useDo, WhoCan } from "./shared";

const needs = ["settings.manage", "billing.write"];

/** Above every billing page while no payments are taken, because the database was put back to an earlier time. */
export function PutBack() {
  const enabled = useMay("billing.read");
  const q = useQuery({ queryKey: ["billing", "put-back"], enabled, queryFn: () => ask(api.GET("/v1/billing/put-back")), refetchInterval: 60_000 });
  return q.data?.put_back ? <Stopped of={q.data.put_back} /> : null;
}

function Stopped({ of }: { of: Schemas["PutBack"] }) {
  const can = useCan(null), [sure, setSure] = useState(false);
  const go = useDo((_: void, key) => ask(api.POST("/v1/billing/put-back/{id}/go-on", { headers: key, params: { path: { id: of.id } } })), () => setSure(false));
  const open = of.asked.filter((a) => a.state !== "listed" || a.stands === "unknown");
  const before = open.filter((a) => a.was_open), since = open.filter((a) => !a.was_open);
  return (
    <Now problem title="No payments are taken" action={needs.every(can) && <Button kind="main" onClick={() => setSure(true)}>Take payments again</Button>}>
      <p>{of.why === "older" ? "The database was put back to an earlier time, and payments were asked for since." : "The database was put back from a copy, and Harbor cannot tell whether payments were asked for since."} Nobody is charged until somebody has looked at this.</p>
      {of.before_first && <p>This copy is from before Harbor began to keep a list of what it asks for. Payments from before that are not on the list below, so look at the payment provider for everything that was taken since the time of the copy.</p>}
      {!of.all_known && !of.before_first && <p>Harbor cannot list all of them. Look at the payment provider for what was taken since the time of the copy.</p>}
      {since.length > 0 && <><p>Asked for after the time of the copy:</p><Asks of={since} /></>}
      {before.length > 0 && <><p>Asked for before the copy was made, and the copy does not know what became of it:</p><Asks of={before} /></>}
      {open.length > 0 && <p>Look for each of them at the provider, open it here and say what became of it. Harbor sends none of them again, and charges these people nothing else until it is known.</p>}
      <p>{of.knows_until ? `The last thing this copy knows is from ${moment(of.knows_until)}.` : "This copy is from an earlier time."} Harbor cannot know what was done since then: cash or checks that were taken, payments that somebody let go of, and money that was given back by hand. Look at that time, and enter what is missing.</p>
      {of.asked.length > open.length && <p>{count(of.asked.length - open.length)} more have an answer.</p>}
      <WhoCan to="take payments again" needs={needs} club={null} />
      {sure && (
        <Sure title="Take payments again?" button="Take payments again" busy={go.isPending} error={go.error} onYes={() => go.mutate()} onClose={() => setSure(false)}>
          <p>Do this when you have looked at the list and at the payment provider. From then on this is the only copy of the database that takes payments.</p>
        </Sure>
      )}
    </Now>
  );
}

function Asks({ of }: { of: Schemas["PutBackAsk"][] }) {
  return (
    <ul>{of.map((a) => (
      <li key={a.id}>{a.payer ?? "Somebody who is not in this copy"}: {money(a.amount_minor, a.currency)} {a.is_refund ? "given back" : "asked for"} {moment(a.asked_at)}. {a.payment_id ? <Link to={`/payments?open=${a.payment_id}`}>See the payment</Link> : a.state === "waiting" ? "It waits for another payment of the same payer." : "Look for it at the provider."}</li>
    ))}</ul>
  );
}
