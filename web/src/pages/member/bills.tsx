import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { Schemas } from "../../api";
import { date, money } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Dialog, Failed, More, toast } from "../../ui";
import { call, renew, useBalance } from "./data";
import { Nothing, Part, Row, Waits } from "./parts";

type Balance = Schemas["Balance"];
type Due = Balance & { owes_minor: number };
const is = (b: Balance): b is Due => typeof b.owes_minor === "number";
/** What is to pay here. A balance another system keeps has no number. */
export const due = (all?: Balance[]) => (all ?? []).filter(is).filter((b) => b.owes_minor > 0);
const words: Record<string, string> = { open: "To pay", refunded: "Refunded", part_refunded: "Partly refunded" };
/** The server has the same cards under the same words. No number is asked for. */
const cards = [["visa", "Visa ending 4242"], ["mastercard", "Mastercard ending 4444"]] as const;

/** Pays what is owed, or says which card is charged from now on. */
function CardSheet({ balance: b, pay, onClose }: { balance: Balance; pay?: boolean; onClose: () => void }) {
  const client = useQueryClient(), each = useKeptEach(), filed = cards.find((c) => c[1] === b.pays_with)?.[0];
  const others = cards.filter((c) => c[0] !== filed).map(([id, name]): [string, string] => [id, name]);
  const ways = pay && b.pays_with ? [["", `${b.pays_with}, on file`] as [string, string], ...others] : others;
  const [card, setCard] = useState(ways[0]![0]), [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();
  const sum = money(b.owes_minor ?? 0, b.currency);
  const go = async () => {
    setBusy(true);
    setError(undefined);
    try {
      // Another card is another try. The same one pressed twice pays once.
      if (pay) {
        const made = await each(`${b.owes_minor} ${card}`, (key) => call<{ state: string }>("/payments", { club_id: b.club_id, amount_minor: b.owes_minor, card: card || null }, key));
        toast(made.state === "paid" ? `${sum} paid.` : `The payment of ${sum} is on its way.`);
      } else {
        const made = await each(card, (key) => call<{ pays_with: string }>("/card", { club_id: b.club_id, card }, key));
        toast(`${made.pays_with} is on file.`);
      }
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  return (
    <Dialog title={pay ? `Pay ${sum}` : b.pays_with ? "Change card" : "Add a card"} onClose={onClose}>
      <fieldset className="m-who m-cards"><legend>{pay ? "Pay with" : "Card on file"}</legend>
        {ways.map(([id, name]) => <label key={id}><input type="radio" name="card" checked={card === id} onChange={() => { setCard(id); setError(undefined); }} />{name}</label>)}
      </fieldset>
      <p className="quiet m-note">These cards are invented, and no money is taken.</p>
      {error !== undefined && <Failed error={error} />}
      <div className="m-foot"><Button kind="main" busy={busy} onClick={go}>{pay ? `Pay ${sum}` : "Use this card"}</Button></div>
    </Dialog>
  );
}

export function PayButton({ balance: b, main }: { balance: Due; main?: boolean }) {
  const [open, setOpen] = useState(false), sum = money(b.owes_minor, b.currency);
  return <><Button kind={main ? "main" : undefined} aria-label={`Pay ${sum}`} onClick={() => setOpen(true)}>{main ? `Pay ${sum}` : "Pay"}</Button>{open && <CardSheet balance={b} pay onClose={() => setOpen(false)} />}</>;
}

function OnFile({ balance: b, many }: { balance: Balance; many: boolean }) {
  const [open, setOpen] = useState(false);
  const text = [b.pays_with_expires_on && `Expires ${date(b.pays_with_expires_on)}`, many && b.club].filter(Boolean).join(", ");
  return <><Row title={b.pays_with ?? "No card on file"} text={text} end={<Button aria-label={b.pays_with ? `Change ${b.pays_with}` : "Add a card"} onClick={() => setOpen(true)}>{b.pays_with ? "Change" : "Add"}</Button>} />{open && <CardSheet balance={b} onClose={() => setOpen(false)} />}</>;
}

export function Bills() {
  const balance = useBalance(), owes = due(balance.data), has = (balance.data ?? []).filter(is).filter((b) => b.owes_minor < 0);
  const there = balance.data?.filter((b) => b.kept_elsewhere) ?? [], here = balance.data?.filter((b) => !b.kept_elsewhere) ?? [];
  const bills = useInfiniteQuery({
    queryKey: ["my", "bills"], initialPageParam: "", getNextPageParam: (p: Schemas["ReceiptPage"]) => p.next ?? undefined,
    queryFn: ({ pageParam }) => call<Schemas["ReceiptPage"]>(`/receipts?limit=20${pageParam && `&after=${pageParam}`}`),
  });
  const all = bills.data?.pages.flatMap((p) => p.receipts) ?? [];
  return (
    <>
      <h1 tabIndex={-1}>Bills</h1>
      {balance.error ? <Failed error={balance.error} again={() => balance.refetch()} /> : balance.isPending ? <Waits rows={1} tall />
        : owes.length ? owes.map((b) => <section key={b.club_id + b.currency} className="m-due"><div><h2>To pay</h2><p className="m-sum">{money(b.owes_minor, b.currency)}</p><p className="quiet">{b.club}</p></div><PayButton balance={b} main /></section>)
          : here.length > 0 || !there.length ? <p className="m-paid">Everything is paid.</p> : null}
      {there.map((b) => <p key={b.club_id + b.currency} className="m-paid">Ask {b.club} what you owe and which card is on file.</p>)}
      <div className="m-cols">
        <Part title="Bills and receipts" asked={bills} rows={5}>
          {all.length ? <ul>{all.map((r) => <Row key={r.id} title={r.what} text={[date(r.date), r.number, words[r.state]].filter(Boolean).join(", ")} end={<b className="m-money">{money(r.total.amount_minor, r.total.currency)}</b>} />)}</ul> : <Nothing>No bills yet.</Nothing>}
          {bills.hasNextPage && <More busy={bills.isFetchingNextPage} load={() => bills.fetchNextPage()} />}
        </Part>
        <div>
          {(here.length > 0 || !there.length) && <Part title="Card on file" asked={balance} rows={1}>
            {here.length ? <ul>{here.map((b) => <OnFile key={b.club_id + b.currency} balance={b} many={here.length > 1} />)}</ul> : <Nothing>Someone else pays for you.</Nothing>}
          </Part>}
          {has.length > 0 && <Part title="Credit"><ul>{has.map((b) => <Row key={b.club_id + b.currency} title={money(-b.owes_minor, b.currency)} text={b.club} />)}</ul></Part>}
        </div>
      </div>
    </>
  );
}
