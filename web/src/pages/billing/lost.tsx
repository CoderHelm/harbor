import { useInfiniteQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, moment, money } from "../../format";
import { Area, Button, type Col, Dialog, Empty, Failed, Field, Loading, Page, Problem, Rows, Tick, toast } from "../../ui";
import { useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Lost = Schemas["LostPayment"];
export const providers: Record<string, string> = { stripe: "Stripe", adyen: "Adyen", demo: "Demo" };
const where = (p: Lost) => (p.provider ? providers[p.provider] ?? p.provider : "the payment provider");
const who = (p: Lost) => p.name ?? "Not in this copy";
const kind = (p: Lost) => (p.refund_of ? "Refund" : "Payment");
const columns: Col<Lost>[] = [
  { key: "asked", name: "Asked for", width: 190, sort: "asked", cell: (p) => moment(p.asked_at), phone: "below" },
  { key: "what", name: "What is known", width: 220, spare: 1, cell: (p) => (p.state === "paid" ? <Problem>Paid, and not recorded</Problem> : p.state === "given_back" ? <Problem>Refunded, and not recorded</Problem> : "Not known") },
  { key: "kind", name: "Kind", width: 100, sort: "kind", cell: (p) => kind(p) },
  { key: "provider", name: "Provider", width: 110, sort: "provider", cell: (p) => (p.provider ? where(p) : null) },
  { key: "reference", name: "Reference", width: 320, spare: 1, cell: (p) => p.id },
  { key: "amount", name: "Amount", width: 120, right: true, sort: "amount", cell: (p) => money(p.amount_minor, p.currency), phone: "right" },
];
const by = { name: who, kind, asked: (p: Lost) => p.asked_at, provider: (p: Lost) => p.provider, amount: (p: Lost) => p.amount_minor };
const words = (p: Lost) => `${who(p)} ${p.id} ${p.provider_ref ?? ""}`;

/** Payments and refunds from before a restore, until somebody says what became of each. */
export function LostPayments() {
  const [params, setParams] = useSearchParams(), open = params.get("open");
  const q = useInfiniteQuery({
    queryKey: ["billing", "put-back", "payments"], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/billing/put-back/payments", { params: { query: { after: pageParam } } })), getNextPageParam: (last) => last.next ?? undefined,
  });
  const all = useMemo(() => q.data?.pages.flatMap((p) => p.payments) ?? [], [q.data]), row = all.find((p) => p.id === open);
  const close = () => setParams((p) => { p.delete("open"); return p; }, { replace: true });
  return (
    <Page title="Payments to look up">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !all.length ? <Empty title="Nothing to look up">After a restore, payments and refunds that Harbor can't find out about are listed here.</Empty> : (
        <>
          <p className="quiet unbilled-sum">These payments and refunds were made after the backup, or may have been. It charges these payers nothing by itself until somebody says what became of each. Payments by cash, check or wire that were recorded after the backup are not listed.</p>
          <Rows<Lost> name="lost-payments" label="Payments to look up" rows={all} first={{ name: "Payer", width: 220, sort: "name", cell: who }} columns={columns} by={by} sort="asked" to={(p) => `/after-restore?open=${p.id}`} hint="Payer or reference" words={words} />
          {q.hasNextPage && <p className="part"><Button busy={q.isFetchingNextPage} onClick={() => q.fetchNextPage()}>Show more</Button></p>}
          <WhoCan to="say what became of a payment" needs={["billing.write"]} club={null} />
        </>
      )}
      {row && (row.refund_of ? <SaidBack key={row.id} of={row} onClose={close} /> : <Said key={row.id} of={row} onClose={close} />)}
    </Page>
  );
}

