import { type ReactNode, useEffect } from "react";
import type { Schemas } from "../../api";
import { date, money } from "../../format";
import { inWords } from "../schedule/data";
import { Face } from "./common";
import { shortWhy } from "./why";

export type Hit = { id: string; do: () => void; row: ReactNode };

export const personHit = (p: Schemas["FoundPerson"], go: () => void): Hit => ({
  id: p.person_id, do: go,
  row: (
    <>
      <Face id={p.person_id} name={p.name} photo={p.photo} />
      <span><strong>{p.name}</strong><small>{[p.plan ?? "No membership", p.home_club].filter(Boolean).join(", ")}</small></span>
      <span className="hit-born">{p.birth_date ? date(p.birth_date) : "No birth date"}</span>
      <span className={p.allowed ? "hit-may yes" : "hit-may no"} title={p.allowed ? undefined : inWords(p.words)}>{p.allowed ? "May come in" : shortWhy(p.reason)}</span>
    </>
  ),
});
export const guestHit = (g: Schemas["Guest"], go: () => void): Hit => ({
  id: g.id, do: go,
  row: <><Face id={g.id} name={g.name} /><span><strong>{g.name}</strong><small>{g.host ? `Guest of ${g.host}` : "Guest"}</small></span><span className="hit-born">Today</span><span className="hit-may">{g.used_at ? "Came in" : "Expected"}</span></>,
});
export const itemHit = (i: Schemas["Shelf"], go: () => void): Hit => ({
  id: i.id, do: go,
  row: <><span className="face" aria-hidden="true" /><span><strong>{i.name}</strong><small>{i.category ?? "Item"}</small></span><span className="hit-born">{i.counted ? `${i.on_hand} left` : ""}</span><span className="hit-may">{money(i.price_minor, i.currency)}</span></>,
});

/** What matches the letters typed so far. The arrow keys move, and Enter opens the one in hand. */
export function Found({ hits, hand, onHand, none }: { hits: Hit[]; hand: number; onHand: (n: number) => void; none?: ReactNode }) {
  useEffect(() => { document.getElementById(`found-${hand}`)?.scrollIntoView({ block: "nearest" }); }, [hand]);
  return (
    <>
      <ul id="found" role="listbox" aria-label="Found" className="hits">
        {hits.map((h, n) => <li key={h.id} id={`found-${n}`} role="option" aria-selected={n === hand} onMouseMove={() => onHand(n)} onClick={h.do}>{h.row}{n === hand && <kbd>Enter</kbd>}</li>)}
      </ul>
      {!hits.length && none && <p className="quiet hits-none" role="status">{none}</p>}
    </>
  );
}
