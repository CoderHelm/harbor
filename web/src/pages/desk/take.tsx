import { useEffect, useState } from "react";
import type { Schemas } from "../../api";
import { money } from "../../format";
import { Button, Dialog, Failed, IconButton, MoneyField, TextButton } from "../../ui";
import type { useChange } from "./common";
import { useWay, WayFields } from "./pay";

type Pay = Schemas["PayWith"];
type Part = { pay: Pay; name: string; change: number };

/** How a sale is paid, in one way or several. Nothing is sent before the whole sum is together, so there is never half a sale. */
export function TakeDialog({ club, total, payers, sell, noDrawer, onDrawer, onTake, onClose }: {
  club: Schemas["Club"]; total: number; payers: Schemas["Payer"][]; sell: Pick<ReturnType<typeof useChange>, "busy" | "error" | "wrong">; noDrawer: boolean; onDrawer: () => void; onTake: (payments: Pay[], change: number) => void; onClose: () => void;
}) {
  const [parts, setParts] = useState<Part[]>([]);
  // How much of it is paid this way, once it is not everything.
  const [some, setSome] = useState<{ amount: number | null }>();
  const [missing, setMissing] = useState(false), [stopping, setStopping] = useState(false);
  const used = (id: string) => parts.reduce((sum, { pay }) => sum + (pay.method === "credit" && pay.payer_id === id ? pay.amount_minor : 0), 0);
  const its = useWay(club.id, payers.map((p) => ({ ...p, credit_minor: p.credit_minor - used(p.person_id) })), parts.length > 0 || Boolean(some));
  const { method, way, payer } = its, left = total - parts.reduce((sum, p) => sum + p.pay.amount_minor, 0);
  // Credit pays as far as it goes, and the rest is paid another way.
  const most = method?.code === "credit" ? Math.min(left, payer?.credit_minor ?? 0) : left, due = some ? some.amount ?? 0 : most;
  const given = method?.code === "cash" ? way.given : null, short = given !== null && given < due, held = parts.length > 0;
  const sum = (minor: number) => money(minor, club.currency);
  const wrong = (field: string) => (field === "reference" && missing ? "Write this down first." : held ? undefined : sell.wrong(field));
  // What was given so far lies on the counter and is written down nowhere yet.
  useEffect(() => {
    if (!held && !sell.busy) return;
    const stay = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", stay);
    return () => window.removeEventListener("beforeunload", stay);
  }, [held, sell.busy]);
  const next = (amount: number) => {
    const pay = its.payment(amount)?.[0];
    if (!pay || !method) return;
    if (method.asks && !pay.reference) { setMissing(true); return; }
    const change = given === null ? 0 : Math.max(0, given - amount);
    setMissing(false);
    if (amount === left) { onTake([...parts.map((p) => p.pay), pay], parts.reduce((all, p) => all + p.change, change)); return; }
    setParts([...parts, { pay, name: [method.name, pay.reference, payer?.name].filter(Boolean).join(", "), change }]);
    setSome(undefined);
    its.setWay({ method: its.ways.find((w) => w !== method)?.code ?? method.code, reference: "", payer: "", given: null });
  };
  if (stopping) {
    const back = parts.filter((p) => !p.pay.payer_id);
    return (
      <Dialog key="stop" title="Stop this payment?" onClose={() => setStopping(false)}>
        <p>Nothing has been sold or written down.</p>
        {back.length > 0 && <><p>Give back what you were given.</p><ul className="lines">{back.map((p, n) => <li key={n}><span><strong>{p.name}</strong></span>{sum(p.pay.amount_minor)}</li>)}</ul></>}
        <footer><Button onClick={onClose}>Stop</Button><Button kind="main" data-first onClick={() => setStopping(false)}>Go on</Button></footer>
      </Dialog>
    );
  }
  const close = () => { if (sell.busy) return; if (held) setStopping(true); else onClose(); };
  return (
    <Dialog key="take" title={`Take ${sum(total)}`} onClose={close}>
      <form noValidate onSubmit={(e) => e.preventDefault()} onInput={(e) => e.stopPropagation()}>
        {held && (
          <section className="taken-so-far" aria-label="Paid so far">
            <ul className="lines">{parts.map((p, n) => <li key={n}><span><strong>{p.name}</strong>{p.change > 0 && <small>Change {sum(p.change)}</small>}</span><span>{sum(p.pay.amount_minor)}</span><IconButton icon="close" size={14} label={`Remove ${p.name}`} onClick={() => { setParts(parts.filter((_, other) => other !== n)); setSome(undefined); }} /></li>)}</ul>
            <p role="status"><span>Left to pay</span><strong>{sum(left)}</strong></p>
          </section>
        )}
        <WayFields its={its} club={club} due={due} wrong={wrong} />
        {some && <MoneyField label="How much this way" currency={club.currency} value={some.amount} onChange={(amount) => setSome({ amount })} error={due <= most ? undefined : most < left ? `Only ${sum(most)} of credit is left.` : `Only ${sum(left)} is left to pay.`} />}
        {short && given > 0 && !some ? <TextButton onClick={() => next(given)}>Pay the rest another way</TextButton>
          : some ? <TextButton onClick={() => setSome(undefined)}>All of it this way</TextButton>
          : its.ways.length > 0 && <TextButton onClick={() => setSome({ amount: null })}>Pay only a part this way</TextButton>}
        {sell.error && (held || !sell.wrong("reference")) && <Failed error={sell.error} />}
        {noDrawer && <TextButton onClick={onDrawer}>Open the drawer</TextButton>}
        <footer><Button onClick={close}>Cancel</Button><Button kind="main" disabled={!method || due <= 0 || due > most || short} busy={sell.busy} onClick={() => next(due)}>{due < left ? "Add" : "Take"} {sum(due)}</Button></footer>
      </form>
    </Dialog>
  );
}
