import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../../api";
import { Failed, Loading, Problem } from "../../ui";
import { inWords } from "../schedule/data";
import { unread, whose } from "./entries";
import { when } from "./common";

/**
 * When somebody came before, through which door, and why not when they were not let in. `last` is the entry that was just written.
 * With a club instead of a person it is whoever came there last, with the cards that told nothing.
 */
export function LastEntries({ id, club, last }: { id?: string; club?: string; last?: string }) {
  const q = useQuery({ queryKey: ["entries", "last", id ?? club, last], queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { person_id: id, club_id: club, limit: 5 } } })) });
  return (
    <section className="desk-last" aria-label="Last entries">
      <h2>Last entries</h2>
      {q.error && <Failed error={q.error} again={() => q.refetch()} />}
      {!q.data && !q.error && <Loading rows={2} />}
      {q.data && !q.data.entries.length && <p className="quiet">{club ? "Nobody has come in yet." : "This is the first visit."}</p>}
      <ul>
        {q.data?.entries.map((e) => (
          <li key={e.id} className={club && "named"}>
            <time dateTime={e.happened_at}>{when(e.happened_at, e.time_zone)}</time>
            {club && <span>{whose(e)}</span>}
            <span>{e.point ?? "Front desk"}</span>
            {e.undone ? <span>Undone</span> : e.let_in ? <span>{e.overruled ? "Let in" : "Came in"}</span> : <Problem>{unread(e) ? "Not read" : "Not let in"}</Problem>}
            <span title={e.note ?? (e.let_in ? undefined : inWords(e.words))}>{e.note ?? (e.let_in ? "" : inWords(e.words))}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
