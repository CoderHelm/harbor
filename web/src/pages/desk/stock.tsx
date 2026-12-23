import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useDeferredValue, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { money } from "../../format";
import { useEverywhere } from "../../session";
import { Button, Choose, Dialog, Effect, Empty, Facts, Failed, Field, List, Loading, MoneyField, Page, Problem, Search, Section, SidePanel, TextButton, Tick, toast, Views } from "../../ui";
import { ChooseClub } from "../choose-club";
import { Sure, useChange, useOneClub, when } from "./common";

type Item = Schemas["Shelf"];
type Club = Schemas["Club"];
const said: Record<string, string> = { sale: "Sold", return: "Came back", delivery: "Delivered", recount: "Counted", adjustment: "Changed", transfer: "Moved", write_off: "Written off" };
const isLow = (i: Item) => i.counted && i.low_at != null && i.on_hand <= i.low_at;

export function Stock() {
  const [query, setQuery] = useSearchParams();
  const { club, clubs } = useOneClub();
  const [text, setText] = useState("");
  const [adding, setAdding] = useState(false);
  const search = useDeferredValue(text.trim());
  const low = query.get("show") === "low", open = query.get("item") ?? undefined;
  const stock = useQuery({ queryKey: ["stock", club?.id, search, low], enabled: Boolean(club), placeholderData: (b) => b, queryFn: () => ask(api.GET("/v1/stock", { params: { query: { club_id: club!.id, search: search || undefined, low: low || undefined } } })) });
  const go = (id?: string) => setQuery((q) => { if (id) q.set("item", id); else q.delete("item"); return q; }, { replace: true });
  const item = stock.data?.find((i) => i.id === open);
  return (
    <Page title="Stock" about={club && `What ${club.name} sells at the desk.`} actions={club && <Button kind="main" onClick={() => setAdding(true)}>Add an item</Button>}>
      <Views label="Views" items={[{ to: "/stock", name: "Everything", on: !low }, { to: "/stock?show=low", name: "Running low", on: low }]} />
      {!club ? <ChooseClub>Prices and counts belong to one club.</ChooseClub> : (
        <>
          <Search label="Search items" hint="Name or barcode" value={text} onChange={setText} />
          {stock.error ? <Failed error={stock.error} again={() => stock.refetch()} /> : !stock.data ? <Loading /> : !stock.data.length ? (
            search ? <Empty title="Nothing matches" /> : low ? <Empty title="Nothing is running low" /> : <Empty title="Nothing to sell yet" action={<Button onClick={() => setAdding(true)}>Add an item</Button>} />
          ) : (
            <List label="Items" first="Item" rows={stock.data} old={stock.isPlaceholderData} id={(i) => i.id} name={(i) => i.name} sub={(i) => i.category} open={(i) => go(i.id)} current={open} columns={[
              { name: "Barcode", cell: (i) => i.barcodes[0] ?? <span className="quiet">None</span> },
              { name: "Price", right: true, cell: (i) => money(i.price_minor, i.currency) },
              { name: "On hand", right: true, phone: true, cell: (i) => (!i.counted ? <span className="quiet">Not counted</span> : isLow(i) ? <Problem>{i.on_hand <= 0 ? "None left" : `${i.on_hand} left`}</Problem> : i.on_hand) },
            ]} />
          )}
          {item && <ItemPanel key={item.id} item={item} club={club} clubs={clubs} onClose={() => go()} />}
          {adding && <ItemDialog club={club} onClose={() => setAdding(false)} />}
        </>
      )}
    </Page>
  );
}

