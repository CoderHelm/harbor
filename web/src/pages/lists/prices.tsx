import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useParams } from "react-router";
import { read } from "../../api";
import { count, date, every, many, money, soon } from "../../format";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { Button, type Col, Failed, type FilterField, ListPage, Loading, Panel, type View } from "../../ui";
import { newOne, useAddress, useKinds } from "../content/data";
import { New } from "../content/dialogs";
import { useNewMemberPrices } from "../content/new-members";
import { AllPrices } from "./records";
import { club, useColumns, useCurrency } from "./shared";

/** Something that is sold, and what it costs. */
type Priced = { id: string; kind: string; name: string; where: string; every: string | null; lowest_minor: number | null; highest_minor: number | null; currency: string | null; currencies: number; prices: number; clubs: number; missing: number; next_on: string | null };
type At = { club_id: string; club: string; price_id: string | null; amount_minor: number | null; currency: string; starts_on: string | null; ends_on: string | null };

const amount = (minor: number | null, r: Priced) => (minor === null || !r.currency ? (r.currencies > 1 ? `${r.currencies} currencies` : null) : `${money(minor, r.currency)}${r.every && r.every !== "once" ? ` ${every[r.every] ?? ""}` : ""}`);
const columns: Col<Priced>[] = [
  { key: "club", name: "Sold at", width: 170, sort: "club", cell: (r) => r.where, phone: "below" },
  { key: "lowest", name: "Lowest", width: 155, right: true, sort: "lowest", cell: (r) => amount(r.lowest_minor, r), phone: "right" },
  { key: "highest", name: "Highest", width: 155, right: true, sort: "highest", cell: (r) => amount(r.highest_minor, r) },
  { key: "prices", name: "Prices", width: 85, right: true, sort: "prices", cell: (r) => count(r.prices) },
  { key: "clubs", name: "Clubs", width: 80, right: true, sort: "clubs", cell: (r) => count(r.clubs) },
  { key: "missing", name: "Clubs without a price", width: 175, right: true, sort: "missing", cell: (r) => (r.missing ? <span className="problem">{count(r.missing)}</span> : "0"), phone: "below", small: (r) => (r.missing ? `${many(r.missing, "club")} without a price` : null) },
  { key: "next_on", name: "Next change", width: 130, sort: "next_on", cell: (r) => r.next_on && soon(r.next_on) },
];
const views: View[] = [{ id: "products", name: "By product" }, { id: "missing", name: "Without a price", empty: "No prices are missing", where: ["missing:over:0"], sort: "-missing,name", order: ["club", "missing", "lowest", "highest", "clubs", "next_on", "prices"] }, { id: "changing", name: "Changing soon", empty: "No price changes are planned", where: ["next_on:empty:no"], sort: "next_on,name" }];
const besides = [{ name: "All prices", to: "/prices/all" }];

export function Prices() {
  const { kind } = useParams();
  return kind ? <AllPrices /> : <ByProduct />;
}

function ByProduct() {
  const writes = useMay("content.write"), scope = useScope(), currency = useCurrency(), after = useNewMemberPrices(scope.clubs.length === 1 ? scope.clubs[0]!.id : undefined), kinds = useKinds().data, price = kinds?.find((k) => k.code === "price");
  const [adding, setAdding] = useState<Record<string, unknown>>();
  const words = new Map(kinds?.map((k) => [k.code, k.name]));
  const say = (m: number) => money(m, currency);
  const fields: FilterField[] = [club, { key: "kind", name: "Type", kind: "choice", options: ["plan", "pack", "service", "fee", "retail"].map((value) => ({ value, name: words.get(value) ?? value })) }, { key: "lowest", name: `Lowest, in ${currency}`, kind: "money", currency, say }, { key: "highest", name: `Highest, in ${currency}`, kind: "money", currency, say }, { key: "missing", name: "Clubs without a price", kind: "number" }, { key: "next_on", name: "Next change", kind: "day" }];
  const all = useColumns<Priced>([{ key: "kind", name: "Type", width: 130, off: true, sort: "kind", cell: (r) => words.get(r.kind) }, ...columns]);
  return (
    <>
      <ListPage<Priced>
        list="prices" title="Prices" noun={["product", "products"]} hint="Product" sort="name,club" first={{ name: "Product", width: 220, sort: "name", cell: (r) => r.name || "Unnamed" }} columns={all} views={views} besides={after?.total && !after.done ? [...besides, { name: "New members", to: after.page, waits: after.total - after.published }] : besides} fields={fields}
        to={(r) => `/prices?open=${r.id}`} actions={writes && price && <Button kind="main" onClick={() => setAdding({})}>{newOne(price)}</Button>} empty={{ title: "Nothing is sold yet", children: "Add a plan or another product first." }}
        panel={(r, close) => <Panel key={r.id} title={r.name} about={`${words.get(r.kind) ?? "Product"}, ${r.where}`} follows onClose={close} foot={writes && <Button onClick={() => setAdding({ product: r.id })}>New price for {r.name}</Button>}><AtClubs of={r} onAdd={writes ? (at) => setAdding({ product: r.id, clubs: [at] }) : undefined} /></Panel>}
      />
      {adding && price && <New kind={price} start={scope.clubs.length === 1 && !adding.clubs ? { ...adding, clubs: [scope.clubs[0]!.id] } : adding} onClose={() => setAdding(undefined)} />}
    </>
  );
}

/** What it costs at each club. Those without a price stand on top. */
function AtClubs({ of: r, onAdd }: { of: Priced; onAdd?: (club: string) => void }) {
  const [words, setWords] = useState(""), scope = useScope(), address = useAddress();
  const q = useQuery({ queryKey: ["content", "prices", r.id], queryFn: () => read<At[]>(`/v1/content/${r.id}/prices`), staleTime: 30_000 });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  const here = q.data.filter((c) => scope.kind === "all" || scope.clubs.some((x) => x.id === c.club_id));
  const fits = here.filter((c) => words.toLowerCase().split(/\s+/).every((w) => c.club.toLowerCase().includes(w)));
  return (
    <div className="at-clubs">
      {here.length > 8 && <input type="search" aria-label="Find a club" placeholder="Find a club" value={words} onChange={(e) => setWords(e.target.value)} autoComplete="off" spellCheck={false} />}
      <p className="quiet" role="status">{words ? `${count(fits.length)} of ${many(here.length, "club")}` : many(here.length, "club")}</p>
      <ul>
        {fits.map((c) => {
          const dates = c.ends_on ? `Until ${date(c.ends_on)}` : c.starts_on && `Since ${date(c.starts_on)}`;
          return <li key={c.club_id}><span>{c.club}{dates && <small>{dates}</small>}</span>{c.price_id && c.amount_minor !== null ? <Link className="link" to={address("price", c.price_id)}>{money(c.amount_minor, c.currency)}</Link> : <span><span className="problem">No price</span>{onAdd && <button type="button" className="link" aria-label={`Add a price for ${c.club}`} onClick={() => onAdd(c.club_id)}>Add</button>}</span>}</li>;
        })}
      </ul>
    </div>
  );
}
