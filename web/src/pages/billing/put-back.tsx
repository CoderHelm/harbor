import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useNavigate } from "react-router";
import api, { ask, sure as signedIn, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count, moment, money } from "../../format";
import { useMay } from "../../session";
import { Area, Button, Choose, Dialog, Failed, Field, List, Loading, Now, Page, Problem, toast } from "../../ui";
import { paymentWord, Sure, useCan, useDo, WhoCan, Wrong, wrong } from "./shared";

const needs = ["settings.manage", "billing.write"];

const WHY: Record<string, string> = {
  older: "The database was put back to an earlier time, and payments were asked for since.",
  elsewhere: "The database was put back from a copy, and Harbor cannot tell whether payments were asked for since.",
  restored: "Your organization was put back to an earlier time.",
  closed: "Your organization was closed and is open again. Payments may have come in meanwhile.",
};

/** Above every billing page while no payments are taken, because the database was put back to an earlier time. */
export function PutBack() {
  const enabled = useMay("billing.read");
  const q = useQuery({ queryKey: ["billing", "put-back"], enabled, queryFn: () => ask(api.GET("/v1/billing/put-back")), refetchInterval: 60_000 });
  return q.data?.put_back ? <Stopped of={q.data.put_back} /> : null;
}

function Stopped({ of }: { of: Schemas["PutBack"] }) {
  const can = useCan(null), [sure, setSure] = useState(false);
  const go = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/{id}/go-on", { headers: key, params: { path: { id: of.id } } })), () => setSure(false));
  return (
    <Now problem title="No payments are taken" action={needs.every(can) && <Button kind="main" onClick={() => setSure(true)}>Take payments again</Button>}>
      <p>{WHY[of.why]} Nobody is charged until somebody has looked at this.</p>
      {of.before_first && <p>This copy is from before Harbor began to keep a list of what it asks for. Payments from before that are not on the list, so look at the payment provider for everything that was taken since the time of the copy.</p>}
      {!of.all_known && !of.before_first && <p>Harbor cannot list all of them. Look at the payment provider for what was taken since the time of the copy.</p>}
      {of.open > 0 && <p>{of.open === 1 ? "One payment or refund has" : `${count(of.open)} payments and refunds have`} no answer yet. Harbor sends none of them again, and charges these people nothing else until somebody has said what became of each. <Link className="link" to="/billing/put-back">See the list</Link></p>}
      <p>{of.knows_until ? `The last thing this copy knows is from ${moment(of.knows_until)}.` : "This copy is from an earlier time."} Harbor cannot know of cash or checks taken since, payments that somebody let go of, or money given back by hand. Enter what is missing.</p>
      <WhoCan to="take payments again" needs={needs} club={null} />
      {sure && (
        <Sure title="Take payments again?" button="Take payments again" busy={go.isPending} error={go.error} onYes={() => go.mutate()} onClose={() => setSure(false)}>
          {of.open > 0 && <p>{count(of.open)} on the list have no answer yet. These payers are charged nothing until somebody has said what became of each.</p>}
          <p>Do this when you have looked at the list and at the payment provider. From then on this is the only copy of the database that takes payments.</p>
        </Sure>
      )}
    </Now>
  );
}

type Asked = Schemas["PutBackAsk"];
const forAPerson = (a: Asked) => a.state === "by_hand" && !a.outcome;

/** What was asked for before the database was put back and has no end yet. It stays here after payments are taken again. */
export function AskedBefore() {
  const { id: club } = useClub(), go = useNavigate();
  const [at, setAt] = useState<Asked>();
  const q = useInfiniteQuery({
    queryKey: ["billing", "put-back", "asks", club], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/billing/put-back/asks", { params: { query: { club_id: club || undefined, after: pageParam, limit: 100 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const rows = q.data?.pages.flatMap((p) => p.asks) ?? [], total = q.data?.pages[0]?.total ?? 0;
  return (
    <Page title="From before the database was put back" about={q.data && `${count(total)} without an answer`}>
      <p className="says">Harbor sends none of these again. Look for each at the payment provider, and say here what became of it.</p>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? <p className="quiet">Nothing is left to look up.</p> : (
        <List label="Asked for before" first="Payer" rows={rows} id={(a) => a.id} name={(a) => a.payer ?? "Not in this database"} sub={(a) => `${money(a.amount_minor, a.currency)} ${a.is_refund ? "given back" : "asked for"} ${moment(a.asked_at)}${a.was_open ? ", before the copy was made" : ""}`} open={(a) => (a.payment_id ? go(`/payments?open=${a.payment_id}`) : forAPerson(a) && setAt(a))} more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined} columns={[
          { name: "Status", phone: true, wraps: true, cell: (a) => (forAPerson(a) ? <Problem>Look it up</Problem> : a.state === "waiting" ? "Waits for another payment of the same payer" : paymentWord[a.stands ?? ""] ?? a.stands) },
        ]} />
      )}
      {at && <LookedUp of={at} onClose={() => setAt(undefined)} />}
    </Page>
  );
}

/** Says what the provider shows for one whose payer or payment is not in this database. */
function LookedUp({ of, onClose }: { of: Asked; onClose: () => void }) {
  const can = useCan(null), [there, setThere] = useState(""), [number, setNumber] = useState(""), [reason, setReason] = useState("");
  const say = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/asks/{id}/looked-up", { headers: key, params: { path: { id: of.id } }, body: { there: there === "yes", provider_ref: there === "yes" ? number.trim() : null, reason } })), () => { toast("Saved."); onClose(); });
  const ready = there === "no" || (there === "yes" && number.trim());
  return (
    <Dialog title={of.is_refund ? "What became of this refund?" : "What became of this payment?"} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (ready && !say.isPending) say.mutate(); }}>
        <p>{money(of.amount_minor, of.currency)}, {moment(of.asked_at)}. Look for {of.id} in the provider's own list.</p>
        <Choose label="At the provider" value={there} onChange={(e) => setThere(e.target.value)}><option value="">Choose</option><option value="yes">It is there</option><option value="no">It is not there</option></Choose>
        {there === "yes" && <Field label="The provider's number for it" value={number} onChange={(e) => setNumber(e.target.value)} error={wrong(say.error, "provider_ref")} hint={of.is_refund ? undefined : "This does not count for anybody in Harbor. Enter the payer first if they are missing, or give the money back at the provider."} />}
        <Area label="What you found, and what you did about it" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(say.error, "reason")} />
        <Wrong error={say.error} fields={["provider_ref", "reason"]} />
        <WhoCan to="say what became of it" needs={["billing.refund"]} club={null} />
        <footer><Button onClick={onClose}>Cancel</Button>{can("billing.refund") && <Button type="submit" kind="blue" busy={say.isPending} disabled={!ready}>Save</Button>}</footer>
      </form>
    </Dialog>
  );
}
