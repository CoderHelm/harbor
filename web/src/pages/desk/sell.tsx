import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { count, money } from "../../format";
import { Button, Dialog, Failed, IconButton, LinkButton, Loading, TextButton } from "../../ui";
import { useChange } from "./common";
import { useWay, WayFields } from "./pay";

type Item = Schemas["Shelf"];
export type Line = { item: Item; quantity: number };

/** So many things are a press away. The rest is found by its name. */
const SHOWN = 8;

/** Rounded half up for each line and each rate, the way the server does it. */
const taxOf = ({ item: i, quantity }: Line) => {
  const price = i.price_minor * quantity, part = (rate: number, of: number) => Math.floor((2 * price * rate + of) / (2 * of));
  return i.tax_included ? price - part(1_000_000, 1_000_000 + i.tax_ppm) : i.tax_rates.reduce((sum, rate) => sum + part(rate, 1_000_000), 0);
};
const sumOf = (lines: Line[], of: (l: Line) => number) => lines.reduce((sum, l) => sum + of(l), 0);

/** Something that nobody has settled the tax of stays out of the basket, also when it is scanned. */
export const oneMore = (lines: Line[], item: Item) =>
  item.not_yet ? lines : lines.some((l) => l.item.id === item.id) ? lines.map((l) => (l.item.id === item.id ? { ...l, quantity: l.quantity + 1 } : l)) : [...lines, { item, quantity: 1 }];

