import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useDeferredValue, useState } from "react";
import api, { ask, read, type Schemas } from "../../api";
import { money } from "../../format";
import { useMay, useSession } from "../../session";
import { Area, Button, Dialog, Failed, Field, LinkButton, Loading, TextButton, Tick, toast } from "../../ui";
import { MaybePaid } from "../billing/shared";
import { pointsOf, useChange, usePoints, useWhen } from "./common";
import { useWay, WayFields } from "./pay";
import { sendReturn } from "./unanswered";

type Club = Schemas["Club"];
type Found = { rows: Schemas["ListedSale"][] };

export function Return({ sale, club, onClose, onBack, onDone }: { sale: Schemas["Sale"]; club: Club; onClose: () => void; /** To another receipt. */ onBack?: () => void; onDone?: () => void }) {
  const { currency } = sale;
  usePoints(club.id);
  const client = useQueryClient(), by = useSession().data?.id ?? "";
  const [back, setBack] = useState<Record<string, number>>({});
  const [broken, setBroken] = useState<Record<string, boolean>>({});
  const [reason, setReason] = useState("");
  const [other, setOther] = useState(false);
  const its = useWay(club.id, sale.payments.filter((p) => p.payer_id).map((p) => ({ person_id: p.payer_id!, name: p.payer ?? "" })), { back: true });
  // The part of a line that is left takes what rounding left over, so nothing is given back twice.
  const worth = (l: Schemas["SaleLine"]) => {
    const n = back[l.id] ?? 0, part = (of: number) => Math.floor((of * (l.returned + n)) / l.quantity) - Math.floor((of * l.returned) / l.quantity);
    return l.unit_minor * n - part(l.off_minor) + part(l.tax_minor);
  };
  const total = sale.lines.reduce((sum, l) => sum + worth(l), 0);
  // The way it was paid, as far as that goes, first to last.
  let still = total;
  const same = sale.payments.map((p) => { const part = Math.min(still, p.left_minor); still -= part; return { p, part }; }).filter((x) => x.part > 0);
  const elsewhere = other || still > 0;
  const payments = !total ? [] : elsewhere ? its.payment(total) ?? [] : same.map(({ p, part }) => ({ method: p.method, amount_minor: part, payer_id: p.payer_id ?? undefined, ...(p.gift_card_id ? { gift_card_id: p.gift_card_id } : { reference: p.reference ?? undefined }) }));
  const give = useChange(async (despite: boolean, key) => sendReturn({ key, by, club: club.id, total, change: 0, of: sale.id, receipt: sale.number, back: { point_id: (await client.ensureQueryData(pointsOf(club.id)).catch(() => undefined))?.find((p) => p.kind === "desk")?.id, reason: reason.trim(), lines: Object.entries(back).filter(([, n]) => n > 0).map(([line_id, quantity]) => ({ line_id, quantity, to_shelf: !broken[line_id] })), payments, despite_restore: despite } }), {
    fresh: ["sales", "list", "stock", "drawers", "person"], done: (made) => { if (made) toast(`${money(total, currency)} refunded.`); onDone?.(); onClose(); },
  });
  const maybe = give.wrong("despite_restore");
  if (maybe) return <MaybePaid title="Returned already?" said={maybe} button={`Refund ${money(total, currency)} all the same`} busy={give.busy} onGo={() => give.go(true)} onClose={onClose} />;
  return (
    <Dialog title={`Return from receipt ${sale.number}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (total) give.go(false); }} noValidate>
        <ul className="lines">
          {sale.lines.filter((l) => l.returned < l.quantity).map((l) => (
            <li key={l.id}><span><strong>{l.name}</strong>{(back[l.id] ?? 0) > 0 && <Tick label="Damaged, not put back in stock" aria-label={`Damaged, not put back in stock: ${l.name}`} checked={broken[l.id] ?? false} onChange={(e) => setBroken({ ...broken, [l.id]: e.target.checked })} />}</span>
              <select aria-label={`How many of ${l.name}`} value={back[l.id] ?? 0} onChange={(e) => setBack({ ...back, [l.id]: Number(e.target.value) })}>{Array.from({ length: l.quantity - l.returned + 1 }, (_, n) => <option key={n} value={n}>{n || "None"}</option>)}</select>
            </li>
          ))}
        </ul>
        {!sale.lines.some((l) => l.returned < l.quantity) && <p>Everything on this receipt has already been returned.</p>}
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={give.wrong("reason")} />
        {total > 0 && !elsewhere && <section className="effect"><h3>Refunded the way it was paid</h3><ul className="lines">{same.map(({ p, part }, n) => <li key={n}><span><strong>{p.name}</strong>{(p.reference || p.payer) && <small>{[p.gift_card_id ? `Card ending in ${p.reference}` : p.reference, p.payer].filter(Boolean).join(", ")}</small>}</span>{money(part, currency)}</li>)}</ul><TextButton onClick={() => setOther(true)}>Refund another way</TextButton></section>}
        {total > 0 && elsewhere && <><WayFields its={its} club={club} due={total} back wrong={give.wrong} /><p className="hint">Only someone who can issue refunds can refund it another way.{!still && <> <TextButton onClick={() => setOther(false)}>Refund the way it was paid</TextButton></>}</p></>}
        {give.error && !give.wrong("reason") && !give.wrong("reference") && <Failed error={give.error} />}
        <footer>{onBack ? <Button onClick={onBack}>Another receipt</Button> : <Button onClick={onClose}>Cancel</Button>}<Button type="submit" kind="blue" disabled={!total} busy={give.busy}>Refund {money(total, currency)}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Finds the receipt of what somebody brings back, by its number, the member or the item. Whoever stands at the desk is looked at first. */
export function ReturnFrom({ club, person, onClose, onDone }: { club: Club; person?: { id: string; name: string }; onClose: () => void; onDone: () => void }) {
  const [text, setText] = useState(""), [chosen, setChosen] = useState<string>(), at = useWhen(), refunds = useMay("billing.refund");
  const search = useDeferredValue(text.trim()), of = person && !search ? person : undefined;
  const found = useQuery({ queryKey: ["sales", "return", club.id, of?.id, search], placeholderData: (was) => was, queryFn: () => read<Found>("/v1/desk/sales/page", { scope: `club:${club.id}`, search: search || undefined, where: ["kind:any:sale", ...(of ? [`person_id:any:${of.id}`] : [])], limit: 8 }) });
  const sale = useQuery({ queryKey: ["sales", "one", chosen], enabled: Boolean(chosen), queryFn: () => ask(api.GET("/v1/desk/sales/{id}", { params: { path: { id: chosen! } } })) });
  if (chosen && sale.data) return <Return key={chosen} sale={sale.data} club={club} onClose={onClose} onBack={() => setChosen(undefined)} onDone={onDone} />;
  const rows = found.data?.rows;
  return (
    <Dialog key="find" title="Return items" onClose={onClose}>
      <Field label="Receipt" type="search" value={text} onChange={(e) => setText(e.target.value)} hint="Receipt number, member or item" autoComplete="off" spellCheck={false} />
      {found.error ? <Failed error={found.error} again={() => found.refetch()} /> : !rows ? <Loading rows={3} /> : (
        <section aria-label="Receipts" className="receipts">
          <h3>{search ? "Found" : person ? `Bought by ${person.name}` : "Recent sales"}</h3>
          {rows.length ? <ul className="lines">{rows.map((s) => <li key={s.id}><span><strong>{s.items.join(", ")}{s.lines > s.items.length && ` and ${s.lines - s.items.length} more`}</strong><small>{[`Receipt ${s.number}`, at(s.created_at, s.time_zone), !of && s.person].filter(Boolean).join(", ")}</small></span><span>{money(s.amount_minor, s.currency)}</span><Button small busy={chosen === s.id && sale.isFetching} aria-label={`Choose receipt ${s.number}`} onClick={() => setChosen(s.id)}>Choose</Button></li>)}</ul> : <p>No receipts match.</p>}
        </section>
      )}
      {Boolean(sale.error) && <Failed error={sale.error} />}
      <p className="hint">{refunds ? <>Refund card payments on the member's page. {person && <LinkButton small to={`/members/${person.id}/payments`}>Open payments of {person.name}</LinkButton>}</> : "Card payments are refunded on the member's page, by someone who can issue refunds."}</p>
    </Dialog>
  );
}
