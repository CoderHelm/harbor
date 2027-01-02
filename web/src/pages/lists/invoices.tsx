import { Link, Navigate, useSearchParams } from "react-router";
import type { Schemas } from "../../api";
import { date, many, money } from "../../format";
import { type Col, type FilterField, ListPage, type View } from "../../ui";
import { club, options, useColumns, useCurrency } from "./shared";

type Invoice = Schemas["ListedInvoice"];
const statuses: Record<string, string> = { open: "Not due yet", overdue: "Overdue", paid: "Paid", written_off: "Written off", credited: "Taken back", credit_note: "Credit note" };

/** Most are paid, so that is said quietly. An overdue one says for how long, which is what one asks next, and one that was written off what was paid of it. */
function Standing({ row: r }: { row: Invoice }) {
  if (r.undecided_since) return <span className="stands">Place ended {date(r.undecided_since)}</span>;
  if (r.status === "overdue") return <span className="late">{many(r.late_days, "day")} overdue</span>;
  if (r.status === "written_off") return <span className="quiet">{statuses.written_off}{r.paid_minor > 0 && `, ${money(r.paid_minor, r.currency)} paid`}</span>;
  return r.status === "open" ? <span className="stands">{statuses.open}</span> : <span className="quiet">{statuses[r.status]}</span>;
}
const payerPage = (r: Invoice) => (r.person_id ? `/members/${r.person_id}/payments` : r.company_id ? `/companies/${r.company_id}` : null);
const all: Col<Invoice>[] = [
  { key: "payer", name: "Billed to", width: 220, cell: (r) => { const to = payerPage(r); return to ? <Link className="who" to={to}>{r.payer}</Link> : r.payer; }, phone: "below", small: (r) => r.payer },
  { key: "club", name: "Club", width: 210, cell: (r) => r.club },
  { key: "status", name: "Status", width: 210, cell: (r) => <Standing row={r} />, phone: "below" },
  { key: "open", name: "Not paid", width: 130, right: true, sort: "open", cell: (r) => (r.open_minor > 0 ? money(r.open_minor, r.currency) : null) },
  { key: "total", name: "Total", width: 130, right: true, cell: (r) => money(r.total_minor, r.currency), phone: "right" },
  { key: "due_on", name: "Due", width: 130, sort: "due_on", off: true, cell: (r) => date(r.due_on) },
  { key: "issued_on", name: "Date", width: 130, sort: "issued_on", cell: (r) => date(r.issued_on) },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "open", name: "Not paid", empty: "No unpaid invoices", where: ["status:any:open,overdue"], sort: "due_on", without: ["issued_on"] }, { id: "overdue", name: "Overdue", empty: "No overdue invoices", where: ["status:any:overdue"], sort: "due_on", without: ["issued_on"] },
  { id: "undecided", name: "Ended, not decided", empty: "No ended places to decide on", where: ["undecided:is:yes"], sort: "issued_on" },
  { id: "paid", name: "Paid", where: ["status:any:paid"], without: ["status", "open"] }, { id: "written_off", name: "Written off", where: ["status:any:written_off"], without: ["open"] }, { id: "credit_notes", name: "Credit notes", where: ["status:any:credit_note"], without: ["status", "open"], later: true },
];

/** Every invoice and credit note. */
export function Invoices() {
  const [params] = useSearchParams(), currency = useCurrency(), columns = useColumns(all), before = params.get("state");
  if (before) return <Navigate to={`/invoices?view=${before}`} replace />;
  const fields: FilterField[] = [
    club, { key: "status", name: "Status", kind: "choice", options: options(statuses) }, { key: "undecided", name: "Ended, not decided", kind: "yes" }, { key: "issued_on", name: "Date", kind: "day" }, { key: "due_on", name: "Due", kind: "day" },
    { key: "open", name: `Not paid, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) }, { key: "total", name: `Total, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) },
  ];
  return (
    <ListPage<Invoice>
      list="invoices" title="Invoices" noun={["invoice", "invoices"]} hint="Number, member or company" sort="-issued_on" first={{ name: "Number", width: 150, cell: (r) => r.number }} columns={columns} views={views} fields={fields} adds={(where) => (where.includes("status:any:paid") ? ", total:" : ", not paid:")} to={(r) => `/invoices/${r.id}`}
      empty={{ title: "No invoices yet", children: "A billing run makes them." }}
    />
  );
}
