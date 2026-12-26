import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState, useSyncExternalStore } from "react";
import type { Schemas } from "../../api";
import { money } from "../../format";
import { useSession } from "../../session";
import { TextButton } from "../../ui";
import { clockThere } from "./common";
import { allSent, askAgain, forget, handedOver, idOf, listen, lost, open, type Sent, type SentSale, tooOld } from "./unanswered";

type Club = Schemas["Club"];
const FRESH = ["stock", "sales", "list", "drawers", "person"];

/** Sales and returns whose answer was lost. Harbor is asked until it is known how they ended. */
export function LastSales({ clubs, quiet, onShow, onBack }: {
  clubs: Club[]; /** Something new is in the basket. */ quiet?: boolean; onShow?: () => void; /** Takes a sale that was not made. */ onBack?: (sent: SentSale) => void;
}) {
  const all = useSyncExternalStore(listen, allSent), client = useQueryClient(), by = useSession().data?.id, [read, setRead] = useState<string[]>([]);
  const at = (s: Sent) => clubs.find((c) => c.id === s.club), here = by ? lost(all).filter(at) : [];
  const mine = here.filter((s) => s.by === by), others = here.filter((s) => s.by !== by && open(s) && !read.includes(idOf(s)));
  const waits = mine.some(open), any = mine.length + others.length > 0, ended = mine.filter((s) => s.sale).length, ids = clubs.map((c) => c.id).join();
  useEffect(() => {
    if (!waits) return;
    let over = false, timer = 0;
    const turn = async (wait: number) => {
      for (const sent of lost().filter((s) => s.by === by && ids.includes(s.club) && open(s))) { await askAgain(sent); if (over) return; }
      timer = window.setTimeout(() => turn(Math.min(wait * 2, 15_000)), wait);
    };
    void turn(2_000);
    return () => { over = true; clearTimeout(timer); };
  }, [waits, by, ids]);
  useEffect(() => { if (ended) for (const k of FRESH) client.invalidateQueries({ queryKey: [k] }); }, [ended, client]);
  // On a small screen this is behind a button.
  useEffect(() => { if (any) onShow?.(); }, [any]);
  return (
    <>
      {others.map((s) => (
        <div key={idOf(s)} className="desk-sold unsold" role="status">
          <strong>{"of" in s ? "A return" : "A sale"} by whoever was signed in before, at {clockOf(s, at(s)!)}, has no answer yet</strong>
          <p>Look in Sales before you do it again.</p>
          <footer><TextButton onClick={() => setRead([...read, idOf(s)])}>Close</TextButton></footer>
        </div>
      ))}
      {mine.map((s) => <Last key={idOf(s)} sent={s} club={at(s)!} quiet={quiet} onBack={onBack} />)}
    </>
  );
}

const clockOf = (s: Sent, club: Club) => clockThere(new Date(s.at).toISOString(), club.time_zone);

function Last({ sent: s, club, quiet, onBack }: { sent: Sent; club: Club; quiet?: boolean; onBack?: (sent: SentSale) => void }) {
  const sum = (minor: number) => money(minor, club.currency), at = clockOf(s, club), back = "of" in s, what = `the ${back ? "return" : "sale"} of ${sum(s.total)} at ${at}`;
  if (s.sale) return quiet ? null : (
    <div className="desk-sold" role="status">
      <strong>{back ? `${sum(s.total)} given back` : s.change > 0 ? `Change ${sum(s.change)}` : `Sold for ${sum(s.total)}`}</strong><small>Receipt {s.sale.number}, {back ? "return" : "sale"} of {at}</small>
    </div>
  );
  if (s.no) return (
    <div className="desk-sold unsold" role="alert">
      <strong>T{what.slice(1)} was not {back ? "saved" : "made"}</strong>
      <p>{s.no}</p>
      <p>{back ? `Nothing on receipt ${s.receipt} has changed. Start the return again.` : handedOver(s) ? "Give back what you were given, or sell it again." : s.body.payments.length > 1 ? "Give back any cash or check you were given, or sell it again." : "Sell it again if they still want it."}</p>
      <footer>{!back && !quiet && onBack && <TextButton onClick={() => { onBack(s); forget(s); }}>Put it back in the basket</TextButton>}<TextButton onClick={() => forget(s)}>Close</TextButton></footer>
    </div>
  );
  return (
    <div className="desk-sold unsold" role="status">
      <strong>Harbor has not said yet whether {what} was {back ? "saved" : "made"}</strong>
      {tooOld(s) ? <><p>Look for it in Sales before you do it again.</p><footer><TextButton onClick={() => forget(s)}>Close</TextButton></footer></> : <p>It is asked again until it answers. {back ? "Do not give the money back a second time." : "Do not sell it again."}{s.change > 0 && ` The change is ${sum(s.change)}.`}</p>}
    </div>
  );
}
