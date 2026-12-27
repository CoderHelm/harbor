import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { count, money } from "../../format";
import { useMay, useSession } from "../../session";
import { Button, Dialog, Failed, IconButton, LinkButton, Loading, TextButton } from "../../ui";
import { type Here, useChange } from "./common";
import { LastSales } from "./last-sales";
import { useWay, WayFields } from "./pay";
import { priceFor } from "./rates";
import { seen, sendSale } from "./unanswered";

type Item = Schemas["Shelf"];
export type Line = { item: Item; quantity: number };

/** So many things are a press away. The rest is found by its name. */
const SHOWN = 8;
const FRESH = ["stock", "sales", "list", "drawers", "person"];

/** Rounded half up for each line, the way the server does it. */
const taxOf = (l: Line, price: number) => Math.floor((price * l.quantity * l.item.tax_rate + 5_000) / 10_000);

export const oneMore = (lines: Line[], item: Item) =>
  lines.some((l) => l.item.id === item.id) ? lines.map((l) => (l.item.id === item.id ? { ...l, quantity: l.quantity + 1 } : l)) : [...lines, { item, quantity: 1 }];

/** At the right of the desk: what is sold most, and what this person takes. */
export function Sell({ club, atDesk, card, lines, onChange, onClose, onDrawer, onSold, onShow }: {
  club: Schemas["Club"]; atDesk: Here; card?: Schemas["DeskCard"]; lines: Line[]; onChange: (lines: Line[]) => void; onClose: () => void; onDrawer: () => void; onSold: () => void; onShow: () => void;
}) {
  const items = useQuery({ queryKey: ["stock", club.id], queryFn: () => ask(api.GET("/v1/stock", { params: { query: { club_id: club.id } } })) });
  const [text, setText] = useState(""), sets = useMay("access.manage");
  const [asking, setAsking] = useState(false);
  const [sold, setSold] = useState<{ sale: Schemas["Sale"]; change: number }>();
  const payers = card?.payers ?? [], its = useWay(club.id, payers, false), all = useWay(club.id, payers), by = useSession().data?.id ?? "";
  // A basket that was begun before anybody stood there gets their prices as soon as they do.
  const priceOf = (item: Item) => priceFor(item, card), taxed = (l: Line) => taxOf(l, priceOf(l.item));
  const net = lines.reduce((sum, l) => sum + priceOf(l.item) * l.quantity, 0), tax = lines.reduce((sum, l) => sum + taxed(l), 0), total = net + tax;
  const sell = useChange(async ({ payments, change }: { payments: Schemas["NewSale"]["payments"]; change: number }, key) => sendSale({ key, by, club: club.id, total, change, body: { club_id: club.id, point_id: await atDesk(), person_id: card?.person_id, lines: lines.map((l) => ({ item_id: l.item.id, quantity: l.quantity, unit_minor: priceOf(l.item), off_minor: 0 })), payments } }), {
    fresh: FRESH,
    done: (sale, { change }) => {
      if (sale) setSold({ sale, change });
      its.setWay({ method: "", reference: "", payer: "", given: null });
      setAsking(false);
      onChange([]);
      onSold();
    },
  });
  const set = (id: string, quantity: number) => { sell.clear(); onChange(quantity < 1 ? lines.filter((l) => l.item.id !== id) : lines.map((l) => (l.item.id === id ? { ...l, quantity } : l))); };
  const add = (item: Item) => { setSold(undefined); seen(); sell.clear(); onChange(oneMore(lines, item)); };
  const noDrawer = sell.error instanceof Failure && sell.error.field === "drawer";
  const wanted = text.trim().toLowerCase(), every = items.data ?? [];
  const matches = wanted ? every.filter((i) => `${i.name} ${i.category ?? ""}`.toLowerCase().includes(wanted)) : every.toSorted((a, b) => b.sold_lately - a.sold_lately || a.name.localeCompare(b.name));
  const account = all.ways.some((w) => w.code === "on_account"), payer = payers[0];
  const problem = sell.error && !asking && <><Failed error={sell.error} />{noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}</>;
  return (
    <aside className="desk-sell" aria-label="Sell">
      <header><h2>{card ? `Sell to ${card.first_name}` : "Sell"}</h2><span className="when-narrow"><IconButton icon="close" label="Close" onClick={onClose} /></span></header>
      {items.error && !items.data ? <Failed error={items.error} again={() => items.refetch()} /> : !items.data ? <Loading rows={4} /> : !every.length ? <p className="quiet">Nothing is for sale yet. {sets && <LinkButton small to="/stock">Add an item</LinkButton>}</p> : (
        <>
          {every.length > SHOWN && <input type="search" aria-label="Find an item" placeholder={`Find one of ${count(every.length)} items`} autoComplete="off" spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} />}
          <ul className="goods">{matches.slice(0, SHOWN).map((i) => <li key={i.id}><button type="button" onClick={() => { add(i); setText(""); }}><span>{i.name}</span><small>{money(priceOf(i), i.currency)}{i.counted && i.on_hand <= 0 && <span className="problem">, none left</span>}</small></button></li>)}</ul>
          {!matches.length && <p className="quiet" role="status">Nothing by that name.</p>}
          {wanted && matches.length > SHOWN && <p className="quiet">{count(matches.length - SHOWN)} more. Type more letters.</p>}
        </>
      )}
      {lines.length > 0 && (
        <section className="basket" aria-label="Basket">
          <ul>
            {lines.map((l) => (
              <li key={l.item.id}>
                <span>{l.item.name}{priceOf(l.item) < l.item.price_minor && <small>Member price, usually {money(l.item.price_minor, club.currency)}</small>}</span>
                <span className="amount"><button type="button" aria-label={`One ${l.item.name} less`} onClick={() => set(l.item.id, l.quantity - 1)}>&minus;</button><b>{l.quantity}</b><button type="button" aria-label={`One more ${l.item.name}`} onClick={() => set(l.item.id, l.quantity + 1)}>+</button></span>
                <span>{money(priceOf(l.item) * l.quantity, club.currency)}</span>
                <IconButton icon="close" size={14} label={`Remove ${l.item.name}`} onClick={() => set(l.item.id, 0)} />
              </li>
            ))}
          </ul>
          <dl>{tax > 0 && (
            <div className="taxed" tabIndex={0} aria-describedby="taxed">
              <dt>Tax</dt><dd>{money(tax, club.currency)}</dd>
              <dd id="taxed" role="tooltip">{lines.map((l) => <span key={l.item.id}><span>{l.item.name}, {l.item.tax_rate ? `${l.item.tax_rate / 100}%` : "no tax"}</span><span>{l.item.tax_rate > 0 && money(taxed(l), club.currency)}</span></span>)}</dd>
            </div>
          )}<div className="total"><dt>Total</dt><dd>{money(total, club.currency)}</dd></div></dl>
          {total > 0 ? <Button kind="main" onClick={() => { sell.clear(); setAsking(true); }}>Take {money(total, club.currency)}</Button> : <Button kind="main" busy={sell.busy} onClick={() => sell.go({ payments: [], change: 0 })}>Hand out</Button>}
          {account && payer && total > 0 && (
            <>
              <Button aria-describedby="on-account" busy={sell.busy && !asking} onClick={() => sell.go({ payments: [{ method: "on_account", amount_minor: total, payer_id: payer.person_id }], change: 0 })}>On account{payer.person_id !== card?.person_id && `, ${payer.name}`}</Button>
              <p className="quiet" id="on-account">Stays on the balance until it is paid.</p>
            </>
          )}
          {problem}
        </section>
      )}
      <LastSales clubs={[club]} quiet={lines.length > 0} onShow={onShow} onBack={(sent) => onChange(sent.body.lines.flatMap((l) => { const item = every.find((i) => i.id === l.item_id); return item ? [{ item, quantity: l.quantity }] : []; }))} />
      {sold && !lines.length && <p className="desk-sold" role="status"><strong>{sold.change > 0 ? `Change ${money(sold.change, club.currency)}` : `Sold for ${money(sold.sale.total_minor, club.currency)}`}</strong><small>Receipt {sold.sale.number}</small></p>}
      {asking && (
        <Dialog title={`Take ${money(total, club.currency)}`} onClose={() => { setAsking(false); sell.clear(); }}>
          <form noValidate onSubmit={(e) => e.preventDefault()}>
            <WayFields its={its} club={club} due={total} wrong={sell.wrong} />
            {sell.error && !sell.wrong("reference") && <Failed error={sell.error} />}
            {noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}
            <footer><Button onClick={() => { setAsking(false); sell.clear(); }}>Cancel</Button><Button kind="main" disabled={!its.method} busy={sell.busy} onClick={() => sell.go({ payments: its.payment(total) ?? [], change: its.method?.code === "cash" && its.way.given ? Math.max(0, its.way.given - total) : 0 })}>Take {money(total, club.currency)}</Button></footer>
          </form>
        </Dialog>
      )}
    </aside>
  );
}
