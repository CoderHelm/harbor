import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { money } from "../../format";
import { Button, Choose, Dialog, Failed, Field, MoneyField, TextButton, toast } from "../../ui";
import { useChange } from "./common";

type Club = Schemas["Club"];
type Payer = { person_id: string; name: string };
/** How it is paid, as it stands in the fields. */
export type Way = { method: string; reference: string; payer: string; given: number | null };

export const useMethods = (club: string) => useQuery({ queryKey: ["pay-methods", club], staleTime: 300_000, queryFn: () => ask(api.GET("/v1/desk/pay-methods", { params: { query: { club_id: club } } })) });

/** The ways this club takes money. `payers` are the accounts it may be charged to. */
export function useWay(club: string, payers: Payer[], onAccount = true) {
  const methods = useMethods(club);
  const ways = (methods.data ?? []).filter((m) => m.switched_on && m.ready && (m.code !== "on_account" || (onAccount && payers.length > 0)));
  const [way, setWay] = useState<Way>({ method: "", reference: "", payer: "", given: null });
  const method = ways.find((m) => m.code === way.method) ?? ways[0];
  const payment = (amount: number) => method && [{ method: method.code, amount_minor: amount, reference: way.reference.trim() || undefined, payer_id: method.code === "on_account" ? way.payer || payers[0]?.person_id : undefined }];
  return { ways, way, setWay, method, payers, payment, error: methods.error, none: methods.data && !ways.length };
}

export function WayFields({ its, club, due, back, wrong }: { its: ReturnType<typeof useWay>; club: Club; due: number; back?: boolean; wrong: (field: string) => string | undefined }) {
  const { ways, way, setWay, method, payers } = its;
  if (its.error) return <Failed error={its.error} />;
  if (its.none) return <p className="problem">No way to pay is switched on for this desk.</p>;
  const left = way.given === null ? null : way.given - due;
  return (
    <>
      <fieldset className="ways"><legend>{back ? "Given back with" : "Paid with"}</legend>{ways.map((m) => <label key={m.code}><input type="radio" name="method" checked={m === method} onChange={() => setWay({ ...way, method: m.code, reference: "" })} />{m.name}</label>)}</fieldset>
      {method?.asks && <Field label={method.asks} value={way.reference} error={wrong("reference")} onChange={(e) => setWay({ ...way, reference: e.target.value })} autoComplete="off" />}
      {method?.code === "on_account" && (payers.length > 1
        ? <Choose label="Whose account" value={way.payer || payers[0]!.person_id} onChange={(e) => setWay({ ...way, payer: e.target.value })}>{payers.map((p) => <option key={p.person_id} value={p.person_id}>{p.name}</option>)}</Choose>
        : <p>Goes on {payers[0]?.name}'s account.</p>)}
      {method?.code === "cash" && !back && (
        <div className="cash">
          <MoneyField label="Cash given" optional currency={club.currency} value={way.given} onChange={(given) => setWay({ ...way, given })} />
          <p role="status">{left !== null && (left < 0 ? <><span>Still to give</span><strong>{money(-left, club.currency)}</strong></> : <><span>Change</span><strong>{money(left, club.currency)}</strong></>)}</p>
        </div>
      )}
    </>
  );
}

/** Money toward what somebody owes. */
export function DeskPayment({ club, point, payer, onClose, onPaid }: { club: Club; point?: string; payer: Schemas["Payer"]; onClose: () => void; onPaid: () => void }) {
  const [amount, setAmount] = useState<number | null>(payer.owes_minor);
  const its = useWay(club.id, [], false);
  const pay = useChange(({ sum, again }: { sum: number; again?: boolean }, key) => ask(api.POST("/v1/desk/payments", { headers: key, body: { club_id: club.id, point_id: point, person_id: payer.person_id, payments: its.payment(sum) ?? [], owed_minor: payer.owes_minor, again } })), {
    fresh: ["person", "people", "sales", "drawers"], done: (sale) => { toast(`${money(sale.total_minor, club.currency)} taken. Receipt ${sale.number}.`); onPaid(); },
  });
  const twice = pay.wrong("again");
  // After a refusal somebody else was faster, so the card behind this is read again.
  const close = () => (pay.error ? onPaid() : onClose());
  if (twice) {
    return (
      <Dialog title="Taken a moment ago" onClose={close}>
        <p role="alert">{twice}</p>
        <footer><Button busy={pay.busy} onClick={() => pay.go({ sum: amount ?? 0, again: true })}>Take {money(amount ?? 0, club.currency)} once more</Button><Button data-first onClick={close}>Close</Button></footer>
      </Dialog>
    );
  }
  return (
    <Dialog title={`Payment from ${payer.name}`} onClose={close}>
      <form onSubmit={(e) => { e.preventDefault(); if (amount) pay.go({ sum: amount }); }} noValidate>
        <MoneyField label="Amount" currency={club.currency} value={amount} onChange={setAmount} hint={<>Owes {money(payer.owes_minor, club.currency)}. {amount !== payer.owes_minor && <TextButton onClick={() => setAmount(payer.owes_minor)}>All of it</TextButton>}</>} />
        <WayFields its={its} club={club} due={amount ?? 0} wrong={pay.wrong} />
        {pay.error && !pay.wrong("reference") && <Failed error={pay.error} />}
        <footer><Button onClick={close}>Cancel</Button><Button type="submit" kind="blue" disabled={!amount || !its.method} busy={pay.busy}>Take {amount ? money(amount, club.currency) : "payment"}</Button></footer>
      </form>
    </Dialog>
  );
}
