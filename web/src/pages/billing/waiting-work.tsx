import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { useZone } from "../../club";
import { many, soonIn } from "../../format";
import { Button, Now, toast } from "../../ui";
import { useKept } from "../../kept";
import { useCan, useDo, Wrong } from "./shared";
import { WorksAgain } from "./works-again";

type Line = Schemas["WaitingWork"];

const waits = (l: Line) => (l.cause === "refused" ? l.pieces > 0 && `${many(l.pieces, "payer")} waiting to be charged.` : l.cause === "unwritten" ? `${many(l.pieces, "answer")} waiting.` : `${many(l.pieces, "notice")} waiting.`);

/** Why work with a payment provider waits: a line for each reason, however much of it there is. */
export function WaitingWork({ club, work }: { club: string; work: Line[] }) {
  const zone = useZone(club), writes = useCan(club)("billing.write");
  const at = (when: string) => (zone ? soonIn(when, zone) : undefined);
  return <>{work.map((l) => {
    const since = at(l.since), next = l.next_at && Date.parse(l.next_at) > Date.now() && at(l.next_at);
    return (
      <Now key={`${l.provider_account_id}${l.cause}`} problem={!l.next_at && !["signature", "token_signature", "token_key"].includes(l.cause)} title={l.text} action={writes && (l.cause === "refused" ? <TryKey club={club} account={l.provider_account_id} /> : l.next_at && <TryNow club={club} />)}>
        <p>{[waits(l), since && `Since ${since}.`, next && `Harbor will try again ${next}.`].filter(Boolean).join(" ")}</p>
      </Now>
    );
  })}</>;
}

function TryNow({ club }: { club: string }) {
  const go = useDo((_: void, key) => sure(() => api.POST("/v1/clubs/{id}/billing/try-now", { params: { path: { id: club } }, headers: key })), () => toast("Harbor is trying again now."));
  return <><Button busy={go.isPending} onClick={() => go.mutate()}>Try now</Button><Wrong error={go.error} /></>;
}

/** Asks the provider whether it accepts the key, and only then offers the billing runs that can go on. */
export function TryKey({ club, account }: { club: string; account: string }) {
  const [closed, setClosed] = useState("");
  const start = useKept((_: void, key) => ask(api.POST("/v1/billing/provider-accounts/{id}/test", { params: { path: { id: account } }, headers: key })));
  const id = start.data?.id;
  const said = useQuery({ queryKey: ["provider-test", id], enabled: Boolean(id) && !start.data?.answer, queryFn: () => ask(api.GET("/v1/billing/provider-tests/{id}", { params: { path: { id: id! } } })), refetchInterval: (q) => (q.state.data?.answer ? false : 1000) });
  const now = start.data?.answer ? start.data : said.data, waiting = start.isPending || (Boolean(id) && !now?.answer && !said.error);
  return (
    <>
      <Button busy={waiting} onClick={() => start.mutate()}>Try now</Button>
      <span role="status">{!waiting && now?.answer && now.answer !== "works" && (now.note ?? "The provider still doesn't accept the key.")}</span>
      <Wrong error={start.error ?? said.error} />
      {id && now?.answer === "works" && closed !== id && <WorksAgain club={club} onClose={() => setClosed(id)} />}
    </>
  );
}
