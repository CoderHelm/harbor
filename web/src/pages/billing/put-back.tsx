import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useNavigate } from "react-router";
import api, { ask, sure as signedIn, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count, moment, money } from "../../format";
import { useMay } from "../../session";
import { Area, Button, Choose, Dialog, Failed, Field, List, Loading, Now, Page, Problem, toast } from "../../ui";
import { Copy } from "../settings/parts";
import { paymentWord, Sure, useCan, useDo, WhoCan, Wrong, wrong } from "./shared";

const needs = ["settings.manage", "billing.write"];

const WHY: Record<string, string> = {
  older: "The database was restored to an earlier time",
  elsewhere: "The database was restored from a copy",
  restored: "Your organization was restored to an earlier time",
  closed: "Your organization was closed and is open again",
};

function usePaused() {
  const enabled = useMay("billing.read");
  return useQuery({ queryKey: ["billing", "put-back"], enabled, queryFn: () => ask(api.GET("/v1/billing/put-back")), refetchInterval: 60_000 }).data?.put_back;
}

/** Above every billing page while payments are paused, because the database was restored to an earlier time. */
export function PutBack() {
  const of = usePaused();
  return of ? <Paused of={of} /> : null;
}

function Paused({ of }: { of: Schemas["PutBack"] }) {
  const can = useCan(null), [sure, setSure] = useState(false);
  const go = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/{id}/go-on", { headers: key, params: { path: { id: of.id } } })), () => { setSure(false); toast("Payments are resumed."); });
  return (
    <Now problem title="Payments are paused" action={needs.every(can) && <Button kind="main" onClick={() => setSure(true)}>Resume payments</Button>}>
      <p>{WHY[of.why]}, so Harbor charges nobody and refunds nothing for now.</p>
      <p>{of.open > 0 ? `Check ${of.open === 1 ? "one payment or refund" : `${count(of.open)} payments and refunds`} at the payment provider and enter the results.` : "Check at the payment provider what was taken since."} <Link className="link" to="/billing/put-back">Payments to check</Link></p>
      <WhoCan to="resume payments" needs={needs} club={null} />
      {sure && (
        <Sure title="Resume payments?" button="Resume payments" busy={go.isPending} error={go.error} onYes={() => go.mutate()} onClose={() => setSure(false)}>
          {of.open > 0 && <p>{count(of.open)} on the list {of.open === 1 ? "has" : "have"} no answer yet. Nothing else is charged to these payers until the result is entered.</p>}
          <p>Harbor charges again from now on, and no other copy of the database does. Check the list and the payment provider first.</p>
        </Sure>
      )}
    </Now>
  );
}

/** What no list can hold. */
function Missing({ of }: { of: Schemas["PutBack"] }) {
  return (
    <p className="says">
      {of.before_first ? "This copy is from before Harbor kept such a list, so earlier payments are not on it. Look at the provider for everything since the time of the copy. " : !of.all_known && "Harbor cannot list all of them. Look at the provider for everything since the time of the copy. "}
      {of.knows_until ? `This copy ends on ${moment(of.knows_until)}.` : "This copy is from an earlier time."} Enter by hand what was done since: cash and checks, refunds made by hand, and payments somebody stopped waiting for.
    </p>
  );
}

type Asked = Schemas["PutBackAsk"];
const forAPerson = (a: Asked) => a.state === "by_hand" && !a.outcome;

/** What was asked for before the restore and has no end yet. It stays here after payments are resumed. */
export function AskedBefore() {
  const { id: club } = useClub(), go = useNavigate(), paused = usePaused();
  const [at, setAt] = useState<Asked>();
  const q = useInfiniteQuery({
    queryKey: ["billing", "put-back", "asks", club], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/billing/put-back/asks", { params: { query: { club_id: club || undefined, after: pageParam, limit: 100 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const rows = q.data?.pages.flatMap((p) => p.asks) ?? [], total = q.data?.pages[0]?.total ?? 0;
  return (
    <Page title="Payments to check after the restore" about={q.data && `${count(total)} without an answer`}>
      <p className="says">Harbor sends none of these again and charges these payers nothing else for now. Check each at the payment provider and enter the result.</p>
      {paused && <Missing of={paused} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? <p className="quiet">Nothing is left to check.</p> : (
        <List label="Payments to check" first="Payer" rows={rows} id={(a) => a.id} name={(a) => a.payer ?? "Not in this copy"} sub={(a) => `${money(a.amount_minor, a.currency)} ${a.is_refund ? "refund asked for" : "asked for"} ${moment(a.asked_at)}${a.was_open ? ", before the copy was made" : ""}`} open={(a) => (a.payment_id ? go(`/payments?open=${a.payment_id}`) : forAPerson(a) && setAt(a))} more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined} columns={[
          { name: "Status", phone: true, wraps: true, cell: (a) => (forAPerson(a) ? <Problem>To check</Problem> : a.state === "waiting" ? "Waits for another payment of the same payer" : paymentWord[a.stands ?? ""] ?? a.stands) },
        ]} />
      )}
      {at && <LookedUp of={at} onClose={() => setAt(undefined)} />}
    </Page>
  );
}

/** Says what the provider shows for one whose payer or payment is not in this copy. */
function LookedUp({ of, onClose }: { of: Asked; onClose: () => void }) {
  const can = useCan(null), [there, setThere] = useState(""), [number, setNumber] = useState(""), [reason, setReason] = useState("");
  const say = useDo((_: void, key) => signedIn(() => api.POST("/v1/billing/put-back/asks/{id}/looked-up", { headers: key, params: { path: { id: of.id } }, body: { there: there === "yes", provider_ref: there === "yes" ? number.trim() : null, reason } })), () => { toast("Result saved."); onClose(); });
  const ready = there === "no" || (there === "yes" && number.trim());
  return (
    <Dialog title={of.is_refund ? "Refund result" : "Payment result"} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (ready && !say.isPending) say.mutate(); }}>
        <p>{money(of.amount_minor, of.currency)}, {moment(of.asked_at)}. Look for this reference in the provider's own list.</p>
        <Copy label="Reference" text={of.id} />
        <Choose label="At the provider" value={there} onChange={(e) => setThere(e.target.value)}><option value="">Choose</option><option value="yes">It is there</option><option value="no">It is not there</option></Choose>
        {there === "yes" && <Field label="The provider's number for it" value={number} onChange={(e) => setNumber(e.target.value)} error={wrong(say.error, "provider_ref")} hint={of.is_refund ? undefined : "This does not count for anybody in Harbor. Enter the payer first if they are missing, or give the money back at the provider."} />}
        <Area label="What you found, and what you did about it" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(say.error, "reason")} />
        <Wrong error={say.error} fields={["provider_ref", "reason"]} />
        <WhoCan to="enter the result" needs={["billing.refund"]} club={null} />
        <footer><Button onClick={onClose}>Cancel</Button>{can("billing.refund") && <Button type="submit" kind="blue" busy={say.isPending} disabled={!ready}>Save</Button>}</footer>
      </form>
    </Dialog>
  );
}
