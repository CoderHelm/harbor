import { useMutation, useQuery } from "@tanstack/react-query";
import { useParams } from "react-router";
import { Failure } from "../../api";
import { money } from "../../format";
import { Failed } from "../../ui";
import { call, date, dayAt, said, save } from "./data";
import { isolated } from "./isolated";
import { Back, Fact, Goes, Nothing, Part, Row, Waits } from "./parts";
import { PayButton } from "./pay";
import { Due } from "./receipts";

type Its = {
  id: string; number: string; date: string; due_on: string; club_id: string; club: string; time_zone: string; currency: string; total_minor: number; tax_minor: number; open_minor: number;
  taxes: { name: string; rate_ppm: number; base_minor: number; tax_minor: number }[];
  lines: { what: string; detail: string | null; person: string | null; amount_minor: number }[];
  put: { kind: string; how: string | null; label: string | null; at: string; amount_minor: number }[];
};
const kinds: Record<string, string> = {
  payment: "Payment", credit: "Your credit", balance: "Paid ahead", gift_card: "Gift card", refund: "Refund", refund_owed: "Given back, to pay again", dispute: "Payment returned", to_credit: "Kept as credit", write_off: "Taken off by the club", taken_off: "Taken off by the club",
};
/** The same when the sum goes the other way. */
const turned: Record<string, string> = { dispute: "Payment came after all", to_credit: "Taken from your credit" };
/** What pays a bill. Anything else takes a sum back, or off the bill. */
const pays = ["payment", "credit", "balance", "gift_card"];
const hows: Record<string, string> = { cash: "Cash", check: "Check", wire: "Bank transfer" };

/** What was paid on it, what of that stayed, what was given back, and what the club took off. */
function became(b: Its) {
  const of = (which: (p: Its["put"][number]) => boolean) => { const all = b.put.filter(which), last = all.at(-1); return last && { sum: all.reduce((s, p) => s + p.amount_minor, 0), on: date(dayAt(last.at, b.time_zone)) }; };
  const off = ["write_off", "taken_off"];
  return { paid: of((p) => pays.includes(p.kind) && p.amount_minor > 0), stayed: b.put.reduce((s, p) => s + (off.includes(p.kind) ? 0 : p.amount_minor), 0), back: of((p) => p.kind === "refund"), off: of((p) => off.includes(p.kind)) };
}

/** What became of a bill that has nothing open. Where a part was taken off, it never says that all of it was paid. */
function closed(b: Its) {
  const { paid, stayed, back, off } = became(b);
  if (paid && back && stayed <= 0) return `Given back on ${back.on}`;
  return paid && off && stayed > 0 ? `${money(stayed, b.currency)} paid, ${money(off.sum, b.currency)} taken off` : paid && stayed > 0 ? `Paid on ${paid.on}` : b.total_minor > 0 && off ? `Taken off by the club on ${off.on}` : "Nothing to pay";
}

/** The server names the file by what the bill is now. */
function SaveButton({ b }: { b: Its }) {
  const go = useMutation({ mutationFn: () => save(`/receipts/${b.id}/file`) });
  return <Goes busy={go.isPending} error={go.error} go={() => go.mutate()}>Save as PDF</Goes>;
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
  const sum = (minor: number) => money(minor, b.currency), { paid, off } = became(b);
  return (
    <>
      <p className="m-note">{date(b.date)}, {isolated(b.club)}</p>
      <div className="m-two">
        <div>
          <div className="m-sums">{b.open_minor > 0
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
          <Part title={paid && off ? "Paid and taken off" : off ? "Taken off" : "Paid"}>
            {b.put.length ? <ul>{b.put.map((p, n) => <Row key={n} title={(p.kind === "payment" && (p.label ?? hows[p.how ?? ""])) || (p.amount_minor > 0 && turned[p.kind]) || kinds[p.kind] || "Payment"} text={date(dayAt(p.at, b.time_zone))} end={<b>{sum(p.amount_minor)}</b>} />)}</ul> : <Nothing>Nothing yet.</Nothing>}
          </Part>
          <SaveButton b={b} />
        </aside>
      </div>
    </>
  );
}
