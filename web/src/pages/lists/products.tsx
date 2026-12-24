import { useState } from "react";
import { useClub } from "../../club";
import { count, date, many, money } from "../../format";
import { useMay } from "../../session";
import { type Chosen, type Col, DateField, Field, type FilterField, Group, LinkButton, ListPage, Many, type View } from "../../ui";
import { club, options, useCurrency } from "./people";

type Plan = { id: string; name: string; number: string | null; amount_minor: number; currency: string; every: "monthly" | "yearly" | "once"; where: string; members: number; billed_minor: number; changes_on: string | null; next_minor: number | null; joining_minor: number; state: string };
const per = { monthly: "a month", yearly: "a year", once: "once" };
// The question is what it costs and where, then how much hangs on it.
const planColumns: Col<Plan>[] = [
  { key: "price", name: "Price", width: 110, right: true, sort: "price", cell: (r) => <b>{money(r.amount_minor, r.currency)}</b>, phone: "right" },
  { key: "per", name: "Per", width: 90, cell: (r) => per[r.every], phone: "below" },
  { key: "where", name: "Where", width: 230, cell: (r) => r.where, phone: "below" },
  { key: "members", name: "Members", width: 100, right: true, sort: "members", cell: (r) => count(r.members) },
  { key: "billed", name: "Billed a month", width: 150, right: true, sort: "billed", sum: "billed_minor", cell: (r) => money(r.billed_minor, r.currency, true) },
  { key: "next", name: "Next price", width: 190, sort: "changes_on", cell: (r) => r.changes_on && `${money(r.next_minor!, r.currency)} on ${date(r.changes_on)}` },
  { key: "joining", name: "Joining fee", width: 110, right: true, cell: (r) => (r.joining_minor ? money(r.joining_minor, r.currency) : null) },
  { key: "state", name: "Not sold", width: 100, cell: (r) => (r.state === "live" ? null : "Draft") },
];
const planViews: View[] = [{ id: "all", name: "All" }, { id: "changing", name: "New price coming", where: ["changes_on:empty:no"], sort: "changes_on" }, { id: "draft", name: "Drafts", where: ["state:any:draft"] }];

/** What the organization sells, with its price. */
export function ProductList() {
  const write = useMay("content.write"), currency = useCurrency();
  const [doing, setDoing] = useState<Chosen<Plan>>();
  const fields: FilterField[] = [club, { key: "price", name: `Price, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) }, { key: "every", name: "Per", kind: "choice", options: options({ monthly: "A month", yearly: "A year", once: "Once" }) }, { key: "members", name: "Members", kind: "number" }];
  return (
    <>
      <ListPage<Plan>
        list="plans" title="Products" noun={["product", "products"]} hint="Name, number or club" sort="name" first={{ name: "Name", width: 240, sort: "name", cell: (r) => r.name, also: (r) => r.number }} columns={planColumns} views={planViews} fields={fields} to={(r) => `/plans/plan/${r.id}`}
        actions={write && <LinkButton kind="main" to="/plans/plan/new">New product</LinkButton>} bulk={write ? [{ name: "Change the price", action: "plans.price", key: "p", run: setDoing }] : undefined}
        empty={{ title: "Nothing is sold yet", children: "A product is a membership, a pack of visits or a service, with its price." }}
      />
      {doing && <NewPrice what={doing} onClose={() => setDoing(undefined)} />}
    </>
  );
}

const start = (today: string) => { const d = new Date(`${today}T12:00:00Z`); d.setUTCMonth(d.getUTCMonth() + 2, 1); return d.toISOString().slice(0, 10); };
/** A new price for some products from a day on. Each line shows the price now and then. */
function NewPrice({ what, onClose }: { what: Chosen<Plan>; onClose: () => void }) {
  const { club: at } = useClub();
  const [percent, setPercent] = useState("5"), [from, setFrom] = useState<string | null>(start(new Date().toISOString().slice(0, 10)));
  const by = Number(percent.replace(",", ".")), next = (r: Plan) => Math.round((r.amount_minor * (1 + by / 100)) / 100) * 100;
  return (
    <Many
      title="Change the price" list="plans" action="plans.price" set={{ percent: by, from, club_id: at?.id }} what={what} noun={["product", "products"]} ready={by > -100 && by !== 0 && Boolean(from)} button={(n) => `Plan ${many(n, "new price")}`} done="Planned. It waits for a second person under Approvals." onClose={onClose}
      row={(r) => <><b>{r.name}</b><span>{r.where}</span><span><del>{money(r.amount_minor, r.currency)}</del> {Number.isFinite(by) && money(next(r), r.currency)}</span></>}
    >
      <Group>
        <Field label="Raise by percent" inputMode="decimal" className="short" value={percent} onChange={(e) => setPercent(e.target.value.replace(/[^\d.,-]/g, ""))} hint="Rounded to whole amounts." />
        <DateField label="From" value={from} onChange={setFrom} />
      </Group>
    </Many>
  );
}
