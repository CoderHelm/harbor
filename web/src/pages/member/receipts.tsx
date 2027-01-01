import { useInfiniteQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import type { Schemas } from "../../api";
import { date, money } from "../../format";
import { More } from "../../ui";
import { call } from "./data";
import { Nothing, Part, Row } from "./parts";

const words: Record<string, string> = { open: "To pay", refunded: "Refunded", part_refunded: "Partly refunded" };

export const useReceipts = () => useInfiniteQuery({
  queryKey: ["my", "bills"], initialPageParam: "", getNextPageParam: (p: Schemas["ReceiptPage"]) => p.next ?? undefined,
  queryFn: ({ pageParam }) => call<Schemas["ReceiptPage"]>(`/receipts?limit=20${pageParam && `&after=${pageParam}`}`),
});

/** What was billed, newest first. */
export function Receipts({ few }: { /** Only the last ones, with a way to all of them. */ few?: boolean }) {
  const bills = useReceipts();
  const all = bills.data?.pages.flatMap((p) => p.receipts) ?? [], listed = few ? all.slice(0, 4) : all;
  return (
    <Part title={few ? "Receipts" : "Bills and receipts"} asked={bills} rows={few ? 4 : 6} end={few && <Link className="m-more" to="/my/bills">All receipts</Link>}>
      {listed.length ? <ul className="m-list">{listed.map((r) => <Row key={r.id} to={`/my/bills/${r.id}`} title={r.what} text={[date(r.date), r.number, words[r.state]].filter(Boolean).join(", ")} end={<b className="m-money">{money(r.total.amount_minor, r.total.currency)}</b>} />)}</ul> : <Nothing>No bills yet.</Nothing>}
      {!few && bills.hasNextPage && <More busy={bills.isFetchingNextPage} load={() => bills.fetchNextPage()} />}
    </Part>
  );
}
