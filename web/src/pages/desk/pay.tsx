import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { date, money } from "../../format";
import { Button, Choose, Dialog, Failed, Field, MoneyField, Problem, TextButton, toast } from "../../ui";
import { MaybePaid } from "../billing/shared";
import { type Here, useChange } from "./common";

type Club = Schemas["Club"];
type Payer = { person_id: string; name: string; credit_minor?: number };
/** How it is paid, as it stands in the fields. */
export type Way = { method: string; reference: string; payer: string; given: number | null };

export const useMethods = (club: string) => useQuery({ queryKey: ["pay-methods", club], staleTime: 300_000, queryFn: () => ask(api.GET("/v1/desk/pay-methods", { params: { query: { club_id: club } } })) });

/** The code of a gift card without its spaces. */
export const plainCode = (code: string) => code.replace(/[^a-z0-9]/gi, "").toUpperCase();
/** What is left on a gift card, as soon as its whole code is there. */
const useCard = (club: string, code: string) => useQuery({
  queryKey: ["gift-card", club, code], enabled: code.length === 16, retry: false, gcTime: 0, refetchOnWindowFocus: false,
  queryFn: () => ask(api.POST("/v1/desk/gift-cards/look", { body: { club_id: club, code } })),
});

/** The ways this club takes money. `payers` are the accounts it may be charged to, with the credit there is to spend. `back` gives money back. */
export function useWay(club: string, payers: Payer[], { onAccount = true, back = false } = {}) {
  const methods = useMethods(club);
  const accounts = (code?: string) => (code === "credit" ? payers.filter((p) => p.credit_minor) : code === "on_account" && onAccount ? payers : []);
  const ways = (methods.data ?? []).filter((m) => m.switched_on && (!["on_account", "credit"].includes(m.code) || accounts(m.code).length > 0) && !(back && m.code === "gift_card"));
  const [way, setWay] = useState<Way>({ method: "", reference: "", payer: "", given: null });
  const method = ways.find((m) => m.code === way.method) ?? ways[0];
  const whose = accounts(method?.code), payer = whose.find((p) => p.person_id === way.payer) ?? whose[0];
  const gift = method?.code === "gift_card", code = gift ? plainCode(way.reference) : "", card = useCard(club, code);
  const payment = (amount: number): Schemas["PayWith"][] | undefined => method && [{ method: method.code, amount_minor: amount, payer_id: payer?.person_id, ...(gift ? { code } : { reference: way.reference.trim() || undefined }) }];
  return { gift, code, card: gift ? card.data : undefined, noCard: gift ? card.error : null, ways, way, setWay, method, whose, payer, payment, error: methods.error, none: methods.data && !ways.length };
}

