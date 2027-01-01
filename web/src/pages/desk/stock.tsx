import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, read, type Schemas } from "../../api";
import { count, money } from "../../format";
import { type Answer, find } from "../../lists";
import { useScope } from "../../scope";
import { useEverywhere, useMay } from "../../session";
import { Button, Choose, type Col, Dialog, Effect, Failed, Field, type FilterField, ListPage, Loading, MoneyField, Panel, PickerField, Problem, Section, Tick, toast, type View } from "../../ui";
import { club, Facts, useColumns, useCurrency } from "../lists/shared";
import { Sure, useChange, useWhen } from "./common";
import { Rates, ratesOf, wantedRates } from "./rates";

type Item = Schemas["Shelf"];
type Row = Schemas["ListedItem"];
type Club = Schemas["Club"];
const said: Record<string, string> = { sale: "Sold", return: "Bounced", delivery: "Delivered", recount: "Counted", adjustment: "Changed", transfer: "Moved", write_off: "Written off" };
const isLow = (i: Item) => i.counted && (i.on_hand < 0 || (i.low_at != null && i.on_hand <= i.low_at));

const all: Col<Row>[] = [
  { key: "category", name: "Category", width: 160, sort: "category", cell: ({ item: i }) => i.category, phone: "below" },
  { key: "club", name: "Club", width: 200, cell: (r) => r.club, phone: "below" },
  { key: "barcode", name: "Barcode", width: 170, cell: ({ item: i }) => i.barcodes[0] },
  { key: "price", name: "Price", width: 110, right: true, sort: "price", cell: ({ item: i }) => money(i.price_minor, i.currency) },
  { key: "on_hand", name: "On hand", width: 110, right: true, sort: "on_hand", cell: ({ item: i }) => (!i.counted ? null : isLow(i) ? <Problem>{count(i.on_hand)}</Problem> : count(i.on_hand)), phone: "right", small: ({ item: i }) => (i.counted ? `${count(i.on_hand)} on hand` : "Not counted") },
  { key: "low_at", name: "Low at", width: 100, right: true, cell: ({ item: i }) => i.low_at },
  { key: "missing", name: "Missing", width: 110, right: true, sort: "missing", cell: ({ item: i }) => (i.counted ? count(Math.max(0, (i.low_at ?? 0) - i.on_hand)) : null) },
];
const every: View = { id: "all", name: "All", without: ["missing"] }, low: View = { id: "low", name: "Running low", empty: "No items are running low", where: ["low:is:yes"], sort: "-missing" };

