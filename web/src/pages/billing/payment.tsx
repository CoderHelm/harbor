import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useClock, useToday } from "../../club";
import { date, money } from "../../format";
import { Area, Button, Choose, DateField, Dialog, Facts, Failed, Field, Loading, MoneyField, Panel, SidePanel, Sum, Tick, toast } from "../../ui";
import { Decision } from "./decide";
import { Beside, type Besides, comesBeside, how, lately, maybePaid, MaybePaid, paymentWord, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Account = Schemas["BillingAccount"];
type Payment = Schemas["Payment"];

const causes: Record<string, string> = { run: "Billing run", retry: "Tried again", staff: "Asked for by staff", member: "Asked for by the member", installment: "A part that was due", deposit: "Matched by hand", link: "Paid by link" };

/** What became of a charge, in the words of the bank when it was refused. */
export function tell(p: { state: string; amount_minor: number; currency: string; decline_text?: string | null; cause?: string }) {
  const sum = money(p.amount_minor, p.currency);
  if (p.state === "paid") return `${sum} paid.`;
  if (p.state === "pending") return `${sum} is on its way from the bank. This takes some days.`;
  if (p.state === "declined") return p.decline_text ?? "The bank said no.";
  if (p.cause === "link" && p.state === "sent") return `They opened a page to pay ${sum} and have not finished. Nothing else is charged until the provider says how it ended.`;
  if (p.state === "missed") return p.decline_text ?? "It never reached the payment provider. Nothing was taken.";
  return "The payment provider has not answered yet. Harbor keeps asking, and does not charge again meanwhile.";
}

/** Takes money for an account: what it owes, from what is stored or at the desk. */
export function TakePayment({ account: a, invoice, amount, onClose }: { account: Account; invoice?: { id: string; number: string }; amount?: number; onClose: () => void }) {
  const [minor, setMinor] = useState<number | null>(amount ?? (Math.max(0, a.owes_minor) || null));
  const usable = a.methods.filter((m) => !m.expired);
  const [way, setWay] = useState(usable.find((m) => m.is_default)?.id ?? usable[0]?.id ?? "cash");
  const [reference, setReference] = useState("");
  const [on, setOn] = useState<string | null>(null), today = useToday(a.club_id);
  const hand = ["cash", "check", "wire"].includes(way);
  const [after, setAfter] = useState<Payment>();
  const [besides, setBesides] = useState<Besides>(), [despite, setDespite] = useState(false);
  const take = useDo((more: Besides & { again?: boolean; despite?: boolean }, key) => sure(() => api.POST("/v1/payments", { headers: key, body: { account_id: a.id, amount_minor: minor ?? 0, how: hand ? way : "stored", method_id: hand ? null : way, invoice_id: invoice?.id ?? null, owed_minor: invoice ? null : Math.max(0, a.owes_minor), more_than_owed: !invoice && (minor ?? 0) > a.owes_minor, again: Boolean(more.again), even_if_open: Boolean(more.even_if_open), open_reason: more.open_reason ?? null, despite_restore: Boolean(more.despite), reference: reference.trim() || null, received_on: hand ? on : null } })), (p) => {
    if (p.state === "paid") { toast(p.note ?? tell(p)); onClose(); } else setAfter(p);
  });
  const fields = ["amount_minor", "how", "method_id", "reference", "received_on"];
  const maybe = maybePaid(take.error);
  if (maybe) return <MaybePaid said={maybe} button={`Take ${money(minor ?? 0, a.currency)} all the same`} busy={take.isPending} onGo={() => { setDespite(true); take.mutate({ ...besides, despite: true }); }} onClose={onClose} />;
  const twice = wrong(take.error, "again");
  if (twice) {
    return (
      <Dialog title="Taken a moment ago" onClose={onClose}>
        <p role="alert">{twice}</p>
        <footer><Button busy={take.isPending} onClick={() => take.mutate({ ...besides, despite, again: true })}>Take {money(minor ?? 0, a.currency)} once more</Button><Button data-first onClick={onClose}>Close</Button></footer>
      </Dialog>
    );
  }
  if (comesBeside(take.error) || besides) {
    return <Beside error={take.error} busy={take.isPending} button={`Take ${money(minor ?? 0, a.currency)} all the same`} onClose={onClose} onGo={(what) => { setBesides(what); take.mutate({ ...what, despite }); }} />;
  }
  if (after) {
    return (
      <Dialog title={after.state === "declined" ? "The payment was refused" : paymentWord[after.state] ?? "Payment"} onClose={onClose}>
        <Answer id={after.id} first={after} />
        <footer><Button data-first onClick={onClose}>Close</Button></footer>
      </Dialog>
    );
  }
  return (
    <Dialog title={invoice ? `Take payment for ${invoice.number}` : `Take payment from ${a.payer ?? "this account"}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!take.isPending && minor) take.mutate({}); }}>
        <MoneyField label="Amount" currency={a.currency} value={minor} onChange={setMinor} error={wrong(take.error, "amount_minor")} hint={invoice ? undefined : a.owes_minor > 0 ? `Owes ${money(a.owes_minor, a.currency)}. Anything above that is kept as credit.` : "Nothing is owed. This is kept as credit."} />
        <Choose label="How" value={way} onChange={(e) => setWay(e.target.value)} error={wrong(take.error, "how") ?? wrong(take.error, "method_id")}>
          {usable.map((m) => <option key={m.id} value={m.id}>{m.label ?? how[m.kind]}</option>)}
          <option value="cash">Cash</option><option value="check">Check</option><option value="wire">Wire</option>
        </Choose>
        {way !== "cash" && hand && <Field label={way === "check" ? "Check number" : "Bank reference"} value={reference} onChange={(e) => setReference(e.target.value)} error={wrong(take.error, "reference")} />}
        {hand && <DateField label="Received on" optional from={today} value={on} onChange={setOn} hint="Today when left empty." error={wrong(take.error, "received_on")} />}
        <Wrong error={take.error} fields={fields} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" busy={take.isPending} disabled={!minor}>{hand ? "Record" : "Charge"} {minor ? money(minor, a.currency) : ""}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Whether the provider has yet to say something about a payment, or about a refund that was just asked for. */
const waits = (p?: Payment) => p?.state === "sent" || Boolean(p?.refunds.some((r) => r.state === "sent" && lately(r.created_at)));

/** Reads a payment again until there is an answer. Then the lists behind it are read again too. */
function usePayment(id: string, first?: Payment) {
  const client = useQueryClient(), waited = useRef(false);
  const q = useQuery({ queryKey: ["billing", "payment", id], initialData: first, queryFn: () => ask(api.GET("/v1/payments/{id}", { params: { path: { id } } })), refetchInterval: (it) => (waits(it.state.data) ? 1500 : false) });
  const open = waits(q.data);
  useEffect(() => {
    if (waited.current && !open) for (const k of ["billing", "person", "people", "list"]) client.invalidateQueries({ queryKey: [k] });
    waited.current = open;
  }, [client, open]);
  return q;
}

/** What became of a charge, as soon as it is known. */
function Answer({ id, first }: { id: string; first: Payment }) {
  const p = usePayment(id, first).data ?? first;
  return <p role="status" className={p.state === "declined" ? "problem" : undefined}>{tell(p)}</p>;
}

/** The provider took something else than it was asked for, such as another currency. */
const tookOther = (p: Payment) => p.state === "unknown" && Boolean(p.provider_ref);

const Follows = (its: Parameters<typeof SidePanel>[0]) => <Panel follows {...its} />;

/** One payment beside its list: what it paid, what was given back, and what can be done with it. */
export function PaymentPanel({ id, row, beside, refund, onClose }: { id: string; /** What the list knows of it already. */ row?: Schemas["PaymentRow"]; /** Beside a table, where the arrows walk on from row to row. */ beside?: boolean; /** Asks for a refund of this much at once. */ refund?: number; onClose: () => void }) {
  const [refunding, setRefunding] = useState(Boolean(refund)), at = useClock();
  const q = usePayment(id);
  const again = useDo((_: void, key) => ask(api.POST("/v1/payments/{id}/ask", { params: { path: { id } }, headers: key })), (p) => toast(tell(p)));
  const looked = useDo((_: void, key) => ask(api.POST("/v1/payments/{id}/looked", { params: { path: { id } }, headers: key })), () => toast("Marked as looked at."));
  const [lettingGo, setLettingGo] = useState(false), [keeping, setKeeping] = useState(false);
  const p = q.data, can = useCan(p?.club_id ?? ""), writes = can("billing.write"), decides = can("billing.refund");
  const Side = beside ? Follows : SidePanel, known = p ?? row;
  if (!p) return <Side title={known ? money(known.taken_minor ?? known.amount_minor, known.currency) : "Payment"} about={known?.payer ?? undefined} onClose={onClose}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={4} />}</Side>;
  const late = Boolean(p.collects_until) && new Date(p.collects_until!) <= new Date();
  const c = p.currency, left = (p.taken_minor ?? 0) - p.refunded_minor, open = ["sent", "unknown", "pending"].includes(p.state), still = ["paid", "partly_refunded"].includes(p.standing);
  const twice = p.twice_minor ?? 0, held = p.disputes.some((d) => d.state === "open") || p.refunds.some((r) => ["sent", "unknown"].includes(r.state));
  const madeOf: [ReactNode, ReactNode][] = p.paid.map((x) => [<Link key={x.invoice_id} className="link" to={`/invoices/${x.invoice_id}`}>{x.number}</Link>, money(x.amount_minor, c)]);
  if (p.to_credit_minor) madeOf.push(["Kept as credit", money(p.to_credit_minor, c)]);
  const rest = (p.taken_minor ?? 0) - p.paid.reduce((s, x) => s + x.amount_minor, 0) - p.to_credit_minor;
  if (rest > 0 && still) madeOf.push(["Other debt", money(rest, c)]);
  return (
    <Side title={money(p.taken_minor ?? p.amount_minor, c)} about={p.payer ?? undefined} onClose={onClose} foot={!writes ? (open || p.look || (left > 0 && still)) && <WhoCan to={open ? "ask the provider" : p.look && !late ? "mark this as looked at" : "give money back"} needs={["billing.write"]} club={p.club_id} /> :
      <>
        {open && <Button busy={again.isPending} onClick={() => again.mutate()}>Ask the provider</Button>}
        {decides && open && p.look && <Button onClick={() => setLettingGo(true)}>What became of it</Button>}
        {p.look && !late && !open && !twice && <Button busy={looked.isPending} onClick={() => looked.mutate()}>Looked at</Button>}
        {twice > 0 && !held && <Button onClick={() => setKeeping(true)}>Keep it as credit</Button>}
        {left > 0 && still && <Button onClick={() => setRefunding(true)}>{twice > 0 ? "Give it back" : "Refund"}</Button>}
      </>
    }>
      {p.look && <p className="problem">{p.look}</p>}
      {p.to_do && <p><b>What to do.</b> {p.to_do}</p>}
      <Facts rows={[
        ["Status", <span className={p.standing === "paid" ? undefined : p.standing === "declined" && !p.look ? "problem" : "stands"}>{paymentWord[p.standing] ?? p.standing}</span>],
        ["Why", (["declined", "unknown", "missed"].includes(p.state) || (p.cause === "link" && p.state === "sent")) && tell(p)],
        ["When", at.moment(p.created_at, p.club_id)], ["Paid with", p.label ?? how[p.how]], ["Reference", p.reference], ["Came from", causes[p.cause] ?? p.cause],
        ["Asked for", typeof p.taken_minor === "number" && p.taken_minor !== p.amount_minor && money(p.amount_minor, c)],
        ["In the bank", p.in_bank_on ? date(p.in_bank_on) : still ? "Not yet" : null],
      ]} />
      <Decision payment={p.id} />
      <Wrong error={again.error ?? looked.error} />
      {madeOf.length > 0 && p.state === "paid" && <div className="part"><h3>What it paid</h3><Sum lines={madeOf} total={["Total", money(p.taken_minor ?? 0, c)]} /></div>}
      {p.refunds.length > 0 && <div className="part"><h3>Given back</h3><Facts rows={p.refunds.map((r) => [date(at.day(r.created_at, p.club_id)), <>{money(r.amount_minor, c)}{r.state === "failed" || r.failure ? <small className="problem">{r.failure ?? "It did not go through"}</small> : r.state !== "done" && <small>On its way</small>}<small>{r.reason}{r.by && `, ${r.by}`}</small></>])} /></div>}
      {p.disputes.length > 0 && <div className="part"><h3>{p.collects_until ? "Not collected so far" : "Disputed"}</h3><Facts rows={p.disputes.map((d) => [date(at.day(d.created_at, p.club_id)), <>{money(d.amount_minor, c)}<small>{{ open: p.collects_until ? "Nobody knows yet" : "Waiting for the bank", won: "Won", lost: "Lost" }[d.state] ?? d.state}{d.reason && `, ${d.reason}`}</small></>])} /></div>}
      {keeping && twice > 0 && <KeepCredit payment={p} twice={twice} onClose={() => setKeeping(false)} />}
      {lettingGo && open && <LetGo payment={p} onClose={() => setLettingGo(false)} />}
      {refunding && writes && left > 0 && still && <Refund payment={p} left={left} first={refund ?? (twice || undefined)} onClose={() => setRefunding(false)} />}
    </Side>
  );
}

/** Keeps what came twice as credit, once somebody says why. */
function KeepCredit({ payment: p, twice, onClose }: { payment: Payment; twice: number; onClose: () => void }) {
  const [reason, setReason] = useState(""), sum = money(twice, p.currency);
  const keep = useDo((_: void, key) => ask(api.POST("/v1/payments/{id}/keep-credit", { params: { path: { id: p.id } }, headers: key, body: { reason: reason.trim() } })), () => { toast(`${sum} is kept as credit.`); onClose(); });
  return (
    <Dialog title={`Keep ${sum} as credit`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!keep.isPending && reason.trim()) keep.mutate(); }}>
        <p>{p.payer ?? "The payer"} does not get this back. The credit pays what they owe first, and then their next bills.</p>
        <Area label="Reason" rows={2} value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} error={wrong(keep.error, "reason")} />
        <Wrong error={keep.error} fields={["reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" busy={keep.isPending} disabled={!reason.trim()}>Keep as credit</Button></footer>
      </form>
    </Dialog>
  );
}

/** Says what became of a payment without an answer, once somebody has looked at the provider. */
function LetGo({ payment: p, onClose }: { payment: Payment; onClose: () => void }) {
  const took = tookOther(p), sum = money(p.amount_minor, p.currency), payer = p.payer ?? "the payer";
  const [there, setThere] = useState(Boolean(p.found_ref)), [number, setNumber] = useState(""), [looked, setLooked] = useState(false), [anyway, setAnyway] = useState(false), [reason, setReason] = useState("");
  const go = useDo((_: void, key) => sure(() => api.POST("/v1/payments/{id}/let-go", { params: { path: { id: p.id } }, headers: key, body: { looked_there: looked, given_back: looked && took, no_answer: anyway, reason } })), () => { toast("Harbor no longer waits for it."); onClose(); });
  const found = useDo((_: void, key) => sure(() => api.POST("/v1/payments/{id}/found", { params: { path: { id: p.id } }, headers: key, body: { provider_ref: p.found_ref ? null : number.trim(), reason } })), () => { toast("Saved."); onClose(); });
  const does = there ? found : go, silent = wrong(go.error, "no_answer"), ready = there ? Boolean(p.found_ref || number.trim()) : looked;
  return (
    <Dialog title={p.found_ref ? "Was this another payment?" : "What became of this payment?"} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && ready) does.mutate(); }}>
        {p.found_ref ? <p>Somebody found it at the provider as {p.found_ref}. Take that back only if this number belongs to something else.</p> : took ? <p>{p.look} Give it back at the provider first. After that, {payer} owes {sum} as before.</p> : <>
          <p>Look for {p.reference ?? p.id} in the provider's own list of payments first.</p>
          <Choose label="At the provider" value={there ? "there" : "gone"} onChange={(e) => setThere(e.target.value === "there")}><option value="gone">It is not there</option><option value="there">I found it</option></Choose>
        </>}
        {there ? !p.found_ref && <Field label="The provider's number for it" value={number} onChange={(e) => setNumber(e.target.value)} error={wrong(found.error, "provider_ref")} hint="Harbor waits for the provider's notice and charges nothing else until then." /> : <>
          {!took && <p className="quiet">If {sum} was paid there and you let go, {payer} can be charged a second time. Harbor charges {payer} nothing by itself until somebody allows it. If the provider still sends its notice later, the payment counts.</p>}
          <Tick label={took ? "I gave it back at the provider" : "I looked at the provider, and it was not paid"} checked={looked} onChange={(e) => setLooked(e.target.checked)} />
          {(silent || anyway) && <><p className="problem">{silent ?? "The card reader gave no answer."}</p><Tick label="Let go without an answer from the card reader" checked={anyway} onChange={(e) => setAnyway(e.target.checked)} /></>}
        </>}
        <Area label={took ? "How it was given back" : p.found_ref ? "How you know" : "What you found there"} rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
        <Wrong error={does.error} fields={["reason", "provider_ref", "no_answer"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" busy={does.isPending} disabled={!ready}>{p.found_ref ? "It was another payment" : there ? "Save" : "Let go"}</Button></footer>
      </form>
    </Dialog>
  );
}

function Refund({ payment: p, left, first, onClose }: { payment: Payment; left: number; first?: number; onClose: () => void }) {
  const [minor, setMinor] = useState<number | null>(Math.min(first ?? left, left));
  const [less, setLess] = useState(true);
  const [reason, setReason] = useState("");
  const give = useDo((despite: boolean, key) => sure(() => api.POST("/v1/payments/{id}/refunds", { params: { path: { id: p.id } }, headers: key, body: { amount_minor: minor, reason, owes_less: less, despite_restore: despite } })), () => { toast(`Refund of ${money(minor ?? 0, p.currency)} sent.`); onClose(); });
  const over = (minor ?? 0) > left, maybe = maybePaid(give.error);
  if (maybe) return <MaybePaid title="An earlier refund may be missing" said={maybe} button={`Refund ${money(minor ?? 0, p.currency)} all the same`} busy={give.isPending} onGo={() => give.mutate(true)} onClose={onClose} />;
  return (
    <Dialog title={`Refund ${p.payer ?? ""}`.trim()} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!give.isPending && minor && !over) give.mutate(false); }}>
        <MoneyField label="Amount" currency={p.currency} value={minor} onChange={setMinor} hint={`Up to ${money(left, p.currency)}, back to ${p.label ?? (how[p.how] ?? "").toLowerCase()}.`} error={over ? `At most ${money(left, p.currency)}.` : wrong(give.error, "amount_minor")} />
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(give.error, "reason")} />
        <Tick label="Take it off the bill too" checked={less} onChange={(e) => setLess(e.target.checked)} />
        {!less && <p className="quiet">{p.payer ?? "The payer"} will owe {money(minor ?? 0, p.currency)} again.</p>}
        <Wrong error={give.error} fields={["amount_minor", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" busy={give.isPending} disabled={!minor || over}>Refund {minor ? money(minor, p.currency) : ""}</Button></footer>
      </form>
    </Dialog>
  );
}
