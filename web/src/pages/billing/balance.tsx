import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { useDay, useToday } from "../../club";
import { date, many, money } from "../../format";
import { useSession } from "../../session";
import { Area, Bone, Button, DateField, Dialog, Failed, Field, Menu, MoneyField, Problem, toast } from "../../ui";
import { TakePayment } from "./payment";
import { followed, maybePaid, MaybePaid, useAccounts, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Account = Schemas["BillingAccount"];
type Debt = Schemas["Debt"];
const next: Record<string, string> = { retry: "Try again", message: "Send a message", block: "Ask at check-in", person: "Call" };

/** What somebody at the club has to do next, when it is not Harbor. */
const asksFor = (d: Debt) => (d.ask_for_card ? "Ask for a card" : d.needs_person ? "Call" : undefined);
/** What comes next and when. Where Harbor collects nothing yet, the reason, with a day only when there is one. */
export function after(d: Debt): [string, string?] {
  const ask = asksFor(d), on = d.next_on ? date(d.next_on) : undefined;
  if (ask) return [ask];
  if (d.waits === "payment") return ["Wait for the payment"];
  if (d.waits === "run") return ["In a billing run that is not finished"];
  if (d.waits === "not_ours") return ["Not charged by Harbor"];
  if (d.waits === "not_due") return [`${d.by_invoice ? "Pays by invoice, due" : "Due"} ${on}`];
  if (d.waits) return ["Collecting starts", on ?? "With the next daily check"];
  return d.next_action ? [next[d.next_action] ?? d.next_action, on] : ["Nothing planned"];
}
export const happened = (d: Debt): string => (d.in_flight ? "A payment is on its way" : d.waits === "not_due" ? "Not due yet" : d.last_state === "declined" ? (d.last_text ?? "Declined by the bank") : d.last_state === "returned" ? ["The payment was reversed", d.last_text].filter(Boolean).join(": ") : d.by_invoice ? "Not paid yet" : !d.method ? "No default payment method" : d.method_expired ? "The card has expired" : "Not paid yet");

type Off = { id: string; amount_minor: number; reason: string; by?: string | null; by_id?: string | null };

/** What a person owes at each club, inside a panel. With `full` also what was done about it and what comes next. */
export function Balances({ of: id, company, full }: { of: string; company?: boolean; full?: boolean }) {
  const q = useAccounts(id, company);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Waiting />;
  const owing = q.data.filter((a) => a.owes_minor > 0);
  return owing.length ? owing.map((a) => <Balance key={a.id} account={a} at={q.data.length > 1} full={full} />) : <p className="quiet">Nothing is due.</p>;
}
/** The same for one payer at one club, who can be a company. */
export function BalanceOf({ debt }: { debt: Debt }) {
  const q = useQuery({ queryKey: ["billing", "account", debt.account_id], queryFn: () => ask(api.GET("/v1/billing/accounts/{id}", { params: { path: { id: debt.account_id } } })), refetchInterval: (it) => followed([it.state.data]) });
  return q.error ? <Failed error={q.error} again={() => q.refetch()} /> : q.data ? <Balance account={q.data} debt={debt} full /> : <Waiting />;
}
const Waiting = () => <div className="owing"><b><Bone width="12ch" /></b><p><Bone width="30ch" /></p></div>;

function Balance({ account: a, debt = a.debt ?? undefined, at, full }: { account: Account; debt?: Debt; at?: boolean; full?: boolean }) {
  const [asking, setAsking] = useState<"pay" | "promise" | "off">(), writes = useCan(a.club_id)("billing.write"), d = debt, day = useDay(a.club_id), close = () => setAsking(undefined);
  const charge = useDo((despite: boolean, key) => ask(api.POST("/v1/billing/debts/{id}/charge", { params: { path: { id: d!.id! }, query: { despite_restore: despite } }, headers: key })), ({ debt }) => toast(debt?.in_flight ? "A payment is on its way. The result will appear here." : debt?.last_state === "declined" ? happened(debt) : "Charged again."));
  const drop = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/promise", { params: { path: { id: d!.id! } }, headers: key, body: { on: null, amount_minor: null, note: null } })), () => toast("Promise removed."));
  const maybe = maybePaid(charge.error), off = d?.write_off as Off | null | undefined, [then, on] = d ? after(d) : [];
  const facts: [string, ReactNode][] = !d || !full ? [] : [
    ["What happened", <>{happened(d)}{d.last_at && <small>{date(day(d.last_at))}</small>}</>], ["Due now", d.due_minor !== d.open_minor && money(d.due_minor, d.currency)], ["Tried", d.id && (d.tries ? many(d.tries, "time") : "Never")], ["Since", d.opened_on && `${date(d.opened_on)}, ${d.days ? many(d.days, "day") : "today"}`],
    ["Pays with", d.by_invoice ? "Invoice" : d.method ?? <Problem>Nothing stored</Problem>], ["Tell them", !d.in_flight && d.to_say], ["Promised", d.promised_on && [date(d.promised_on), d.promised_minor && money(d.promised_minor, d.currency), d.promise_note].filter(Boolean).join(", ")],
    ["Not kept", d.promises_broken > 0 && many(d.promises_broken, "promise")], ["Next", [then, on].filter(Boolean).join(", ")], ["Why not charged", d.cannot_charge], ["Asked at check-in", d.blocked_since && `Since ${date(d.blocked_since)}`],
  ];
  return (
    <section className="balance" aria-label={at ? `Owed at ${a.club}` : "Owed"}>
      <div className="owing">
        <b>Owes {money(a.owes_minor, a.currency)}{at && ` at ${a.club}`}</b>
        {!full && d && <p>{happened(d)}{d.days ? `, ${many(d.days, "day")} late` : ""}.</p>}
        {writes && (
          <div className="actions">
            <Button kind="blue" small disabled={d?.in_flight} onClick={() => setAsking("pay")}>Take payment</Button>
            {full && d?.id && <Menu words="More" look="button plain small" label="More about this balance" items={[
              ...(d.method && !d.in_flight ? [{ name: `Charge ${d.method} again`, do: () => charge.mutate(false) }] : []),
              d.promised_on ? { name: "Remove the promise", do: () => drop.mutate() } : { name: "Promise to pay", do: () => setAsking("promise") },
              ...(off ? [] : [{ name: "Write it off", do: () => setAsking("off") }]),
            ]} />}
          </div>
        )}
      </div>
      {off && d && <Decide debt={d} off={off} />}
      {maybe ? <MaybePaid said={maybe} button={`Charge ${d?.method ?? "them"} all the same`} busy={charge.isPending} onGo={() => charge.mutate(true)} onClose={() => charge.reset()} /> : <Wrong error={charge.error ?? drop.error} />}
      {facts.length > 0 && <dl className="sheet-facts">{facts.filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>}
      <WhoCan to="take a payment or note a promise" needs={["billing.write"]} club={a.club_id} />
      {asking === "pay" && <TakePayment account={a} amount={d?.due_minor || a.owes_minor} onClose={close} />}
      {asking === "promise" && d && <PayBy debt={d} onClose={close} />}
      {asking === "off" && d && <WriteOff debt={d} onClose={close} />}
    </section>
  );
}

function Decide({ debt: d, off }: { debt: Debt; off: Off }) {
  const decides = useCan(d.club_id)("billing.refund"), mine = useSession().data?.id === off.by_id;
  const decide = useDo((approve: boolean, key) => sure(() => api.POST("/v1/billing/write-offs/{id}", { params: { path: { id: off.id } }, headers: key, body: { approve } })), () => toast("Decision saved."));
  return (
    <section className="now"><div><h2>Write off {money(off.amount_minor, d.currency)}?</h2><p>{off.reason}{off.by && ` Asked for by ${off.by}.`}</p>{mine ? <p className="quiet">You asked for this, so someone else has to decide.</p> : <WhoCan to="decide this" needs={["billing.refund"]} club={d.club_id} />}<Wrong error={decide.error} />
      {decides && !mine && <div className="actions part"><Button small busy={decide.isPending} onClick={() => decide.mutate(true)}>Approve</Button><Button small busy={decide.isPending} onClick={() => decide.mutate(false)}>Decline</Button></div>}</div>
    </section>
  );
}

function PayBy({ debt: d, onClose }: { debt: Debt; onClose: () => void }) {
  const today = useToday(d.club_id);
  const [on, setOn] = useState<string | null>(null), [minor, setMinor] = useState<number | null>(d.due_minor), [note, setNote] = useState("");
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/promise", { params: { path: { id: d.id! } }, headers: key, body: { on, amount_minor: minor, note: note.trim() || null } })), () => { toast("Promise saved."); onClose(); });
  return (
    <Dialog title="Promise to pay" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && on) save.mutate(); }}>
        <div className="two"><DateField label="By" from={today} value={on} onChange={setOn} error={wrong(save.error, "on")} hint="Nothing else happens until then." /><MoneyField label="Amount" currency={d.currency} value={minor} onChange={setMinor} error={wrong(save.error, "amount_minor")} /></div>
        <Field label="Note" optional value={note} onChange={(e) => setNote(e.target.value)} />
        <Wrong error={save.error} fields={["on", "amount_minor"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!on}>Save promise</Button></footer>
      </form>
    </Dialog>
  );
}

function WriteOff({ debt: d, onClose }: { debt: Debt; onClose: () => void }) {
  const [minor, setMinor] = useState<number | null>(d.due_minor), [reason, setReason] = useState("");
  const send = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/write-off", { params: { path: { id: d.id! } }, headers: key, body: { amount_minor: minor, reason } })), () => { toast("Sent for approval. Someone else has to approve it."); onClose(); });
  return (
    <Dialog title="Write off a debt" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(); }}>
        <p>The club gives up this money. Someone else has to approve it.</p>
        <MoneyField label="Amount" currency={d.currency} value={minor} onChange={setMinor} error={wrong(send.error, "amount_minor")} />
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(send.error, "reason")} />
        <Wrong error={send.error} fields={["amount_minor", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending}>Ask for approval</Button></footer>
      </form>
    </Dialog>
  );
}
