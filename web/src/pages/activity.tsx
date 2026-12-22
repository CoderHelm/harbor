import { useInfiniteQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { ago, count, date, moment } from "../format";
import { scheduleWords } from "./schedule/words";
import { Button, Empty, Failed, Loading, Page } from "../ui";

type AuditEntry = Schemas["AuditEntry"];
const fields: Record<string, string> = { first_name: "first name", last_name: "last name", preferred_name: "preferred name", birth_date: "birth date", category: "category", home_club: "home club" };
const show = (field: string, v: unknown) => (v == null ? "empty" : field === "birth_date" ? date(String(v)) : String(v));

function sentence(e: AuditEntry, own?: boolean) {
  const after = (e.after ?? {}) as Record<string, number | string>;
  switch (e.action) {
    case "person.created": return "added";
    case "person.updated": return "changed";
    case "note.added": return "wrote a note about";
    case "session.started": return "signed in";
    case "import.started": return "sent files to move in";
    case "import.finished": return `moved data in: ${count(Number(after.created ?? 0))} new, ${count(Number(after.updated ?? 0))} changed, ${count(Number(after.refused ?? 0))} refused`;
    case "export.started": return "took a copy of everything";
    case "update.asked": return `asked for the update to ${after.version}`;
    default: return scheduleWords(e.action, after, (e.before ?? {}) as Record<string, unknown>, !!e.person_id && !own) ?? e.action;
  }
}

/** One line of the audit log, in words. `own` leaves out the person when the page is about them. */
export function Entry({ entry: e, own }: { entry: AuditEntry; own?: boolean }) {
  const who = String((e.actor as { name?: string }).name ?? "Harbor");
  const changed = e.action === "person.updated" ? Object.keys((e.after ?? {}) as object) : [];
  const name = e.person_name ?? "someone";
  return (
    <li>
      <p>
        <strong>{who}</strong> {own && e.action === "person.created" ? "added this person" : own && e.action === "note.added" ? "wrote a note" : own && changed.length ? "made a change" : sentence(e, own)}
        {!own && e.person_id && <> <Link to={`/members/${e.person_id}`}>{name}</Link></>}
        {e.subject_type === "import" && <> <Link to={`/move/${e.subject_id}`}>See it</Link></>}
      </p>
      {changed.map((f) => <p key={f} className="sub change">{fields[f] ?? f}: <del>{show(f, (e.before as Record<string, unknown>)?.[f])}</del> to <ins>{show(f, (e.after as Record<string, unknown>)?.[f])}</ins></p>)}
      <time className="sub" dateTime={e.occurred_at} title={moment(e.occurred_at)}>{ago(e.occurred_at)}</time>
    </li>
  );
}

export function Activity() {
  const q = useInfiniteQuery({
    queryKey: ["audit"], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/audit-log", { params: { query: { after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const entries = q.data?.pages.flatMap((p) => p.entries) ?? [];
  return (
    <Page title="Activity" about="Everything people and programs changed. It cannot be edited, by anyone.">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={10} /> : !entries.length ? <Empty title="Nothing has happened yet" /> : <div className="panel narrow"><ol className="entries">{entries.map((e) => <Entry key={e.id} entry={e} />)}</ol>{q.hasNextPage && <div className="more"><Button busy={q.isFetchingNextPage} onClick={() => q.fetchNextPage()}>Show more</Button></div>}</div>}
    </Page>
  );
}
