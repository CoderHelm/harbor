import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure as signedIn, type Schemas } from "../../api";
import { moment } from "../../format";
import { useMay } from "../../session";
import { Button, Now, toast } from "../../ui";
import { Sure, useCan, useDo, WhoCan } from "./shared";

const needs = ["settings.manage", "billing.write"];

const why: Record<string, string> = {
  older: "The database was restored to an earlier time",
  elsewhere: "The database was restored from a copy",
  restored: "The database was restored to an earlier time",
  files: "Harbor's files are not where it looked for them",
};

export function usePutBack() {
  const enabled = useMay("billing.read");
  return useQuery({ queryKey: ["billing", "put-back"], enabled, queryFn: () => ask(api.GET("/v1/billing/put-back")), refetchInterval: 60_000 }).data?.put_back;
}

const stretch = (of: Schemas["PutBack"]) => (of.knows_until ? `from ${moment(of.knows_until)} until now` : "until now");

/** Above every billing page after a restore, until somebody resumes. */
export function PutBack() {
  const of = usePutBack();
  return of ? <Paused of={of} /> : null;
}

function Paused({ of }: { of: Schemas["PutBack"] }) {
  const can = useCan(null), [sure, setSure] = useState(false);
  const go = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/{id}/go-on", { headers: key, params: { path: { id: of.id } } })), () => { setSure(false); toast("Automatic charges resumed."); });
  return (
    <Now problem title="Automatic charges are paused" action={needs.every(can) && <Button kind="main" onClick={() => setSure(true)}>Resume</Button>}>
      <p>{why[of.why]}, so payments made since may be missing here. Billing runs, retries and payments by members wait. Staff can still take a payment.</p>
      <p>{of.knows_until ? `The newest payment here is from ${moment(of.knows_until)}.` : "There is no payment here."} Compare the payments {stretch(of)} with your payment provider. Harbor has not asked the provider about them.</p>
      {of.looked_in && <p>Harbor looked in <code>{of.looked_in}</code>. That folder has to be kept when the server starts again. If the files are in another one, set <code>HARBOR_FILES</code> to it.</p>}
      <WhoCan to="resume automatic charges" needs={needs} club={null} />
      {sure && (
        <Sure title="Resume automatic charges?" button="Resume" busy={go.isPending} error={go.error} onYes={() => go.mutate()} onClose={() => setSure(false)}>
          <p>Compare the payments {stretch(of)} with your payment provider first. Record the ones that are missing here, or Harbor charges them again.</p>
          <p>Automatic billing and open billing runs then continue at every club.</p>
        </Sure>
      )}
    </Now>
  );
}

/** Where somebody gives money back after a restore. */
export function MaybeBack() {
  return usePutBack() ? <p role="note">The database was restored to an earlier time. This payment may have been refunded since, so check it at the payment provider first.</p> : null;
}