/** `onCard` is what is left on the gift card after the parts before this one. */
export function WayFields({ its, club, due, onCard = its.card?.left_minor ?? 0, back, wrong }: { its: ReturnType<typeof useWay>; club: Club; due: number; onCard?: number; back?: boolean; wrong: (field: string) => string | undefined }) {
  const { ways, way, setWay, method, whose, payer } = its;
  if (its.error) return <Failed error={its.error} />;
  if (its.none) return <p className="problem">No payment method is turned on for this desk.</p>;
  const left = way.given === null ? null : way.given - due;
  return (
    <>
      {ways.length === 1 ? <h3 className="one-way">{back ? `Refunded as ${ways[0]!.name.toLowerCase()}` : ways[0]!.name}</h3> : <fieldset className="ways"><legend>{back ? "Refunded as" : "Paid with"}</legend>{ways.map((m) => <label key={m.code}><input type="radio" name="method" checked={m === method} onChange={() => setWay({ ...way, method: m.code, reference: "" })} />{m.name}</label>)}</fieldset>}
      {method?.asks && <Field label={method.asks} value={way.reference} error={its.noCard?.message ?? wrong(its.gift ? "code" : "reference")} spellCheck={false} onChange={(e) => setWay({ ...way, reference: e.target.value })} autoComplete="off" />}
      {payer && (whose.length > 1
        ? <Choose label={method?.code === "credit" ? "Whose credit" : "Whose account"} value={payer.person_id} onChange={(e) => setWay({ ...way, payer: e.target.value })}>{whose.map((p) => <option key={p.person_id} value={p.person_id}>{p.name}{method?.code === "credit" && `, ${money(p.credit_minor!, club.currency)}`}</option>)}</Choose>
        : <p>{method?.code === "credit" ? `${payer.name} has ${money(payer.credit_minor!, club.currency)} to spend.` : `Goes on ${payer.name}'s account.`}</p>)}
      {its.card && <p role="status">{onCard > 0 ? `The card ending in ${its.card.ends_with} has ${money(onCard, club.currency)}.` : `Everything on the card ending in ${its.card.ends_with} is in this payment already.`}</p>}
      {method?.code === "on_account" && !back && <p className="quiet">Stays on the balance until it is paid.</p>}
      {method?.code === "cash" && !back && (
        <div className="cash">
          <MoneyField label="Cash received" optional currency={club.currency} value={way.given} onChange={(given) => setWay({ ...way, given })} />
          <p role="status">{left !== null && (left < 0 ? <><span>Still due</span><strong>{money(-left, club.currency)}</strong></> : <><span>Change</span><strong>{money(left, club.currency)}</strong></>)}</p>
        </div>
      )}
    </>
  );
}

const ended: Record<string, string> = { declined: "The payment was declined", pending: "The payment is on its way", missed: "Nothing was taken" };

