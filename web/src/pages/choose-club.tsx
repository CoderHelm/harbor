import { type ReactNode, useState } from "react";
import { useClub } from "../club";
import { count } from "../format";
import { Icon, List, Loading, Section } from "../ui";

const SHOWN = 10;
/** The clubs this device was at last: here, for a page of one club, and in the switch at the top. */
const lately = (last?: string) => [last, ...(JSON.parse(localStorage.getItem("harbor-scopes") ?? "[]") as string[]).flatMap((id) => (id.startsWith("club:") ? id.slice(5) : []))];

/** For a page that shows one club while all of them are chosen: the clubs themselves, the last ones first. Pressing one chooses it in the bar, as there. */
export function ChooseClub({ children }: { children: ReactNode }) {
  const { clubs, last, choose } = useClub(), [text, setText] = useState("");
  if (!clubs.length) return <Loading rows={4} />;
  const words = text.toLowerCase().split(/\s+/).filter(Boolean), before = lately(last?.id), place = (id: string) => { const n = before.indexOf(id); return n < 0 ? before.length : n; };
  const fit = clubs.filter((c) => words.every((w) => c.name.toLowerCase().includes(w))).sort((a, b) => place(a.id) - place(b.id) || a.name.localeCompare(b.name)), hits = fit.slice(0, SHOWN);
  const go = (id: string) => { choose(id); document.querySelector<HTMLElement>("main h1")?.focus(); };
  return (
    <Section title="Choose a club">
      <p className="quiet because">{children}</p>
      {clubs.length > SHOWN && <div className="tool-row plain because"><span className="search-in"><Icon name="search" size={16} /><input type="search" aria-label="Find a club" placeholder="Find a club" value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && hits[0]) go(hits[0].id); }} autoComplete="off" spellCheck={false} /></span></div>}
      {hits.length ? <List label="Clubs" first="Club" rows={hits} id={(c) => c.id} name={(c) => c.name} open={(c) => go(c.id)} columns={[]} /> : <p className="quiet" role="status">No club by that name.</p>}
      {fit.length > hits.length && <p className="hint" role="status">{count(fit.length - hits.length)} more. Type a few letters.</p>}
    </Section>
  );
}