function ItemPanel({ item: i, club, clubs, onClose }: { item: Item; club: Club; clubs: Club[]; onClose: () => void }) {
  const [open, setOpen] = useState<"edit" | "count" | "retire">();
  const everywhere = useEverywhere("desk.use");
  const moves = useQuery({ queryKey: ["stock", "movements", i.id, club.id, i.on_hand], queryFn: () => ask(api.GET("/v1/stock/{id}/movements", { params: { path: { id: i.id }, query: { club_id: club.id } } })) });
  const retire = useChange((_: null, key) => ask(api.POST("/v1/stock/{id}/retire", { params: { path: { id: i.id } }, headers: key })), { fresh: ["stock"], done: () => { toast(`${i.name} is no longer sold.`); onClose(); } });
  return (
    <SidePanel title={i.name} about={i.counted ? `${i.on_hand} on hand` : "Not counted"} onClose={onClose} foot={<><Button onClick={() => setOpen("edit")}>Edit</Button>{i.counted && <Button kind="main" onClick={() => setOpen("count")}>Change the count</Button>}</>}>
      <Facts rows={[["Price", money(i.price_minor, i.currency)], ["Tax", i.tax_rate ? `${i.tax_rate / 100}%` : "None"], ["Barcodes", i.barcodes.join(", ") || "None"], ["Low at", i.counted && (i.low_at ?? "Not set")]]} />
      {i.counted && (
        <Section title="What changed it">
          {moves.error ? <Failed error={moves.error} again={() => moves.refetch()} /> : !moves.data ? <Loading rows={3} /> : !moves.data.length ? <p className="quiet">Nothing yet.</p> : (
            <ul className="lines">{moves.data.map((m) => <li key={m.id}><span><strong>{said[m.kind] ?? m.kind}{m.other_club && ` ${m.quantity < 0 ? "to" : "from"} ${m.other_club}`}</strong><small>{[when(m.created_at, club.time_zone), m.by, m.reason].filter(Boolean).join(", ")}</small></span><b>{m.quantity > 0 ? `+${m.quantity}` : m.quantity}</b></li>)}</ul>
          )}
        </Section>
      )}
      {everywhere && <p className="full"><TextButton onClick={() => setOpen("retire")}>Stop selling it</TextButton></p>}
      {open === "edit" && <ItemDialog item={i} club={club} onClose={() => setOpen(undefined)} />}
      {open === "count" && <CountDialog item={i} club={club} clubs={clubs} onClose={() => setOpen(undefined)} />}
      {open === "retire" && <Sure title={`Stop selling ${i.name}?`} does="Stop selling" busy={retire.busy} onDo={() => retire.go(null)} onClose={() => setOpen(undefined)}><p>It goes from every club's desk. Old receipts keep it, and its barcode is free for something else.</p>{retire.error && <Failed error={retire.error} />}</Sure>}
    </SidePanel>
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
  const ways: [string, string, string][] = [["delivery", "A delivery came", "How many came"], ["recount", "I counted them", "How many there are"], ["write_off", "Broken or out of date", "How many"], ...(others.length ? [["transfer", "Moved to another club", "How many"] as [string, string, string]] : []), ["adjustment", "Something else", "How many more, or fewer with a minus"]];
  const move = useChange((quantity: number, key) => ask(api.POST("/v1/stock/{id}/movements", { params: { path: { id: i.id } }, headers: key, body: { club_id: club.id, kind, quantity, reason: reason.trim() || undefined, to_club_id: kind === "transfer" ? to || others[0]?.id : undefined } })), { fresh: ["stock"], done: (now) => { toast(`${now.name}: ${now.on_hand} on hand.`); onClose(); } });
  return (
    <Dialog title={`Change the count of ${i.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (n !== null) move.go(n); }} noValidate>
        <Choose label="What happened" value={kind} onChange={(e) => setKind(e.target.value)}>{ways.map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
        {kind === "transfer" && <Choose label="To" value={to || others[0]?.id} onChange={(e) => setTo(e.target.value)}>{others.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
        <Field label={ways.find(([v]) => v === kind)![2]} inputMode="numeric" value={text} onChange={(e) => setText(e.target.value)} error={move.wrong("quantity")} autoComplete="off" />
        <Field label="Reason" optional={!["write_off", "adjustment"].includes(kind)} value={reason} onChange={(e) => setReason(e.target.value)} error={move.wrong("reason")} autoComplete="off" />
        {after !== null && <Effect><p>{i.on_hand} on hand now, {after} after.</p></Effect>}
        {move.error && !move.wrong("quantity") && !move.wrong("reason") && <Failed error={move.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={n === null} busy={move.busy}>Save count</Button></footer>
      </form>
    </Dialog>
  );
}

function ItemDialog({ item: i, club, onClose }: { item?: Item; club: Club; onClose: () => void }) {
  const [price, setPrice] = useState<number | null>(i?.price_minor ?? null);
  const [counted, setCounted] = useState(i?.counted ?? true);
  const save = useChange((body: Schemas["ItemTerms"], key) => (i
    ? ask(api.PUT("/v1/stock/{id}", { params: { path: { id: i.id }, header: { "If-Match": `"${i.version}"` } }, headers: key, body }))
    : ask(api.POST("/v1/stock", { headers: key, body }))), { fresh: ["stock"], done: (now) => { toast(i ? "Changes saved." : `${now.name} can be sold.`); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim(), whole = (n: string) => (/^\d+$/.test(get(n)) ? Number(get(n)) : undefined);
    save.go({ club_id: club.id, name: get("name"), category: get("category") || undefined, barcodes: get("barcodes").split(/[\s,]+/).filter(Boolean), price_minor: price ?? 0, tax_rate: Math.round(Number(get("tax").replace(",", ".") || 0) * 100), counted, low_at: counted ? whole("low_at") : undefined, on_hand: !i && counted ? whole("on_hand") ?? 0 : undefined });
  };
  const fields = ["name", "category", "barcodes", "price_minor", "tax_rate", "low_at", "on_hand"];
  return (
    <Dialog title={i ? `Edit ${i.name}` : "Add an item"} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <div className="two"><Field label="Name" name="name" defaultValue={i?.name} error={save.wrong("name")} autoComplete="off" /><Field label="Shelf" optional name="category" defaultValue={i?.category ?? ""} hint="Such as Drinks" error={save.wrong("category")} autoComplete="off" /></div>
        <div className="two"><MoneyField label={`Price at ${club.name}`} currency={club.currency} value={price} onChange={setPrice} error={save.wrong("price_minor")} /><Field label="Tax in percent" optional name="tax" inputMode="decimal" defaultValue={i?.tax_rate ? i.tax_rate / 100 : ""} hint="Added to the price" error={save.wrong("tax_rate")} autoComplete="off" /></div>
        <Field label="Barcodes" optional name="barcodes" defaultValue={i?.barcodes.join(" ")} hint="Scan it here. Several have a space between them." error={save.wrong("barcodes")} autoComplete="off" onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); e.currentTarget.value += " "; } }} />
        <Tick label="Keep count of how many there are" checked={counted} onChange={(e) => setCounted(e.target.checked)} />
        {counted && <div className="two">{!i && <Field label="On hand now" name="on_hand" inputMode="numeric" defaultValue="0" error={save.wrong("on_hand")} autoComplete="off" />}<Field label="Running low at" optional name="low_at" inputMode="numeric" defaultValue={i?.low_at ?? ""} error={save.wrong("low_at")} autoComplete="off" /></div>}
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>{i ? "Save changes" : "Add item"}</Button></footer>
      </form>
    </Dialog>
  );
}
