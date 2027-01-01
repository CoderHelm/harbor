import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { date, money } from "../../format";
import { Button, Failed, More } from "../../ui";
import { call, useBalance } from "./data";
import { Nothing, Part, Row, Waits } from "./parts";
import { CardSheet, everything, PayButton } from "./pay";

type Balance = Schemas["Balance"];
type Due = Balance & { owes_minor: number };
const is = (b: Balance): b is Due => typeof b.owes_minor === "number";
/** What is to pay here. A balance another system keeps has no number. */
export const due = (all?: Balance[]) => (all ?? []).filter(is).filter((b) => b.owes_minor > 0);
const words: Record<string, string> = { open: "To pay", refunded: "Refunded", part_refunded: "Partly refunded" };

function OnFile({ balance: b, many }: { balance: Balance; many: boolean }) {
  const [open, setOpen] = useState(false);
  const text = [b.pays_with_expires_on && `Expires ${date(b.pays_with_expires_on)}`, many && b.club].filter(Boolean).join(", ");
  return <><Row title={b.pays_with ?? "No card on file"} text={text} end={<Button aria-label={b.pays_with ? `Change ${b.pays_with}` : "Add a card"} onClick={() => setOpen(true)}>{b.pays_with ? "Change" : "Add"}</Button>} />{open && <CardSheet balance={b} onClose={() => setOpen(false)} />}</>;
}

export function Bills() {
  const go = useNavigate(), balance = useBalance(), owes = due(balance.data), has = (balance.data ?? []).filter(is).filter((b) => b.owes_minor < 0);
  const there = balance.data?.filter((b) => b.kept_elsewhere) ?? [], here = balance.data?.filter((b) => !b.kept_elsewhere) ?? [];
  const bills = useInfiniteQuery({
    queryKey: ["my", "bills"], initialPageParam: "", getNextPageParam: (p: Schemas["ReceiptPage"]) => p.next ?? undefined,
    queryFn: ({ pageParam }) => call<Schemas["ReceiptPage"]>(`/receipts?limit=20${pageParam && `&after=${pageParam}`}`),
  });
  const listed = bills.data?.pages.flatMap((p) => p.receipts) ?? [];
  return (
    <>
      <h1 tabIndex={-1}>Bills</h1>
      {balance.error ? <Failed error={balance.error} again={() => balance.refetch()} /> : balance.isPending ? <Waits rows={1} tall />
        : owes.length ? owes.map((b) => <section key={b.club_id + b.currency} className="m-due"><div><h2>To pay</h2><p className="m-sum">{money(b.owes_minor, b.currency)}</p><p className="quiet">{b.club}</p></div><PayButton bill={everything(b)} main /></section>)
          : here.length > 0 || !there.length ? <p className="m-paid">Everything is paid.</p> : null}
      {there.map((b) => <p key={b.club_id + b.currency} className="m-paid">Ask {b.club} what you owe and which card is on file.</p>)}
      <div className="m-cols">
        <Part title="Bills and receipts" asked={bills} rows={5}>
          {listed.length ? <ul>{listed.map((r) => <Row key={r.id} onOpen={() => go(`/my/bills/${r.id}`)} title={r.what} text={[date(r.date), r.number, words[r.state]].filter(Boolean).join(", ")} end={<b className="m-money">{money(r.total.amount_minor, r.total.currency)}</b>} />)}</ul> : <Nothing>No bills yet.</Nothing>}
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