function Said({ of: p, onClose }: { of: Lost; onClose: () => void }) {
  const may = useCan(p.club_id)("billing.write"), [answer, setAnswer] = useState(""), [ref, setRef] = useState(p.provider_ref ?? ""), [looked, setLooked] = useState(false), [reason, setReason] = useState("");
  const say = useDo((_: void, key) => sure(() => api.POST("/v1/billing/put-back/payments/{id}", { params: { path: { id: p.id } }, headers: key, body: { answer, provider_ref: answer === "paid" ? ref : null, looked_up: looked, owes_less: null, reason } })), () => { toast("Your answer is saved."); onClose(); });
  const choices = [p.payer && ["paid", "It was paid"], p.state !== "paid" && ["not_taken", "It was not taken"], ["settled", "It was sorted out another way"]].filter((c): c is string[] => Boolean(c));
  const ready = answer && reason.trim() && (answer !== "paid" || ref.trim()) && (answer !== "not_taken" || !p.look_up || looked);
  return (
    <Dialog title={`${money(p.amount_minor, p.currency)} from ${p.name ?? "somebody not in this copy"}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!say.isPending && ready) say.mutate(); }}>
        <p>Asked for on {moment(p.asked_at)}. {p.person_id && <Link to={`/members/${p.person_id}/payments`} className="link">See the payer</Link>}</p>
        <p>{p.look_up ? `Harbor can't ask ${where(p)} about this payment. Look it up there by its reference:` : "The reference at the provider:"} <b className="whole">{p.id}</b></p>
        {p.state === "paid" && <p><Problem>{where(p)} says that this was paid.</Problem></p>}
        {!p.payer && <p>The payer is not in the restored database, so Harbor can't record the payment.</p>}
        {may ? (
          <>
            <fieldset className="choices"><legend>What became of it?</legend>{choices.map(([k, name]) => <label key={k} className="tick"><input type="radio" name="answer" value={k} checked={answer === k} onChange={() => setAnswer(k!)} />{name}</label>)}</fieldset>
            {answer === "paid" && <Field label="The payment's number at the provider" value={ref} onChange={(e) => setRef(e.target.value)} error={wrong(say.error, "provider_ref")} />}
            {answer === "not_taken" && p.look_up && <Tick label={`I looked it up at ${where(p)} by its reference`} checked={looked} onChange={(e) => setLooked(e.target.checked)} />}
            {answer === "not_taken" && <p className="quiet">Harbor can charge this payer again after this.</p>}
            <Area label="How you know" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(say.error, "reason")} />
            <Wrong error={say.error} fields={["reason", "provider_ref"]} />
            <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!ready}>Save</Button></footer>
          </>
        ) : <footer><Button onClick={onClose}>Close</Button></footer>}
      </form>
    </Dialog>
  );
}

/** The same for a refund. */
function SaidBack({ of: p, onClose }: { of: Lost; onClose: () => void }) {
  const may = useCan(p.club_id)("billing.write"), [answer, setAnswer] = useState(""), [ref, setRef] = useState(""), [less, setLess] = useState(""), [looked, setLooked] = useState(false), [reason, setReason] = useState("");
  const said = p.state === "given_back";
  const say = useDo((_: void, key) => sure(() => api.POST("/v1/billing/put-back/payments/{id}", { params: { path: { id: p.id } }, headers: key, body: { answer, provider_ref: answer === "given_back" && !said ? ref : null, looked_up: looked, owes_less: p.ask_bill && less ? less === "yes" : null, reason } })), () => { toast("Your answer is saved."); onClose(); });
  const choices = [["given_back", "It was refunded"], !said && ["not_given", "It was not refunded"], ["settled", "It was sorted out another way"]].filter((c): c is string[] => Boolean(c));
  const ready = answer && reason.trim() && (answer !== "given_back" || ((said || ref.trim()) && (!p.ask_bill || less))) && (answer !== "not_given" || !p.look_up || looked);
  return (
    <Dialog title={`Refund of ${money(p.amount_minor, p.currency)} to ${p.name ?? "somebody not in this copy"}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!say.isPending && ready) say.mutate(); }}>
        <p>{said ? "Made" : "Asked for"} on {moment(p.asked_at)}. {p.person_id && <Link to={`/members/${p.person_id}/payments`} className="link">See the payer</Link>}</p>
        {said ? <p><Problem>{where(p)} says that this was refunded.</Problem> Its number there is <b className="whole">{p.provider_ref}</b></p> : <p>{p.look_up ? `Harbor can't ask ${where(p)} about this refund. Look it up there by its reference:` : "The reference at the provider:"} <b className="whole">{p.id}</b></p>}
        {may ? (
          <>
            <fieldset className="choices"><legend>What became of it?</legend>{choices.map(([k, name]) => <label key={k} className="tick"><input type="radio" name="answer" value={k} checked={answer === k} onChange={() => setAnswer(k!)} />{name}</label>)}</fieldset>
            {answer === "given_back" && !said && <Field label="The refund's number at the provider" value={ref} onChange={(e) => setRef(e.target.value)} error={wrong(say.error, "provider_ref")} />}
            {answer === "given_back" && p.ask_bill && <fieldset className="choices"><legend>Does it come off the bill too?</legend>{[["yes", "Yes, they owe less"], ["no", "No, they owe it again"]].map(([k, name]) => <label key={k} className="tick"><input type="radio" name="less" value={k} checked={less === k} onChange={() => setLess(k!)} />{name}</label>)}</fieldset>}
            {answer === "not_given" && p.look_up && <Tick label={`I looked it up at ${where(p)} by its reference`} checked={looked} onChange={(e) => setLooked(e.target.checked)} />}
            <Area label="How you know" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(say.error, "reason")} />
            <Wrong error={say.error} fields={["reason", "provider_ref"]} />
            <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!ready}>Save</Button></footer>
          </>
        ) : <footer><Button onClick={onClose}>Close</Button></footer>}
      </form>
    </Dialog>
  );
}

/** How many there are, for the notice above the billing pages. */
export const toLookUp = (n: number) => (n === 1 ? "1 payment or refund" : `${count(n)} payments and refunds`);
