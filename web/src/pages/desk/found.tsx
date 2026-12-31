import { type ReactNode, useEffect } from "react";
import type { Schemas } from "../../api";
import { count, date, money } from "../../format";
import { inWords } from "../schedule/data";
import { Face } from "./common";
import { isForManager, shortWhy } from "./why";

/** The letters that were typed, where they stand in a name. One or two count only where a word begins, as in the search itself. */
export function Marked({ text, typed }: { text: string; typed: string }) {
  const low = text.toLowerCase(), look = typed.trim().toLowerCase();
  const at = look.length > 2 || low.startsWith(look) ? low.indexOf(look) : low.indexOf(` ${look}`) + 1;
  // Some letters grow when they are made small, and then the places are not the same.
  if (!look || at < 0 || low.length !== text.length || !low.startsWith(look, at)) return text;
  return <>{text.slice(0, at)}<mark>{text.slice(at, at + look.length)}</mark>{text.slice(at + look.length)}</>;
}

const whole: Record<string, string> = { phone: "Same phone number", email: "Same email", number: "By member number" };
const part: Record<string, string> = { phone: "By phone number", email: "By email", number: "By member number" };

export type Hit = { id: string; do: () => void; row: ReactNode };

export const personHit = (p: Schemas["FoundPerson"], typed: string, go: () => void): Hit => ({
  id: p.person_id, do: go,
  row: (
    <>
      <Face id={p.person_id} name={p.name} photo={p.photo} />
      <span><strong><Marked text={p.name} typed={typed} /></strong><small>{[p.plan ?? "No membership", p.home_club, (p.same ? whole : part)[p.matched]].filter(Boolean).join(", ")}</small></span>
      <span className="hit-born">{p.here_today ? "Here today" : p.birth_date && date(p.birth_date)}</span>
      <span className={p.allowed ? "hit-may yes" : "hit-may no"} title={p.allowed || isForManager(p.reason) ? undefined : inWords(p.words)}>{p.allowed ? shortWhy("ok") : shortWhy(p.reason)}</span>
    </>
  ),
});
export const guestHit = (g: Schemas["Guest"], go: () => void): Hit => ({
  id: g.id, do: go,
  row: <><Face id={g.id} name={g.name} /><span><strong>{g.name}</strong><small>{g.host ? `Guest of ${g.host}` : "Guest"}</small></span><span className="hit-born">Today</span><span className="hit-may">{g.used_at ? "Checked in" : "Expected"}</span></>,
});
export const itemHit = (i: Schemas["Shelf"], go: () => void): Hit => ({
  id: i.id, do: go,
  row: <><span className="face" aria-hidden="true" /><span><strong>{i.name}</strong><small>{i.category ?? "Item"}</small></span><span className="hit-born">{i.counted ? `${i.on_hand} left` : ""}</span><span className="hit-may">{money(i.price_minor, i.currency)}</span></>,
});

/** What matches the letters typed so far. The arrow keys move, and Enter opens the one in hand. */
export function Found({ hits, hand, onHand, none, of }: { hits: Hit[]; hand: number; onHand: (n: number) => void; none?: ReactNode; /** How many people match. */ of?: { shown: number; total: number; more: boolean } }) {
  useEffect(() => { document.getElementById(`found-${hand}`)?.scrollIntoView({ block: "nearest" }); }, [hand]);
  return (
    <>
      <ul id="found" role="listbox" aria-label="Found" className="hits">
        {hits.map((h, n) => <li key={h.id} id={`found-${n}`} role="option" aria-selected={n === hand} onMouseMove={() => onHand(n)} onClick={h.do}>{h.row}{n === hand && <kbd>Enter</kbd>}</li>)}
      </ul>
      {of && of.total > of.shown && <p className="quiet hits-more" role="status">{of.shown} of {of.more ? "more than " : ""}{count(of.total)}. Keep typing.</p>}
      {!hits.length && none && <p className="quiet hits-none" role="status">{none}</p>}
    </>
  );
}