/** What the clubs sell at their desks, and how many each has. Over many clubs the same item stands there once for each, so what runs low comes first. */
export function Stock() {
  const { all: clubs, clubs: chosen } = useScope(), columns = useColumns(all), currency = useCurrency(), [adding, setAdding] = useState(false), sets = useMay("access.manage");
  const fields: FilterField[] = [
    { key: "low", name: "Running low", kind: "yes" }, { key: "on_hand", name: "On hand", kind: "number" }, { key: "price", name: `Price, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) }, { key: "counted", name: "Counted", kind: "yes" }, club,
  ];
  return (
    <>
      <ListPage<Row>
        list="stock" title="Stock" noun={["item", "items"]} hint="Name, category or barcode" sort="name" first={{ name: "Item", width: 240, sort: "name", cell: (r) => r.item.name }} columns={columns} views={chosen.length > 1 ? [low, every] : [every, low]} fields={fields} to={(r) => `/stock?open=${r.id}`}
        actions={sets && <Button kind="main" onClick={() => setAdding(true)}>Add an item</Button>} empty={{ title: "Nothing to sell yet", children: "What the desk sells is listed here, with its price and how many are left." }}
        panel={(r, close) => { const at = clubs.find((c) => c.id === r.item.club_id); return at && <OpenItem key={r.id} row={r} club={at} clubs={clubs} onClose={close} />; }}
      />
      {adding && <AddItem clubs={chosen} onClose={() => setAdding(false)} />}
    </>
  );
}

/** With several clubs in sight it asks first which one sells it. */
function AddItem({ clubs, onClose }: { clubs: Club[]; onClose: () => void }) {
  const [id, setId] = useState(clubs.length === 1 ? clubs[0]!.id : ""), at = clubs.find((c) => c.id === id);
  if (at) return <ItemDialog club={at} onClose={onClose} />;
  return <Dialog title="Add an item" onClose={onClose}><PickerField label="Club" empty="Choose a club" find={find("clubs")} value={[]} onChange={([to = ""]) => setId(to)} /><p className="hint">To sell it at another club later, move some stock there.</p></Dialog>;
}

/** Read again after each change, so its count is the one of now. */
function OpenItem({ row, ...its }: { row: Row; club: Club; clubs: Club[]; onClose: () => void }) {
  const now = useQuery({ queryKey: ["stock", "one", row.id], queryFn: () => read<Answer<Row>>("/v1/stock/page", { where: [`id:any:${row.id}`], limit: 1 }) }).data?.rows[0];
  return <ItemPanel item={(now ?? row).item} {...its} />;
}

function ItemPanel({ item: i, club, clubs, onClose }: { item: Item; club: Club; clubs: Club[]; onClose: () => void }) {
  const [open, setOpen] = useState<"edit" | "count" | "retire">();
  const everywhere = useEverywhere("access.manage"), sets = useMay("access.manage"), counts = useMay("desk.use"), at = useWhen();
  const moves = useQuery({ enabled: counts, queryKey: ["stock", "movements", i.id, club.id, i.on_hand], queryFn: () => ask(api.GET("/v1/stock/{id}/movements", { params: { path: { id: i.id }, query: { club_id: club.id } } })) });
  const retire = useChange((_: null, key) => ask(api.POST("/v1/stock/{id}/retire", { params: { path: { id: i.id } }, headers: key })), { fresh: ["stock", "list"], done: () => { toast(`${i.name} is no longer sold.`); onClose(); } });
  return (
    <Panel title={i.name} about={i.counted ? `${i.on_hand} on hand` : "Not counted"} follows onClose={onClose} foot={<>{counts && i.counted && <Button kind="main" onClick={() => setOpen("count")}>Change the count</Button>}{sets && <Button onClick={() => setOpen("edit")}>Edit</Button>}{everywhere && <Button onClick={() => setOpen("retire")}>Stop selling it</Button>}</>}>
      <Facts rows={[["Price", money(i.price_minor, i.currency)], ["Members pay", i.rates.length > 0 && <>{i.rates.map((r) => <span key={r.plan_id ?? "every"} className="own-line">{money(r.price_minor, i.currency)}{r.plan && ` with ${r.plan}`}</span>)}</>], ["Tax", i.tax_rate ? `${i.tax_rate / 100}%` : "None"], ["Barcodes", i.barcodes.join(", ") || "None"], ["Low stock at", i.counted && (i.low_at ?? "Not set")]]} />
      {counts && i.counted && (
        <Section title="Stock history">
          {moves.error ? <Failed error={moves.error} again={() => moves.refetch()} /> : !moves.data ? <Loading rows={3} /> : !moves.data.length ? <p className="quiet">Nothing yet.</p> : (
            <ul className="lines">{moves.data.map((m) => <li key={m.id}><span><strong>{said[m.kind] ?? m.kind}{m.other_club && ` ${m.quantity < 0 ? "to" : "from"} ${m.other_club}`}</strong><small>{[at(m.created_at, club.time_zone), m.by, m.reason].filter(Boolean).join(", ")}</small></span><b>{m.quantity > 0 ? `+${m.quantity}` : m.quantity}</b></li>)}</ul>
          )}
        </Section>
      )}
      {open === "edit" && <ItemDialog item={i} club={club} onClose={() => setOpen(undefined)} />}
      {open === "count" && <CountDialog item={i} club={club} clubs={clubs} onClose={() => setOpen(undefined)} />}
      {open === "retire" && <Sure title={`Stop selling ${i.name}?`} does="Stop selling" busy={retire.busy} onDo={() => retire.go(null)} onClose={() => setOpen(undefined)}><p>It will be removed from every club's desk. Old receipts still show it, and you can use its barcode for another item.</p>{retire.error && <Failed error={retire.error} />}</Sure>}
    </Panel>
  );
}

function CountDialog({ item: i, club, clubs, onClose }: { item: Item; club: Club; clubs: Club[]; onClose: () => void }) {
  const [kind, setKind] = useState("delivery");
  const [text, setText] = useState("");
  const [to, setTo] = useState("");
  const [reason, setReason] = useState("");
  const others = clubs.filter((c) => c.id !== club.id);
  const n = /^-?\d+$/.test(text.trim()) ? Number(text.trim()) : null;
  const after = n === null ? null : kind === "recount" ? n : kind === "delivery" || kind === "adjustment" ? i.on_hand + n : i.on_hand - n;
  const ways: [string, string, string][] = [["delivery", "Delivery received", "How many were delivered"], ["recount", "Stock count", "How many there are"], ["write_off", "Damaged or expired", "How many"], ...(others.length ? [["transfer", "Moved to another club", "How many"] as [string, string, string]] : []), ["adjustment", "Something else", "How many to add. Use a minus sign to take away"]];
  const move = useChange((quantity: number, key) => ask(api.POST("/v1/stock/{id}/movements", { params: { path: { id: i.id } }, headers: key, body: { club_id: club.id, kind, quantity, reason: reason.trim() || undefined, to_club_id: kind === "transfer" ? to : undefined } })), { fresh: ["stock", "list"], done: (now) => { toast(`${now.name}: ${now.on_hand} on hand.`); onClose(); } });
  return (
    <Dialog title={`Change the count of ${i.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (n !== null) move.go(n); }} noValidate>
        <Choose label="What happened" value={kind} onChange={(e) => setKind(e.target.value)}>{ways.map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
        {kind === "transfer" && <PickerField label="To" empty="Choose a club" find={find("clubs")} value={to ? [to] : []} onChange={([id = ""]) => setTo(id === club.id ? "" : id)} />}
        <Field label={ways.find(([v]) => v === kind)![2]} inputMode="numeric" value={text} onChange={(e) => setText(e.target.value)} error={move.wrong("quantity")} autoComplete="off" />
        <Field label="Reason" optional={!["write_off", "adjustment"].includes(kind)} value={reason} onChange={(e) => setReason(e.target.value)} error={move.wrong("reason")} autoComplete="off" />
        {after !== null && <Effect><p>{i.on_hand} on hand now, {after} after.</p></Effect>}
        {move.error && !move.wrong("quantity") && !move.wrong("reason") && <Failed error={move.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={n === null || (kind === "transfer" && !to)} busy={move.busy}>Save count</Button></footer>
      </form>
    </Dialog>
  );
}

function ItemDialog({ item: i, club, onClose }: { item?: Item; club: Club; onClose: () => void }) {
  const [price, setPrice] = useState<number | null>(i?.price_minor ?? null);
  const [counted, setCounted] = useState(i?.counted ?? true);
  const [rates, setRates] = useState(() => ratesOf(i));
  const save = useChange((body: Schemas["ItemTerms"], key) => (i
    ? ask(api.PUT("/v1/stock/{id}", { params: { path: { id: i.id }, header: { "If-Match": `"${i.version}"` } }, headers: key, body }))
    : ask(api.POST("/v1/stock", { headers: key, body }))), { fresh: ["stock", "list"], done: (now) => { toast(i ? "Changes saved." : `${now.name} is added.`); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim(), whole = (n: string) => (/^\d+$/.test(get(n)) ? Number(get(n)) : undefined);
    save.go({ club_id: club.id, name: get("name"), category: get("category") || undefined, barcodes: get("barcodes").split(/[\s,]+/).filter(Boolean), price_minor: price ?? 0, tax_rate: Math.round(Number(get("tax").replace(",", ".") || 0) * 100), counted, low_at: counted ? whole("low_at") : undefined, on_hand: !i && counted ? whole("on_hand") ?? 0 : undefined, rates: wantedRates(rates) });
  };
  const fields = ["name", "category", "barcodes", "price_minor", "tax_rate", "low_at", "on_hand", "rates"];
  return (
    <Dialog title={i ? `Edit ${i.name}` : "Add an item"} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <div className="two"><Field label="Name" name="name" defaultValue={i?.name} error={save.wrong("name")} autoComplete="off" /><Field label="Category" optional name="category" defaultValue={i?.category ?? ""} hint="Such as Drinks" error={save.wrong("category")} autoComplete="off" /></div>
        <div className="two"><MoneyField label={`Price at ${club.name}`} currency={club.currency} value={price} onChange={setPrice} error={save.wrong("price_minor")} /><Field label="Tax in percent" optional name="tax" inputMode="decimal" defaultValue={i?.tax_rate ? i.tax_rate / 100 : ""} hint="Added to the price" error={save.wrong("tax_rate")} autoComplete="off" /></div>
        <Rates rates={rates} currency={club.currency} error={save.wrong("rates")} onChange={setRates} />
        <Field label="Barcodes" optional name="barcodes" defaultValue={i?.barcodes.join(" ")} hint="Scan it here. Put a space between several." error={save.wrong("barcodes")} autoComplete="off" onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); e.currentTarget.value += " "; } }} />
        <Tick label="Track stock" checked={counted} onChange={(e) => setCounted(e.target.checked)} />
        {counted && <div className="two">{!i && <Field label="On hand now" name="on_hand" inputMode="numeric" defaultValue="0" error={save.wrong("on_hand")} autoComplete="off" />}<Field label="Low stock at" optional name="low_at" inputMode="numeric" defaultValue={i?.low_at ?? ""} error={save.wrong("low_at")} autoComplete="off" /></div>}
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>{i ? "Save changes" : "Add item"}</Button></footer>
      </form>
    </Dialog>
  );
}
