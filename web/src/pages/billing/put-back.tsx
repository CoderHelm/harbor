import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useLocation } from "react-router";
import api, { ask, sure as signedIn, type Schemas } from "../../api";
import { moment } from "../../format";
import { useMay } from "../../session";
import { Button, LinkButton, Now, Tick, toast } from "../../ui";
import { providers, toLookUp } from "./lost";
import { Sure, useCan, useDo, WhoCan } from "./shared";

const needs = ["settings.manage", "billing.write"];

const why: Record<string, string> = {
  older: "The database was restored to an earlier time",
  elsewhere: "The database was restored from a copy",
  restored: "The database was restored to an earlier time",
};

const useNow = () => {
  const enabled = useMay("billing.read");
  return useQuery({ queryKey: ["billing", "put-back"], enabled, queryFn: () => ask(api.GET("/v1/billing/put-back")), refetchInterval: 60_000 }).data;
};
export const usePutBack = () => useNow()?.put_back;

/** Above every billing page after a restore, until somebody resumes, and while payments from before it wait for an answer. */
export function PutBack() {
  const now = useNow(), here = useLocation().pathname === "/after-restore";
  if (!now) return null;
  if (now.put_back) return <Paused of={now.put_back} waiting={now.unanswered} here={here} />;
  return now.unanswered && !here ? (
    <Now problem title={`${toLookUp(now.unanswered)} to look up after the restore`} action={<LinkButton small to="/after-restore">Look at them</LinkButton>}>
      <p>Harbor charges these payers nothing by itself until somebody says what became of each payment.</p>
    </Now>
  ) : null;
}

function Paused({ of, waiting, here }: { of: Schemas["PutBack"]; waiting: number; here: boolean }) {
  const can = useCan(null), [sure, setSure] = useState(false), [compared, setCompared] = useState(false), [disputes, setDisputes] = useState<string[]>([]);
  const go = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/{id}/go-on", { headers: key, params: { path: { id: of.id } }, body: { compared, disputes } })), () => { setSure(false); toast("Automatic charges resumed."); });
  const gap = of.compare && of.complete_from && of.knows_until ? `${moment(of.knows_until)} to ${moment(of.complete_from)}` : `the time before ${moment(of.complete_from)}`;
  return (
    <Now problem title="Automatic charges are paused" action={needs.every(can) && of.complete && <Button kind="main" onClick={() => setSure(true)}>Resume</Button>}>
      <p>{why[of.why]}, so payments made since may be missing here. Billing runs, retries and payments by members wait. Staff can still take a payment or refund one, after a warning.</p>
      <p>{of.knows_until ? `The newest payment from before the restore is from ${moment(of.knows_until)}.` : "There was no payment in it."} {of.trouble ? `${of.trouble} Nobody can resume until that works. Harbor tries again by itself.` : !of.complete ? "Harbor is finding out which payments and refunds were made since. This can take a few minutes." : gap ? `Harbor's own list does not cover ${gap}. Once you resume, Harbor charges everybody whose payment is not recorded here, also if they have paid. Compare that time with your payment provider first.` : "Harbor has looked up the payments and refunds made since and recorded them."}</p>
      {waiting > 0 && <p>{toLookUp(waiting)} {waiting === 1 ? "has" : "have"} no answer yet. {!here && <Link to="/after-restore" className="link">Look {waiting === 1 ? "it" : "them"} up</Link>}</p>}
      <WhoCan to="resume automatic charges" needs={needs} club={null} />
      {sure && (
        <Sure title="Resume automatic charges?" button="Resume" busy={go.isPending} error={go.error} onYes={() => go.mutate()} onClose={() => setSure(false)}>
          {gap && <p>Harbor will charge everybody whose payment is not recorded here by now, also if they have paid. Its own list does not cover {gap}.</p>}
          {gap && <Tick label="I compared the payments and refunds of that time with the payment provider" checked={compared} onChange={(e) => setCompared(e.target.checked)} />}
          {of.disputes.length > 0 && <fieldset className="choices"><legend>Harbor can't find out about disputes that arrived since the backup here. Compare them at the provider.</legend>{of.disputes.map((d) => <Tick key={d.id} label={`I compared the disputes of ${d.name} at ${providers[d.provider] ?? d.provider}`} checked={disputes.includes(d.id)} onChange={(e) => setDisputes(e.target.checked ? [...disputes, d.id] : disputes.filter((id) => id !== d.id))} />)}</fieldset>}
          {waiting > 0 && <p>{toLookUp(waiting)} {waiting === 1 ? "has" : "have"} no answer yet. Harbor charges {waiting === 1 ? "that payer" : "those payers"} nothing by itself until somebody gives one.</p>}
          <p>Automatic billing and open billing runs continue at every club.</p>
        </Sure>
      )}
    </Now>
  );
}
