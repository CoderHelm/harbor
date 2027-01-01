import { useInfiniteQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { money } from "../../format";
import { More } from "../../ui";
import { call, date, dayAt, longDay, type Receipt, said, useVisit } from "./data";
import { Nothing, Part, Row } from "./parts";

/** The day a bill has to be paid by, and in red once that is over. */
export function Due({ on, zone }: { on?: string; zone: string }) {
  if (!on) return null;
  const today = dayAt(Date.now(), zone), day = on.slice(0, 4) === today.slice(0, 4) || on > today ? longDay(on) : date(on);
  return on < today ? <span className="m-red">Overdue since {day}</span> : <>Due {on === today ? "today" : day}</>;
}

/** How a bill stands. One that is paid says so, so that it is never taken for one that waits. */
function Stands({ r, zone }: { r: Receipt; zone: string }) {
  if (r.state === "open") return <Due on={r.due_on} zone={zone} />;
  if (r.state === "refunded") return <>Refunded</>;
  return <>{said(`Paid ${date(r.paid_on ?? r.date)}`, r.state === "part_refunded" && "partly refunded")}</>;
}

export const useReceipts = () => useInfiniteQuery({
  queryKey: ["my", "bills"], initialPageParam: "", getNextPageParam: (p: { next?: string | null }) => p.next ?? undefined,
  queryFn: ({ pageParam }) => call<{ receipts: Receipt[]; next?: string | null }>(`/receipts?limit=20${pageParam && `&after=${pageParam}`}`),
});

/** What was billed, newest first. */
export function Receipts({ few }: { /** Only the last ones, with a way to all of them. */ few?: boolean }) {
  const bills = useReceipts(), zone = useVisit().data!.club.time_zone;
  const all = bills.data?.pages.flatMap((p) => p.receipts) ?? [], listed = few ? all.slice(0, 4) : all;
  return (
    <Part title={few ? "Last bills" : "All bills"} asked={bills} rows={few ? 4 : 6} end={few && <Link className="m-word" to="/my/bills">All</Link>}>
      {listed.length ? <ul>{listed.map((r) => <Row key={r.id} to={`/my/bills/${r.id}`} title={r.what} text={<Stands r={r} zone={zone} />} end={<b>{money(r.total.amount_minor, r.total.currency)}</b>} />)}</ul> : <Nothing>No bills yet.</Nothing>}
      {!few && bills.hasNextPage && <More busy={bills.isFetchingNextPage} load={() => bills.fetchNextPage()} />}
    </Part>
  );
}
