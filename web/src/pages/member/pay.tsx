import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useLocation, useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { money } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Failed } from "../../ui";
import { call, renew, say, useBalance } from "./data";
import { Sheet } from "./parts";

/** What is paid: everything that is open at a club, or one bill by its id. `amount_minor` is what the member sees. The server takes nothing when it is another sum by now. */
export type ToPay = { club_id: string; currency: string; amount_minor: number; invoice_id?: string };
/** All that is open at a club. */
export const everything = (b: Schemas["Balance"]): ToPay => ({ club_id: b.club_id, currency: b.currency, amount_minor: b.owes_minor ?? 0 });
/** The server has the same cards under the same words. No number is asked for. */
const cards = [["visa", "Visa ending 4242"], ["mastercard", "Mastercard ending 4444"]] as const;

function Cards({ title, legend, ways, act, then, onClose }: { title: string; legend: string; ways: [string, string][]; act: string; /** Does it with this card, and says what became of it. */ then: (card: string) => Promise<string>; onClose: () => void }) {
  const client = useQueryClient();
  const [card, setCard] = useState(ways[0]![0]), [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();
  const go = async () => {
    setBusy(true);
    setError(undefined);
    try {
      say(await then(card));
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  return (
    <Sheet title={title} onClose={onClose}>
      <fieldset className="m-cards"><legend>{legend}</legend>
        {ways.map(([id, name]) => <label key={id} className="m-person"><span><b>{name}</b></span><input type="radio" name="card" checked={card === id} onChange={() => { setCard(id); setError(undefined); }} /><i className="m-box m-round" aria-hidden="true" /></label>)}
      </fieldset>
      <p className="m-note">These cards are invented, and no money is taken.</p>
      <div className="m-foot">{error !== undefined && <Failed error={error} />}<Button kind="main" busy={busy} onClick={go}>{act}</Button></div>
    </Sheet>
  );
}

const others = (onFile?: string | null) => cards.filter((c) => c[1] !== onFile).map(([id, name]): [string, string] => [id, name]);

/** Pays one bill, or everything that is open at a club, with the card on file or another one. */
export function PaySheet({ bill: b, onPaid, onClose }: { bill: ToPay; onPaid?: (state: "paid" | "on_its_way") => void; onClose: () => void }) {
  const each = useKeptEach(), balance = useBalance(), sum = money(b.amount_minor, b.currency);
  if (balance.isPending) return null;
  const onFile = balance.data?.find((x) => x.club_id === b.club_id && x.currency === b.currency)?.pays_with;
  // Another card is another try. The same one pressed twice pays once.
  const pay = async (card: string) => {
    const { state } = await each(`${b.invoice_id ?? ""} ${b.amount_minor} ${card}`, (key) => call<{ state: "paid" | "on_its_way" }>("/payments", { club_id: b.club_id, invoice_id: b.invoice_id ?? null, amount_minor: b.amount_minor, card: card || null }, key));
    onPaid?.(state);
    return state === "paid" ? `${sum} paid.` : `The payment of ${sum} is on its way.`;
  };
  return <Cards title={`Pay ${sum}`} legend="Pay with" act={`Pay ${sum}`} ways={onFile ? [["", `${onFile}, on file`], ...others(onFile)] : others()} then={pay} onClose={onClose} />;
}

/** Says which card is charged from now on. */
export function CardSheet({ balance: b, onClose }: { balance: Schemas["Balance"]; onClose: () => void }) {
  const each = useKeptEach();
  const keep = async (card: string) => `${(await each(card, (key) => call<{ pays_with: string }>("/card", { club_id: b.club_id, card }, key))).pays_with} is on file.`;
  return <Cards title={b.pays_with ? "Change card" : "Add a card"} legend="Card on file" act="Use this card" ways={others(b.pays_with)} then={keep} onClose={onClose} />;
}

export function PayButton({ bill, small, word }: { bill: ToPay; small?: boolean; /** In a row it is a word. */ word?: boolean }) {
  const [open, setOpen] = useState(false), sum = money(bill.amount_minor, bill.currency), go = useNavigate();
  // Something else waited for this payment, so it goes on there.
  const then = (useLocation().state as { then?: string } | null)?.then;
  return <>{word ? <button type="button" className="m-word" aria-label={`Pay ${sum}`} onClick={() => setOpen(true)}>Pay</button> : <Button kind="main" small={small} aria-label={`Pay ${sum}`} onClick={() => setOpen(true)}>Pay</Button>}{open && <PaySheet bill={bill} onPaid={(state) => { if (then && state === "paid") void go(then, { replace: true }); }} onClose={() => setOpen(false)} />}</>;
}
