import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../../api";
import { Failed, Loading, Problem } from "../../ui";
import { dayThere, todayThere, when } from "./common";
import { useFloor } from "./line";
import { inColumn, isUnanswered } from "./why";

const unread = (reason: string) => reason === "not_read";

/** When somebody came before, through which door, and why not when they were not let in. `last` is the entry that was just written. */
export function LastEntries({ id, last }: { id: string; last?: string }) {
  const q = useQuery({ queryKey: ["entries", "last", id, last], queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { person_id: id, limit: 3 } } })) });
  return (
    <section className="desk-last" aria-label="Last entries">
      <h2>Last entries</h2>
      {q.error && <Failed error={q.error} again={() => q.refetch()} />}
      {!q.data && !q.error && <Loading rows={2} />}
      {q.data && !q.data.entries.length && <p className="quiet">This is the first visit.</p>}
      <ul>
        {q.data?.entries.map((e) => (
          <li key={e.id}>
            <time dateTime={e.happened_at}>{when(e.happened_at, e.time_zone)}</time>
            <span>{e.point ?? "Front desk"}</span>
            {e.undone ? <span>Undone</span> : e.let_in ? <span>{e.overruled ? "Let in" : isUnanswered(e.reason) ? "Without an answer" : "Came in"}</span> : <Problem>{unread(e.reason) ? "Not read" : "Not let in"}</Problem>}
            <span title={e.note ?? (e.let_in && !isUnanswered(e.reason) ? undefined : inColumn(e.words))}>{e.note ?? (e.let_in ? "" : inColumn(e.words))}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Cards that were not read and people who were refused today, without anybody who stands at the left. */
export function NotLetIn({ club }: { club: string }) {
  const floor = useFloor(club).data, left = new Set([...(floor?.waiting ?? []), ...(floor?.came_in ?? [])].map((p) => p.person_id));
  const q = useQuery({ queryKey: ["entries", "refused", club], refetchInterval: 15_000, queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { club_id: club, let_in: false, limit: 20 } } })) });
  const rows = q.data?.entries.filter((e) => dayThere(e.happened_at, e.time_zone) === todayThere(e.time_zone) && !(e.person_id && left.has(e.person_id))).slice(0, 5);
  if (!rows?.length) return null;
  return (
    <section className="desk-last" aria-label="Not let in">
      <h2>Not let in</h2>
      <ul>
        {rows.map((e) => (
          <li key={e.id} className="named">
            <time dateTime={e.happened_at}>{when(e.happened_at, e.time_zone)}</time>
            <span>{e.name ?? (unread(e.reason) ? "Card not read" : "Nobody's card")}</span>
            <span>{e.point ?? "Front desk"}</span>
            <span title={e.note ?? undefined}>{e.note ?? (unread(e.reason) ? "" : inColumn(e.words))}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
