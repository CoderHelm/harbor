import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { money } from "../../format";
import { Button, Empty, Failed, IconButton, LinkButton, Loading, PersonField, type Someone, Sum, TextButton } from "../../ui";
import { useChange } from "./common";
import { useWay, WayFields } from "./pay";

export type Cart = { person?: Someone; lines: { item: Schemas["Shelf"]; quantity: number }[] };

/** Rounded half up for each line, the way the server does it. */
const taxOf = (l: Cart["lines"][number]) => Math.floor((l.item.price_minor * l.quantity * l.item.tax_rate + 5_000) / 10_000);

/** What the club sells at the left, and what this person takes at the right. */
export function Sell({ club, point, cart, onChange, onAdd, onClose, onDrawer }: { club: Schemas["Club"]; point?: string; cart: Cart; onChange: (cart: Cart) => void; onAdd: (item: Schemas["Shelf"]) => void; onClose: () => void; onDrawer: () => void }) {
  const items = useQuery({ queryKey: ["stock", club.id], queryFn: () => ask(api.GET("/v1/stock", { params: { query: { club_id: club.id } } })) });
  const card = useQuery({ queryKey: ["desk-card", club.id, cart.person?.id], enabled: Boolean(cart.person), queryFn: () => ask(api.GET("/v1/desk/people/{id}", { params: { path: { id: cart.person!.id }, query: { club_id: club.id } } })) });
  const its = useWay(club.id, cart.person ? card.data?.payers ?? [] : []);
  const [sold, setSold] = useState<{ sale: Schemas["Sale"]; change: number }>();
  const net = cart.lines.reduce((sum, l) => sum + l.item.price_minor * l.quantity, 0), tax = cart.lines.reduce((sum, l) => sum + taxOf(l), 0), total = net + tax;
  const sell = useChange((sum: number, key) => ask(api.POST("/v1/desk/sales", { headers: key, body: { club_id: club.id, point_id: point, person_id: cart.person?.id, lines: cart.lines.map((l) => ({ item_id: l.item.id, quantity: l.quantity, unit_minor: l.item.price_minor, off_minor: 0 })), payments: sum ? its.payment(sum) ?? [] : [] } })), {
    fresh: ["stock", "sales", "drawers", "person"],
    done: (sale) => { setSold({ sale, change: its.method?.code === "cash" && its.way.given ? Math.max(0, its.way.given - sale.total_minor) : 0 }); its.setWay({ method: "", reference: "", payer: "", given: null }); onChange({ lines: [] }); },
  });
  const set = (id: string, quantity: number) => onChange({ ...cart, lines: quantity < 1 ? cart.lines.filter((l) => l.item.id !== id) : cart.lines.map((l) => (l.item.id === id ? { ...l, quantity } : l)) });
  const add = (item: Schemas["Shelf"]) => { setSold(undefined); onAdd(item); };
  const noDrawer = sell.error instanceof Failure && sell.error.field === "drawer";
  const groups = [...new Set((items.data ?? []).map((i) => i.category ?? "Other"))].map((name) => [name, (items.data ?? []).filter((i) => (i.category ?? "Other") === name)] as const);
  return (
    <div className="sell">
      <section aria-label="Items">
        {items.error ? <Failed error={items.error} again={() => items.refetch()} /> : !items.data ? <Loading rows={5} /> : !items.data.length ? <Empty title="Nothing to sell yet" action={<LinkButton to="/stock">Add an item</LinkButton>} /> : groups.map(([name, all]) => (
          <div key={name} className="shelf"><h3>{name}</h3>
            <ul>{all.map((i) => <li key={i.id}><button type="button" onClick={() => add(i)}><span>{i.name}{i.counted && i.on_hand <= 0 && <small className="problem">None left</small>}</span><span>{money(i.price_minor, i.currency)}</span></button></li>)}</ul>
          </div>
        ))}
      </section>
      <section className="slip" aria-label="This sale">
        {sold && !cart.lines.length ? (
          <div className="sold" role="status">
            <h2>{sold.change > 0 ? `Change ${money(sold.change, club.currency)}` : `Paid ${money(sold.sale.total_minor, club.currency)}`}</h2>
            <p className="quiet">Receipt {sold.sale.number}</p>
            <Button kind="main" autoFocus onClick={onClose}>Done</Button>
          </div>
        ) : (
          <form onSubmit={(e) => { e.preventDefault(); if (cart.lines.length) sell.go(total); }} noValidate>
            <PersonField label="Member" optional value={cart.person ?? null} onChange={(p) => onChange({ ...cart, person: p ?? undefined })} />
            {cart.lines.length > 0 && (
              <ul className="lines">
                {cart.lines.map((l) => (
                  <li key={l.item.id}>
                    <span><strong>{l.item.name}</strong><small>{money(l.item.price_minor * l.quantity, club.currency)}</small></span>
                    <span className="amount"><button type="button" aria-label={`One less ${l.item.name}`} onClick={() => set(l.item.id, l.quantity - 1)}>&minus;</button><b>{l.quantity}</b><button type="button" aria-label={`One more ${l.item.name}`} onClick={() => set(l.item.id, l.quantity + 1)}>+</button></span>
                    <IconButton icon="close" size={16} label={`Take out ${l.item.name}`} onClick={() => set(l.item.id, 0)} />
                  </li>
                ))}
              </ul>
            )}
            {!cart.lines.length ? <p className="quiet">Scan something, or choose it from the list.</p> : (
              <>
                <Sum lines={tax ? [["Items", money(net, club.currency)], ["Tax", money(tax, club.currency)]] : []} total={["Total", money(total, club.currency)]} />
                {total > 0 && <WayFields its={its} club={club} due={total} wrong={sell.wrong} />}
                {sell.error && !sell.wrong("reference") && <Failed error={sell.error} />}
                {noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}
              </>
            )}
            <div className="actions"><Button type="submit" kind="blue" disabled={!cart.lines.length || (total > 0 && !its.method)} busy={sell.busy}>Take {money(total, club.currency)}</Button><Button onClick={onClose}>Cancel</Button></div>
          </form>
        )}
      </section>
    </div>
  );
}
