import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas, sure } from "../../api";
import { dayAt, useClub } from "../../club";
import { date, local, many, money } from "../../format";
import { useOpen, useSearch } from "../../kept";
import { Button, Empty, Failed, Field, Filters, List, Loading, Page, TextButton } from "../../ui";
import { Ask, useSave, wrongIn } from "./saving";

type Exception = Schemas["MembershipException"];
type Answer = { exception: Exception; approved: boolean };

const states: Record<string, string> = { waiting: "Waiting for approval", made: "Done", refused: "Refused" };
const over = (e: Exception) => [e.gives_up_minor > 0 && `${money(e.gives_up_minor, e.currency)} not paid`, e.over_days > 0 && `${many(e.over_days, "day")} over`].filter(Boolean).join(", ");

function Answering({ exception: e, approved, onClose }: Answer & { onClose: () => void }) {
  const open = useOpen(), [note, setNote] = useState("");
  const save = useSave(
    (key) => sure(() => api.POST("/v1/membership-exceptions/{id}/answer", { params: { path: { id: e.id } }, headers: key, body: { approved, note: note || null } })),
    () => { if (open()) onClose(); }, () => (approved ? `${e.title} for ${e.person ?? "nobody"} is approved.` : `${e.title} for ${e.person ?? "nobody"} is refused.`),
  );
  const wrong = wrongIn(save);
  return (
    <Ask title={approved ? "Approve the exception" : "Refuse the exception"} button={approved ? "Approve" : "Refuse"} save={save} ready={approved || note.trim() !== ""} onClose={onClose} fields={["note"]}>
      <p>{e.title} for {e.person ?? "nobody"}, {e.club}. {local(e.text)}</p>
      <ul>{e.broken.map((b) => <li key={b}>{local(b)}</li>)}</ul>
      <p className="quiet">{e.asked_by} asked: {e.reason}</p>
      <Field label={approved ? "Note" : "Why not"} optional={approved} value={note} onChange={(x) => setNote(x.target.value)} error={wrong("note")} maxLength={500} autoComplete="off" />
    </Ask>
  );
}

/** What was done against the rules, and what waits for a second person. */
export function Exceptions() {
  const { clubs, id: club } = useClub();
  const [query, setQuery] = useSearch();
  const [answering, setAnswering] = useState<Answer>();
  const state = query.get("state") ?? "";
  const q = useInfiniteQuery({
    queryKey: ["exceptions", club, state], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/membership-exceptions", { params: { query: { club_id: club || undefined, state: state || undefined, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const rows = q.data?.pages.flatMap((p) => p.exceptions) ?? [], waiting = q.data?.pages[0]?.waiting ?? 0;
  const show = (value: string) => setQuery(value ? { state: value } : {}, { replace: true });
  return (
    <Page title="Exceptions" about={q.data && (waiting > 0 ? `${many(waiting, "exception")} waiting for approval.` : "Changes to memberships that went against the rules.")}>
      <Filters><select aria-label="State" value={state} onChange={(e) => show(e.target.value)}><option value="">Any state</option>{Object.entries(states).map(([code, name]) => <option key={code} value={code}>{name}</option>)}</select></Filters>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? (
        state ? <Empty title="No exceptions in this state" action={<Button onClick={() => show("")}>Show all</Button>} /> : <Empty title="No exceptions">When somebody goes against a rule for freezing, leaving or changing plan, it shows here.</Empty>
      ) : (
        <List
          label="Exceptions" first="Member" rows={rows} old={q.isPlaceholderData} id={(e) => e.id} name={(e) => e.person ?? "Nobody"} sub={(e) => e.club} to={(e) => `/members/${e.person_id}`} short={(e) => `${e.title}, ${states[e.state]}`}
          columns={[
            { name: "Change", cell: (e) => <>{e.title}<small>{e.broken.map(local).join(" ")}</small></> },
            { name: "Against the rules", cell: (e) => over(e) },
            { name: "Asked by", cell: (e) => <>{e.asked_by}<small>{date(dayAt(e.asked_at, clubs, clubs.find((c) => c.id === e.club_id)))}. {e.reason}</small></> },
            { name: "State", cell: (e) => <>{states[e.state]}{e.answered_by && <small>{e.answered_by}{e.note && `: ${e.note}`}</small>}</> },
            { name: "Answer", quiet: true, right: true, phone: true, cell: (e) => e.yours_to_answer && <span className="answers">
              <TextButton aria-label={`Approve ${e.title} for ${e.person ?? "nobody"}`} onClick={() => setAnswering({ exception: e, approved: true })}>Approve</TextButton>
              <TextButton aria-label={`Refuse ${e.title} for ${e.person ?? "nobody"}`} onClick={() => setAnswering({ exception: e, approved: false })}>Refuse</TextButton>
            </span> },
          ]}
          more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined}
        />
      )}
      {answering && <Answering {...answering} onClose={() => setAnswering(undefined)} />}
    </Page>
  );
}
