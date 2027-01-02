import { useQuery } from "@tanstack/react-query";
import api, { ask, type Schemas } from "../../api";
import { pastIn } from "../../format";
import { Failed, Loading } from "../../ui";
import { clockThere, dayThere, todayThere, when } from "./common";
import { useFloor } from "./line";
import { inColumn, isForManager, isUnanswered, shortWhy } from "./why";

const unread = (reason: string) => reason === "not_read";
/** The time of a visit of today, and the day with any other. */
const visited = (text: string, zone: string) => (dayThere(text, zone) === todayThere(zone) ? clockThere : pastIn)(text, zone);
const why = (e: Pick<Schemas["EntryRow"], "let_in" | "reason" | "words">) => ((e.let_in && !isUnanswered(e.reason)) || unread(e.reason) ? undefined : e.reason === "owes" || isForManager(e.reason) ? shortWhy(e.reason) : inColumn(e.words));

/** When somebody came before, through which door, and what was in the way when they were not checked in. `last` is the entry the answer above speaks of. */
export function LastEntries({ id, last }: { id: string; last?: string }) {
  const q = useQuery({ queryKey: ["entries", "last", id, last], queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { person_id: id, limit: 4 } } })) });
  const before = q.data?.entries.filter((e) => e.id !== last).slice(0, 3);
  return (
    <section className="desk-last" aria-label="Recent check-ins">
      <h2>Recent check-ins</h2>
      {q.error && <Failed error={q.error} again={() => q.refetch()} />}
      {!q.data && !q.error && <Loading rows={2} />}
      {before && !before.length && <p className="quiet">This is the first visit.</p>}
      <ul>
        {before?.map((e) => (
          <li key={e.id}>
            <time dateTime={e.happened_at}>{visited(e.happened_at, e.time_zone)}</time>
            <span>{e.point ?? "Front desk"}</span>
            {e.undone ? <span>Undone</span> : e.let_in ? <span>{e.overruled ? "Checked in anyway" : "Checked in"}</span> : <span className="stands">{unread(e.reason) ? "Not read" : "Not checked in"}</span>}
            <span title={e.note ?? why(e)}>{e.note ?? why(e)}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Cards that were not read and people who were not checked in today, without anybody who stands at the left. The next guest can read this, so no sum stands here. */
export function NotLetIn({ club }: { club: string }) {
  const floor = useFloor(club).data, left = new Set([...(floor?.waiting ?? []), ...(floor?.came_in ?? [])].map((p) => p.person_id));
  const q = useQuery({ queryKey: ["entries", "refused", club], refetchInterval: 15_000, queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { club_id: club, let_in: false, limit: 20 } } })) });
  const rows = q.data?.entries.filter((e) => dayThere(e.happened_at, e.time_zone) === todayThere(e.time_zone) && !(e.person_id && left.has(e.person_id))).slice(0, 5);
  if (!rows?.length) return null;
  return (
    <section className="desk-last" aria-label="Not checked in">
      <h2>Not checked in</h2>
      <ul>
        {rows.map((e) => (
          <li key={e.id} className="named">
            <time dateTime={e.happened_at}>{when(e.happened_at, e.time_zone)}</time>
            <span>{e.name ?? (unread(e.reason) ? "Card not read" : "Unknown card")}</span>
            <span>{e.point ?? "Front desk"}</span>
            <span title={e.note ?? undefined}>{e.note ?? (unread(e.reason) ? "" : shortWhy(e.reason))}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
