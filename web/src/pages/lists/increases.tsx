import { useState } from "react";
import type { Schemas } from "../../api";
import { count, date, every, money } from "../../format";
import { useMay } from "../../session";
import { Button, type Col, type FilterField, ListPage, type View } from "../../ui";
import { how, MadeOn, New, standings } from "../memberships/increases";
import { club, options, plan, useColumns } from "./shared";

type Increase = Schemas["ListedIncrease"];

const all: Col<Increase>[] = [
  { key: "club", name: "Club", width: 170, sort: "club", cell: (r) => r.club ?? "All clubs", phone: "below" },
  { key: "how", name: "Increase", width: 150, cell: how },
  { key: "effective_on", name: "From", width: 120, sort: "effective_on", cell: (r) => date(r.effective_on), phone: "right" },
  { key: "status", name: "Status", width: 140, cell: (r) => <span className={["draft", "stands_still"].includes(r.status) ? "stands" : undefined}>{standings[r.status] ?? r.status}</span>, phone: "below" },
  { key: "members", name: "Members", width: 100, right: true, cell: (r) => count(r.waiting + r.done) },
  { key: "more", name: "More in all", width: 150, right: true, spare: 3, cell: (r) => r.currency && `${money(r.more_minor, r.currency)} ${every[r.cadence] ?? ""}`.trim() },
  { key: "reason", name: "Reason", width: 180, spare: 1, cell: (r) => r.reason },
  { key: "by", name: "By", width: 140, spare: 2, cell: (r) => r.by },
  { key: "created", name: "Made on", width: 120, off: true, sort: "created", cell: (r) => <MadeOn of={r} /> },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "draft", name: "Not decided", empty: "No price changes to decide on", where: ["status:any:draft"] },
  { id: "planned", name: "Planned", where: ["status:any:scheduling,stands_still,planned"], sort: "effective_on" }, { id: "on", name: "In effect", where: ["status:any:in_effect"], sort: "-effective_on" },
];
const fields: FilterField[] = [{ key: "status", name: "Status", kind: "choice", options: options(standings) }, club, plan, { key: "effective_on", name: "From", kind: "day" }];

/** New prices for everyone on a plan. */
export function Increases() {
  const [adding, setAdding] = useState(false), writes = useMay("memberships.write"), columns = useColumns(all);
  return (
    <>
      <ListPage<Increase>
        list="price-increases" title="Price changes" noun={["price change", "price changes"]} hint="Product, club or reason" sort="-created" first={{ name: "Product", width: 220, sort: "name", cell: (r) => r.plan }} columns={columns} views={views} fields={fields} to={(r) => `/price-increases/${r.id}`}
        actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Add a price increase</Button>} empty={{ title: "No price increases yet", children: "A new price for everyone on a plan. You see who it is for before anything changes." }}
      />
      {adding && <New onClose={() => setAdding(false)} />}
    </>
  );
}
