import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../api";
import { count, date, local, many } from "../format";
import { useKept } from "../kept";
import { useMay } from "../session";
import { Button, Failed, Loading, More, Section, Tick, toast } from "../ui";

/** Tells one person from another of the same name. An email nobody has confirmed is in the sentence above already. */
function Who({ of }: { of: Schemas["AskPerson"] }) {
  const emails = of.emails.filter((e) => e.decided).map((e) => e.email);
  return <small><Link className="link" to={`/members/${of.id}`}>{of.name}</Link>, {of.birth_date ? `born ${date(of.birth_date)}` : "no birth date"}{of.is_new && ", new with this import"}{emails.length > 0 && `. ${emails.join(", ")}`}</small>;
}

type Row = Schemas["ImportAsk"];
/** What somebody says yes to. When any of it changes, nobody has looked at it yet. */
const shown = (r: Row) => JSON.stringify([r.says, r.holder?.emails, r.person.emails]);

/** Rights, emails and birth dates that came without a person who may decide them. Whoever allows them has seen them, so nothing is chosen at first. */
export function Waiting({ import: i }: { import: Schemas["Import"] }) {
  const client = useQueryClient(), writes = useMay("people.write");
  const path = { path: { id: i.id } };
  // Each as it was on the screen when it was ticked. That is what is sent, whatever has come since.
  const [on, setOn] = useState<Record<string, Row>>({});
  const q = useInfiniteQuery({
    queryKey: ["import-waiting", i.id], initialPageParam: undefined as string | undefined, refetchOnMount: "always",
    queryFn: ({ pageParam }) => ask(api.GET("/v1/imports/{id}/waiting", { params: { ...path, query: { after: pageParam } } })),
    getNextPageParam: (last) => (last.length === 100 ? last.at(-1)?.id : undefined),
  });
  const rows = q.data?.pages.flat() ?? [], still = (r: Row) => { const was = on[r.id]; return was && shown(was) === shown(r) ? was : undefined; };
  const chosen = rows.flatMap((r) => still(r) ?? []);
  const tick = (r: Row, yes: boolean) => setOn((all) => { const { [r.id]: _, ...rest } = all; return yes ? { ...rest, [r.id]: r } : rest; });
  const again = () => { for (const key of ["import-waiting", "import", "imports", "person", "people", "family", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const settle = useKept(
    async (allow: boolean, key) => {
      const all = { settled: 0, refused: [] as Schemas["AskProblem"][] };
      for (let at = 0; at < chosen.length; at += 100) {
        const some = chosen.slice(at, at + 100);
        // Its key is named after the first of them, because those before are gone from the list when this is sent again.
        // Harbor compares them with those it has by then, so nobody allows an email that was not here to read.
        const emails = some.flatMap(({ holder: h }) => (h ? [{ person_id: h.id, emails: h.emails.filter((e) => !e.decided).map((e) => e.email) }] : []));
        const done = await sure(() => api.POST("/v1/imports/{id}/waiting", { params: path, headers: { "idempotency-key": `${key["idempotency-key"]}-${allow}-${some[0]!.id}` }, body: { ids: some.map((r) => r.id), allow, emails } }));
        all.settled += done.settled;
        all.refused.push(...done.refused);
      }
      return all;
    },
    (done, allow) => { again(); if (done.settled) toast(`${count(done.settled)} ${allow ? "allowed" : "left out"}.`); },
    again,
  );
  const why = (id: string) => settle.data?.refused.find((r) => r.id === id)?.detail;
  const act = (allow: boolean) => { if (!settle.isPending) settle.mutate(allow); };
  return (
    <Section title={`${many(i.waiting, "row")} for a person to allow`}>
      <p>These give somebody rights over another person, give an email to somebody who has such rights, or change whether somebody is an adult. Everything else is loaded. Open the people and look before you choose. Allowing a right also says that every email of whoever gets it is theirs.</p>
      {settle.error && <Failed error={settle.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !rows.length ? <p className="quiet">Staff at the clubs of these people can see them.</p> : (
        <>
          <table className="log" aria-label="Rows to allow">
            <tbody>
              {rows.map((r) => (
                <tr key={r.id}>
                  <th scope="row">
                    {writes ? <Tick label={local(r.says)} checked={Boolean(still(r))} onChange={(e) => tick(r, e.target.checked)} /> : local(r.says)}
                    {r.holder && <Who of={r.holder} />}
                    <Who of={r.person} />
                    {on[r.id] && !still(r) && <small className="problem" role="status">This changed since you ticked it. Look at it again.</small>}
                    {why(r.id) && <small className="problem">{why(r.id)}</small>}
                  </th>
                </tr>
              ))}
            </tbody>
          </table>
          {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
          {writes && <div className="actions settle"><Button disabled={!chosen.length || settle.isPending} onClick={() => act(false)}>{chosen.length ? `Leave out ${count(chosen.length)}` : "Leave out"}</Button><Button kind="main" disabled={!chosen.length} busy={settle.isPending} onClick={() => act(true)}>{chosen.length ? `Allow ${count(chosen.length)}` : "Allow"}</Button></div>}
        </>
      )}
    </Section>
  );
}
