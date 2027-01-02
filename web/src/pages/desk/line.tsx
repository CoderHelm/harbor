import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { count } from "../../format";
import { Failed, Icon, Loading } from "../../ui";
import { sayTime } from "../schedule/plan";
import { clockThere, Face } from "./common";
import { ofStranger, shortWhy } from "./why";
import { DESK_WINDOW } from "./window";

type Waiting = Schemas["InLine"];
export type Sent = Schemas["SentHere"];
/** With more than this at the desk, the same reasons stand together. */
const MANY = 8;

export const useFloor = (club: string) => useQuery({ queryKey: ["floor", club], refetchInterval: 5_000, networkMode: "always", queryFn: () => ask(api.GET("/v1/desk/floor", { signal: AbortSignal.timeout(10_000), params: { query: { club_id: club, desk_id: DESK_WINDOW } } })) });

/** Those of one reason together, the reason of whoever came last on top. */
function grouped(waiting: Waiting[]) {
  const by = new Map<string, Waiting[]>();
  for (const w of [...waiting].sort((a, b) => b.since.localeCompare(a.since))) by.set(shortWhy(w.reason), [...(by.get(shortWhy(w.reason)) ?? []), w]);
  return [...by];
}

const said = (e: Schemas["CameIn"]) => [
  e.times > 1 && "Again", e.how === "guest" && "Guest", e.note ? `Checked in anyway: ${e.note}` : e.class && `${e.class}, ${sayTime(e.class_starts_local!.slice(11))}`, e.photo_needed && "Photo needed",
].filter(Boolean).join(", ");

/** Left on the desk: who waits, and who came in. */
export function Line({ club, open, folds, sent, onSent, onOpen }: { club: Schemas["Club"]; open?: string; /** Whom a screen sent here and Harbor knows no member for. */ sent: Sent[]; onSent: (s: Sent) => void; /** Something is open, so on a phone the lists are one line to press. */ folds: boolean; onOpen: (id: string, name: string, came?: Schemas["CameIn"]) => void }) {
  const floor = useFloor(club.id);
  const [shown, setShown] = useState(false);
  const waiting = floor.data?.waiting ?? [], came = floor.data?.came_in ?? [], groups = waiting.length > MANY ? grouped(waiting) : [];
  const twins = new Set(waiting.map((w) => w.name).filter((name, n, all) => all.indexOf(name) !== n));
  const row = (w: Waiting, says: boolean) => (
    <li key={w.person_id}>
      <button type="button" className="line-row" aria-current={w.person_id === open || undefined} onClick={() => onOpen(w.person_id, w.name)}>
        <Face id={w.person_id} name={w.name} photo={w.photo} />
        <span><strong>{w.name}</strong>{twins.has(w.name) && w.born_in && <small>Born {w.born_in}</small>}{w.taken_by && !w.mine ? <small>{w.taken_by.split(" ")[0]} is helping</small> : says && <small>{shortWhy(w.reason)}</small>}</span>
        <time>{clockThere(w.since, club.time_zone)}</time>
      </button>
    </li>
  );
  const here = waiting.length + sent.length;
  const stranger = (s: Sent) => (
    <li key={s.entry_id}>
      <button type="button" className="line-row" onClick={() => onSent(s)}>
        <span className="face"><Icon name={s.guest ? "people" : "billing"} size={16} /></span>
        <span><strong>{s.guest?.name ?? ofStranger(s.reason)}</strong><small>{s.guest ? "Guest" : "Scanned at the entrance"}</small></span>
        <time>{clockThere(s.happened_at, club.time_zone)}</time>
      </button>
    </li>
  );
  // Whoever was just sent here stands on top.
  const newest = (all: { at: string; row: ReactNode }[]) => <ul>{all.sort((a, b) => b.at.localeCompare(a.at)).map((r) => r.row)}</ul>;
  const strangers = sent.map((s) => ({ at: s.happened_at, row: stranger(s) }));
  return (
    <aside className={folds && !shown ? "desk-line folded" : "desk-line"} aria-label="People">
      {folds && <button type="button" className="line-fold" aria-expanded={shown} onClick={() => setShown(!shown)}><span>At the desk {count(here)}, checked in {count(floor.data?.in_today ?? 0)}</span><Icon name="down" size={16} /></button>}
      <section aria-label="At the desk">
        <h2>At the desk<span>{here > 0 && count(here)}</span></h2>
        {floor.error && !floor.data && <Failed error={floor.error} again={() => floor.refetch()} />}
        {!floor.data && !floor.error && <Loading rows={3} />}
        {floor.data && !here && <p className="quiet">Nobody is waiting.</p>}
        <div className="desk-scroll">
          {groups.length > 1
            ? <>{strangers.length > 0 && newest(strangers)}{groups.map(([why, all]) => <div key={why} className="line-group"><h3>{why}<span>{all.length}</span></h3>{newest(all.map((w) => ({ at: w.since, row: row(w, false) })))}</div>)}</>
            : here > 0 && newest([...waiting.map((w) => ({ at: w.since, row: row(w, true) })), ...strangers])}
        </div>
      </section>
      <section aria-label="Checked in">
        <h2>Checked in<span>{floor.data && floor.data.in_today > 0 && `${count(floor.data.in_today)} today`}</span></h2>
        {floor.data && !came.length && <p className="quiet">Nobody yet today.</p>}
        <div className="desk-scroll">
          {came.length > 0 && (
            <ul>{came.map((e) => {
              const inside = <><Icon name="check" size={16} /><span><span className="name">{e.name}</span>{said(e) && <small>{said(e)}</small>}</span><time>{clockThere(e.happened_at, club.time_zone)}</time></>;
              return <li key={e.entry_id}>{e.person_id ? <button type="button" className="line-row in" aria-current={e.person_id === open || undefined} onClick={() => onOpen(e.person_id!, e.name ?? "", e)}>{inside}</button> : <div className="line-row in">{inside}</div>}</li>;
            })}</ul>
          )}
        </div>
      </section>
    </aside>
  );
}