/** At the right of the desk: what is sold most, and what this person takes. */
export function Sell({ club, point, card, lines: taken, onChange, onClose, onDrawer, onSold }: {
  club: Schemas["Club"]; point?: string; card?: Schemas["DeskCard"]; lines: Line[]; onChange: (lines: Line[]) => void; onClose: () => void; onDrawer: () => void; onSold: () => void;
}) {
  const items = useQuery({ queryKey: ["stock", club.id], queryFn: () => ask(api.GET("/v1/stock", { params: { query: { club_id: club.id } } })) });
  // What is in the basket costs what the shelf says now.
  const lines = taken.map((l) => ({ ...l, item: items.data?.find((i) => i.id === l.item.id) ?? l.item }));
  const [text, setText] = useState("");
  const [asking, setAsking] = useState(false);
  const [sold, setSold] = useState<{ sale: Schemas["Sale"]; change: number }>();
  const payers = (card?.payers ?? []).filter((p) => p.on_account), its = useWay(club.id, payers, false), all = useWay(club.id, payers);
  const added = lines.filter((l) => !l.item.tax_included), within = lines.filter((l) => l.item.tax_included);
  const total = sumOf(lines, (l) => l.item.price_minor * l.quantity) + sumOf(added, taxOf);
  const sell = useChange((payments: Schemas["NewSale"]["payments"], key) => ask(api.POST("/v1/desk/sales", { headers: key, body: { club_id: club.id, point_id: point, person_id: card?.person_id, lines: lines.map((l) => ({ item_id: l.item.id, quantity: l.quantity, unit_minor: l.item.price_minor, off_minor: 0, tax_minor: taxOf(l) })), payments } })), {
    fresh: ["stock", "sales", "drawers", "person"],
    done: (sale) => {
      setSold({ sale, change: asking && its.method?.code === "cash" && its.way.given ? Math.max(0, its.way.given - sale.total_minor) : 0 });
      its.setWay({ method: "", reference: "", payer: "", given: null });
      setAsking(false);
      onChange([]);
      onSold();
    },
  });
  const { refetch } = items;
  useEffect(() => { if (sell.error) void refetch(); }, [sell.error, refetch]);
  const set = (id: string, quantity: number) => { sell.clear(); onChange(quantity < 1 ? lines.filter((l) => l.item.id !== id) : lines.map((l) => (l.item.id === id ? { ...l, quantity } : l))); };
  const add = (item: Item) => { setSold(undefined); sell.clear(); onChange(oneMore(lines, item)); };
  const noDrawer = sell.error instanceof Failure && sell.error.field === "drawer";
  const wanted = text.trim().toLowerCase(), every = items.data ?? [];
  const matches = wanted ? every.filter((i) => `${i.name} ${i.category ?? ""}`.toLowerCase().includes(wanted)) : every.toSorted((a, b) => b.sold_lately - a.sold_lately || a.name.localeCompare(b.name));
  const account = all.ways.some((w) => w.code === "on_account"), payer = payers[0];
  const problem = sell.error && !asking && <><Failed error={sell.error} />{noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}</>;
  return (
    <aside className="desk-sell" aria-label="Sell">
      <header><h2>{card ? `Sell to ${card.first_name}` : "Sell"}</h2><span className="when-narrow"><IconButton icon="close" label="Close" onClick={onClose} /></span></header>
      {items.error && !items.data ? <Failed error={items.error} again={() => items.refetch()} /> : !items.data ? <Loading rows={4} /> : !every.length ? <p className="quiet">Nothing is for sale yet. <LinkButton small to="/stock">Add an item</LinkButton></p> : (
        <>
          {every.length > SHOWN && <input type="search" aria-label="Find an item" placeholder={`Find one of ${count(every.length)} items`} autoComplete="off" spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} />}
          <ul className="goods">{matches.slice(0, SHOWN).map((i) => <li key={i.id}><button type="button" disabled={Boolean(i.not_yet)} onClick={() => { add(i); setText(""); }}><span>{i.name}</span><small>{money(i.price_minor, i.currency)}{i.counted && i.on_hand <= 0 && <span className="problem">, none left</span>}</small>{i.not_yet && <small className="problem">{i.not_yet}</small>}</button></li>)}</ul>
          {!matches.length && <p className="quiet" role="status">Nothing by that name.</p>}
          {wanted && matches.length > SHOWN && <p className="quiet">{count(matches.length - SHOWN)} more. Type more letters.</p>}
        </>
      )}
      {lines.length > 0 && (
        <section className="basket" aria-label="Basket">
          <ul>
            {lines.map((l) => (
              <li key={l.item.id}>
                <span>{l.item.name}</span>
                <span className="amount"><button type="button" aria-label={`One ${l.item.name} less`} onClick={() => set(l.item.id, l.quantity - 1)}>&minus;</button><b>{l.quantity}</b><button type="button" aria-label={`One more ${l.item.name}`} onClick={() => set(l.item.id, l.quantity + 1)}>+</button></span>
                <span>{money(l.item.price_minor * l.quantity, club.currency)}</span>
                <IconButton icon="close" size={14} label={`Remove ${l.item.name}`} onClick={() => set(l.item.id, 0)} />
              </li>
            ))}
          </ul>
          <dl>{([["Tax", added], ["Tax in the price", within]] as const).filter(([, some]) => sumOf(some, taxOf) > 0).map(([name, some], n) => (
            <div key={name} className="taxed" tabIndex={0} aria-describedby={`taxed-${n}`}>
              <dt>{name}</dt><dd>{money(sumOf(some, taxOf), club.currency)}</dd>
              <dd id={`taxed-${n}`} role="tooltip">{some.map((l) => <span key={l.item.id}><span>{l.item.name}, {l.item.tax_ppm ? `${l.item.tax_ppm / 10_000}%` : "no tax"}</span><span>{l.item.tax_ppm > 0 && money(taxOf(l), club.currency)}</span></span>)}</dd>
            </div>
          ))}<div className="total"><dt>Total</dt><dd>{money(total, club.currency)}</dd></div></dl>
          {total > 0 ? <Button kind="main" onClick={() => { sell.clear(); setAsking(true); }}>Take {money(total, club.currency)}</Button> : <Button kind="main" busy={sell.busy} onClick={() => sell.go([])}>Hand out</Button>}
          {account && payer && total > 0 && <Button busy={sell.busy && !asking} onClick={() => sell.go([{ method: "on_account", amount_minor: total, payer_id: payer.person_id }])}>On account</Button>}
          {account && payer && total > 0 && <p className="quiet">On account comes on the next bill of {payer.name}.</p>}
          {problem}
        </section>
      )}
      {sold && !lines.length && <p className="desk-sold" role="status"><strong>{sold.change > 0 ? `Change ${money(sold.change, club.currency)}` : `Sold for ${money(sold.sale.total_minor, club.currency)}`}</strong><small>Receipt {sold.sale.number}</small></p>}
      {asking && (
        <Dialog title={`Take ${money(total, club.currency)}`} onClose={() => { setAsking(false); sell.clear(); }}>
          <form noValidate onSubmit={(e) => e.preventDefault()}>
            <WayFields its={its} club={club} due={total} wrong={sell.wrong} />
            {sell.error && !sell.wrong("reference") && <Failed error={sell.error} />}
            {noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}
            <footer><Button onClick={() => { setAsking(false); sell.clear(); }}>Cancel</Button><Button kind="main" disabled={!its.method} busy={sell.busy} onClick={() => sell.go(its.payment(total) ?? [])}>Take {money(total, club.currency)}</Button></footer>
          </form>
        </Dialog>
      )}
    </aside>
  );
}