/** What somebody owes, from the card on file or another way. Enter takes nothing here: money moves by its own button only. */
export function DeskPayment({ club, atDesk, payer, bill, onClose, onPaid }: { club: Club; atDesk: Here; payer: Schemas["Payer"]; /** Only this bill, instead of whatever is due first. */ bill?: { id: string; number: string; open_minor: number }; onClose: () => void; onPaid: () => void }) {
  // Another system bills the rest, and would charge it again.
  const here = Math.min(payer.owes_minor, payer.takes_at_most_minor ?? payer.owes_minor), there = payer.owes_minor - here;
  const most = bill ? Math.min(bill.open_minor, here) : here;
  const [amount, setAmount] = useState<number | null>(bill ? most : Math.min(payer.overdue_minor || payer.owes_minor, most));
  // A card that was just declined is not the first thing to try again.
  const [stored, setStored] = useState(Boolean(payer.method_id) && !payer.declined_on && payer.takes_at_most_minor == null);
  const its = useWay(club.id, [], { onAccount: false });
  const fresh = ["person", "people", "sales", "list", "drawers", "floor"];
  const pay = useChange(async ({ sum, again, despite }: { sum: number; again?: boolean; despite?: boolean }, key) => ask(api.POST("/v1/desk/payments", { headers: key, body: { club_id: club.id, point_id: await atDesk(), person_id: payer.person_id, payments: its.payment(sum) ?? [], owed_minor: payer.owes_minor, invoice_id: bill?.id, again, despite_restore: despite } })), {
    fresh, done: (sale) => { toast(`${money(sale.total_minor, club.currency)} taken. Receipt ${sale.number}.`); onPaid(); },
  });
  const charge = useChange(({ sum, again, despite }: { sum: number; again?: boolean; despite?: boolean }, key) => ask(api.POST("/v1/desk/charges", { headers: key, body: { club_id: club.id, person_id: payer.person_id, method_id: payer.method_id!, amount_minor: sum, owed_minor: payer.owes_minor, invoice_id: bill?.id, again, despite_restore: despite } })), {
    fresh, done: (p) => { if (p.state === "paid") { toast(`${money(p.amount_minor, club.currency)} taken from ${payer.method}.`); onPaid(); } else setAsked(p); },
  });
  const [asked, setAsked] = useState<Schemas["Payment"]>(), [despite, setDespite] = useState(false);
  const now = stored ? charge : pay, twice = now.wrong("again"), maybe = now.wrong("despite_restore"), sum = !stored && its.card ? Math.min(amount ?? 0, its.card.left_minor) : amount ?? 0, busy = pay.busy || charge.busy;
  // After a refusal someone else was faster, so the card behind this is read again.
  const close = () => (pay.error || charge.error || asked ? onPaid() : onClose());
  if (asked) {
    return (
      <Dialog title={ended[asked.state] ?? "No answer yet"} onClose={close}>
        <p role="alert">{asked.state === "declined" || asked.state === "missed" ? `${asked.decline_text ?? "The bank said no."} Nothing was taken.` : asked.state === "pending" ? `${money(asked.amount_minor, club.currency)} is on its way from the bank. This can take a few days.` : "The payment provider has not answered yet. Don't take another payment until you know whether this one went through."}</p>
        <footer><Button data-first kind="main" onClick={close}>Close</Button></footer>
      </Dialog>
    );
  }
  if (maybe) return <MaybePaid said={maybe} button={`Take ${money(sum, club.currency)} all the same`} busy={now.busy} onGo={() => { setDespite(true); now.go({ sum, despite: true }); }} onClose={close} />;
  if (twice) {
    return (
      <Dialog title="Payment already taken" onClose={close}>
        <p role="alert">{twice}</p>
        <footer><Button busy={now.busy} onClick={() => now.go({ sum, despite, again: true })}>Take {money(sum, club.currency)} again</Button><Button data-first onClick={close}>Close</Button></footer>
      </Dialog>
    );
  }
  const title = bill ? `Payment for ${bill.number}` : `Payment from ${payer.name}`;
  // One bill of Harbor is not billed there, so nothing is said about the rest unless it stands in the way.
  const elsewhere = there > 0 && (!bill || most <= 0) && <p className="problem">Take {money(there, club.currency)} in your current system. It bills this person, and would charge the same amount again.</p>;
  if (most <= 0) return <Dialog title={title} onClose={close}>{elsewhere}<footer><Button data-first onClick={close}>Close</Button></footer></Dialog>;
  return (
    <Dialog title={title} onClose={close}>
      {elsewhere}
      <form onSubmit={(e) => e.preventDefault()} noValidate>
        {payer.declined_on && <p><Problem>{payer.method ?? "The last payment"} was declined on {date(payer.declined_on)}.</Problem>{payer.declined_why && <small>{payer.declined_why}</small>}</p>}
        <MoneyField label="Amount" currency={club.currency} value={amount} onChange={setAmount} hint={<>{bill ? "Not paid:" : "Owes"} {money(most, club.currency)}{!bill && there > 0 && " here"}. {amount !== most && <TextButton onClick={() => setAmount(most)}>Full amount</TextButton>}</>} />
        {payer.method_id && payer.takes_at_most_minor == null && (
          <fieldset className="ways"><legend>From</legend>
            <label><input type="radio" name="from" checked={stored} onChange={() => setStored(true)} />{payer.method}, on file</label>
            <label><input type="radio" name="from" checked={!stored} onChange={() => setStored(false)} />Other way</label>
          </fieldset>
        )}
        {!stored && <WayFields its={its} club={club} due={sum} wrong={pay.wrong} />}
        {now.error && !now.wrong("reference") && !now.wrong("code") && <Failed error={now.error} />}
        <footer>
          <Button onClick={close}>Cancel</Button>
          <Button kind="blue" disabled={!amount || (!stored && (!its.method || (its.gift && !its.card)))} busy={busy} onClick={() => now.go({ sum })}>{stored ? `Charge ${payer.method}, ${money(sum, club.currency)}` : `Take ${money(sum, club.currency)}`}</Button>
        </footer>
      </form>
    </Dialog>
  );
}
