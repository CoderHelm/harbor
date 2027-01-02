import { useQuery } from "@tanstack/react-query";
import { useParams } from "react-router";
import { Failure } from "../../api";
import { money } from "../../format";
import { Failed } from "../../ui";
import { call, date, dayAt, said } from "./data";
import { Back, Fact, Nothing, Part, Row, Waits } from "./parts";
import { PayButton } from "./pay";
import { Due } from "./receipts";

type Its = {
  id: string; number: string; date: string; due_on: string; club_id: string; club: string; time_zone: string; currency: string; total_minor: number; tax_minor: number; open_minor: number; /** The place it is for has ended, and the club has not said yet what is owed. */ undecided?: boolean;
  taxes: { name: string; rate_ppm: number; tax_minor: number }[];
  lines: { what: string; detail: string | null; person: string | null; amount_minor: number }[];
  put: { kind: string; how: string | null; label: string | null; at: string; amount_minor: number }[];
};
const kinds: Record<string, string> = {
  payment: "Payment", credit: "Your credit", balance: "Paid ahead", gift_card: "Gift card", refund: "Refund", dispute: "Taken back by the bank", to_credit: "Kept as credit", write_off: "Taken off by the club", taken_off: "Taken off by the club",
};
/** What pays a bill. Anything else takes a sum back, or off the bill. */
const pays = ["payment", "credit", "balance", "gift_card"];
const hows: Record<string, string> = { cash: "Cash", check: "Check", wire: "Bank transfer" };

/** What became of a bill that has nothing open. */
function closed(b: Its) {
  const last = (which: (p: Its["put"][number]) => boolean) => { const p = b.put.findLast(which); return p && date(dayAt(p.at, b.time_zone)); };
  const paid = last((p) => pays.includes(p.kind) && p.amount_minor > 0), off = last((p) => ["write_off", "taken_off"].includes(p.kind));
  return paid ? `Paid on ${paid}` : b.total_minor > 0 && off ? `Taken off by the club on ${off}` : "Nothing to pay";
}

const percent = (ppm: number) => `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 4 }).format(ppm / 10_000)}%`;

/** One bill: what it is for and for whom, what was paid with what, and what is still open. Paid, it is the receipt. */
export function Bill() {
  const { id } = useParams(), asked = useQuery({ queryKey: ["my", "bill", id], queryFn: () => call<Its>(`/receipts/${id}`), retry: false }), b = asked.data;
  const gone = asked.error instanceof Failure && [404, 422].includes(asked.error.status);
  return (
    <>
      <Back to="/my/bills">Bills</Back>
      <h1 tabIndex={-1}>{b ? `Bill ${b.number}` : "Bill"}</h1>
      {gone ? <Nothing>There is no such bill.</Nothing> : asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : !b ? <Waits rows={4} /> : <One b={b} />}
    </>
  );
}

function One({ b }: { b: Its }) {
  const sum = (minor: number) => money(minor, b.currency);
  return (
    <>
      <p className="m-note">{date(b.date)}, {b.club}</p>
      <div className="m-two">
        <div>
          <div className="m-sums">{b.undecided ? <><h2>Nothing to pay yet</h2><p className="m-note">The club is still working out what you owe for this.</p></> : b.open_minor > 0
            ? <section className="m-pay"><div><h2>{sum(b.open_minor)} to pay</h2><p className="m-note"><Due on={b.due_on} zone={b.time_zone} /></p></div><PayButton bill={{ club_id: b.club_id, invoice_id: b.id, currency: b.currency, amount_minor: b.open_minor }} /></section>
            : <h2 className="m-paid">{closed(b)}</h2>}</div>
          <Part title="What it is for">
            <ul>{b.lines.map((l, n) => <Row key={n} title={l.what} text={said(l.person && `For ${l.person}`, l.detail)} end={<b>{sum(l.amount_minor)}</b>} />)}</ul>
            <dl className="m-dl"><Fact name="Total">{sum(b.total_minor)}</Fact>
              {b.taxes.length > 1 ? b.taxes.map((t, n) => <Fact key={n} name={`Includes ${t.name}, ${percent(t.rate_ppm)}`}>{sum(t.tax_minor)}</Fact>) : b.tax_minor > 0 && <Fact name="Includes tax">{sum(b.tax_minor)}</Fact>}
            </dl>
          </Part>
        </div>
        <aside>
          <Part title="Paid">
            {b.put.length ? <ul>{b.put.map((p, n) => <Row key={n} title={(p.kind === "payment" && (p.label ?? hows[p.how ?? ""])) || kinds[p.kind] || "Payment"} text={date(dayAt(p.at, b.time_zone))} end={<b>{sum(p.amount_minor)}</b>} />)}</ul> : <Nothing>Nothing yet.</Nothing>}
          </Part>
        </aside>
      </div>
    </>
  );
}
