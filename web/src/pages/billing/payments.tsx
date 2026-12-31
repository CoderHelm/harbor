import { useEffect, useMemo, useState } from "react";
import { Navigate, useSearchParams } from "react-router";
import type { Schemas } from "../../api";
import { useClub } from "../../club";
import { date, dayIn, dayOf, money, soon } from "../../format";
import { type Col, type FilterField, ListPage, type View } from "../../ui";
import { club, options, useColumns, useCurrency } from "../lists/shared";
import { PaymentPanel } from "./payment";
import { how, paymentWord } from "./shared";

type Payment = Schemas["PaymentRow"];
type Clubs = ReturnType<typeof useClub>["clubs"];
const ways: Record<string, string> = Object.fromEntries(["card", "bank", "cash", "check", "wire"].map((w) => [w, how[w]!]));
const statuses: Record<string, string> = { paid: "Paid", declined: "Declined", open: "Without an answer", refunded: "Refunded", taken_back: "Disputed or taken back", look: "To look at" };

/** Most are paid, so that is said quietly. */
const Standing = ({ row: p }: { row: Payment }) => <span className={p.standing === "paid" ? "quiet" : p.standing === "declined" ? "late" : "stands"}>{paymentWord[p.standing] ?? p.standing}</span>;
/** What happened in a few words. The panel has the whole sentence. */
const Short = ({ row: p }: { row: Payment }) => <span className={p.look && p.standing === "paid" ? "stands" : undefined} title={p.look ?? p.decline_text ?? undefined}>{p.in_short}</span>;
function columnsOf(clubs: Clubs, view: string | null): Col<Payment>[] {
  const its = (id: string) => clubs.find((c) => c.id === id), day = (p: Payment) => { const zone = its(p.club_id)?.time_zone; return zone ? dayIn(p.created_at, zone) : dayOf(p.created_at); };
  // A phone has the reason where it counts, and no status where it is the same in every row.
  const why = view === "look" || view === "declined";
  return [
    { key: "club", name: "Club", width: 190, spare: 5, cell: (p) => its(p.club_id)?.name },
    { key: "on", name: "Date", width: 130, sort: "on", cell: (p) => date(day(p)), phone: "below", small: (p) => <span className="whole">{soon(day(p))}</span> },
    { key: "how", name: "Paid with", width: 180, spare: 4, cell: (p) => p.label ?? how[p.how] },
    { key: "reference", name: "Reference", width: 170, spare: 2, cell: (p) => <span title={p.reference ?? p.provider_ref ?? undefined}>{p.reference ?? p.provider_ref}</span> },
    { key: "status", name: "Status", width: 150, whole: true, cell: (p) => <Standing row={p} />, small: (p) => <span className="whole"><Standing row={p} /></span>, phone: view === "declined" ? undefined : "below" },
    { key: "why", name: "What happened", width: 200, spare: view === "look" ? 6 : 1, held: (p) => p.in_short, cell: (p) => <Short row={p} />, phone: why ? "below" : undefined },
    { key: "refunded", name: "Refunded", width: 120, right: true, off: true, cell: (p) => (p.refunded_minor > 0 ? money(p.refunded_minor, p.currency) : null) },
    { key: "amount", name: "Amount", width: 130, right: true, cell: (p) => money(p.taken_minor ?? p.amount_minor, p.currency), phone: "right" },
  ];
}
const views: View[] = [
  { id: "all", name: "All" }, { id: "paid", name: "Paid", where: ["status:any:paid"] }, { id: "declined", name: "Declined", where: ["status:any:declined"] },
  { id: "open", name: "Without an answer", where: ["status:any:open"] }, { id: "look", name: "To look at", where: ["status:any:look"], sort: "-paid_twice,-on" },
];

/** Every payment, the newest first. */
export function Payments() {
  const [params, setParams] = useSearchParams(), { clubs } = useClub(), currency = useCurrency(), before = params.get("state");
  // A link can open a payment and ask for a refund of it. That goes for this one only, and once.
  const [asked, setAsked] = useState({ id: params.get("open"), refund: Number(params.get("refund")) || undefined });
  useEffect(() => { if (params.has("refund")) setParams((p) => { p.delete("refund"); return p; }, { replace: true }); }, []);
  const view = params.has("own") ? params.getAll("where").find((w) => w.startsWith("status:any:"))?.slice(11) ?? null : params.get("view"), all = useMemo(() => columnsOf(clubs, view), [clubs, view]);
  const columns = useColumns(all);
  if (before) return <Navigate to={`/payments?view=${before}`} replace />;
  const fields: FilterField[] = [
    { key: "status", name: "Status", kind: "choice", options: options(statuses) }, club, { key: "how", name: "Paid with", kind: "choice", options: options(ways) },
    { key: "on", name: "Date", kind: "day" }, { key: "amount", name: `Amount, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) },
  ];
  const panel = (id: string, close: () => void, row?: Payment) => (
    <PaymentPanel key={id} id={id} row={row} beside refund={asked.id === id ? asked.refund : undefined} onClose={() => { setAsked({ id: null, refund: undefined }); close(); }} />
  );
  return (
    <ListPage<Payment>
      list="payments" title="Payments" noun={["payment", "payments"]} hint="Name, amount, day, card or reference" sort="-on" first={{ name: "Payer", width: 210, cell: (p) => p.payer ?? "Unknown" }} columns={columns} views={views} tabs={5} fields={fields} to={(p) => `/payments?open=${p.id}`} jump
      empty={{ title: "No payments yet", children: "The first one shows here once a bill is paid." }}
      panel={(p, close) => panel(p.id, close, p)} elsewhere={panel}
    />
  );
}
