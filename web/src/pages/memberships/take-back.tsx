import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { date, money } from "../../format";
import { Button, Dialog, Failed, Loading, toast } from "../../ui";
import { type Entry, nameOf, useUndo } from "./data";

/** After these somebody stays or pays something else, so it is said first. */
const asks = ["cancel", "buy_out", "price"];

/** How it goes on without the change, in one sentence. */
function then(kind: string, { currency, outlook: { ends_on, next_payment: next, no_last_day } }: Schemas["Undoing"]) {
  const first = kind === "price" ? "The price stays as it is" : ends_on ? `They stay until ${date(ends_on)}` : "They stay";
  return `${first}, and ${next ? `the next bill is on ${date(next.on)}: ${money(next.amount_minor, currency)}` : no_last_day ? "Harbor bills nothing until someone adds the last day the other system billed" : "no bill is planned"}.`;
}

/** Takes back a planned change and says so. One that ends a membership or sets its price asks first, in the dialog that comes with it. */
export function useTakeBack() {
  const undo = useUndo(), [asked, setAsked] = useState<{ e: Entry; done?: () => void }>();
  const now = async (e: Entry, done?: () => void) => {
    try {
      await undo({ id: e.id, version: e.version! });
      toast(`${nameOf(e)} on ${date(e.on)} was cancelled.`);
      done?.();
    } catch (error) {
      toast(error instanceof Error ? error.message : "That could not be undone.");
    }
  };
  const takeBack = (e: Entry, done?: () => void) => { if (asks.includes(e.kind)) setAsked({ e, done }); else void now(e, done); };
  return [takeBack, asked && <Sure key={asked.e.id} e={asked.e} onClose={() => setAsked(undefined)} onSure={async () => { await now(asked.e, asked.done); setAsked(undefined); }} />] as const;
}

function Sure({ e, onSure, onClose }: { e: Entry; onSure: () => Promise<void>; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const q = useQuery({ queryKey: ["preview", "undo", e.id, e.version], queryFn: () => ask(api.GET("/v1/membership-changes/{id}/undo", { params: { path: { id: e.id } } })), staleTime: 0, retry: false });
  return (
    <Dialog title={`Undo: ${nameOf(e).toLowerCase()} on ${date(e.on)}`} onClose={onClose}>
      <form onSubmit={(x) => { x.preventDefault(); if (busy || !q.data) return; setBusy(true); void onSure(); }}>
        {q.error ? <Failed error={q.error} /> : q.data ? <p>{then(e.kind, q.data)}</p> : <Loading rows={1} />}
        <footer><Button onClick={onClose}>Keep it</Button><Button type="submit" kind="main" busy={busy} disabled={!q.data}>Undo this change</Button></footer>
      </form>
    </Dialog>
  );
}
