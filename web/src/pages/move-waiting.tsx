import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, once, type Schemas, sure } from "../api";
import { count, local, many } from "../format";
import { useMay } from "../session";
import { Button, Failed, Loading, More, Section, Tick, toast } from "../ui";

/** Rights over somebody and birth dates that came without a person who may decide them. Whoever allows them has seen them. */
export function Waiting({ import: i }: { import: Schemas["Import"] }) {
  const client = useQueryClient(), writes = useMay("people.write");
  const path = { path: { id: i.id } };
  const [off, setOff] = useState<string[]>([]);
  const q = useInfiniteQuery({
    queryKey: ["import-waiting", i.id], initialPageParam: undefined as string | undefined, refetchOnMount: "always",
    queryFn: ({ pageParam }) => ask(api.GET("/v1/imports/{id}/waiting", { params: { ...path, query: { after: pageParam } } })),
    getNextPageParam: (last) => (last.length === 100 ? last.at(-1)?.id : undefined),
  });
  const rows = q.data?.pages.flat() ?? [], chosen = rows.filter((r) => !off.includes(r.id)).map((r) => r.id);
  const settle = useMutation({
    mutationFn: async (allow: boolean) => {
      const all = { settled: 0, refused: [] as Schemas["AskProblem"][] };
      for (let at = 0; at < chosen.length; at += 100) {
        const key = once();
        const done = await sure(() => api.POST("/v1/imports/{id}/waiting", { params: path, headers: key, body: { ids: chosen.slice(at, at + 100), allow } }));
        all.settled += done.settled;
        all.refused.push(...done.refused);
      }
      return all;
    },
    onSuccess: (done, allow) => { if (done.settled) toast(`${count(done.settled)} ${allow ? "allowed" : "left out"}.`); },
    onSettled: () => {
      for (const key of ["import-waiting", "import", "imports", "person", "people", "family", "audit"]) client.invalidateQueries({ queryKey: [key] });
    },
  });
  const why = (id: string) => settle.data?.refused.find((r) => r.id === id)?.detail;
  const act = (allow: boolean) => { if (!settle.isPending) settle.mutate(allow); };
  return (
    <Section title={`${many(i.waiting, "row")} for a person to allow`}>
      <p>These give somebody rights over another person, or change a birth date. Everything else is loaded. Look at each before you allow it.</p>
      {settle.error && <Failed error={settle.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !rows.length ? <p className="quiet">Staff at the clubs of these people can see them.</p> : (
        <>
          <table className="log" aria-label="Rows to allow">
            <tbody>
              {rows.map((r) => (
                <tr key={r.id}>
                  <th scope="row">
                    {writes ? <Tick label={local(r.says)} checked={!off.includes(r.id)} onChange={(e) => setOff((all) => (e.target.checked ? all.filter((x) => x !== r.id) : [...all, r.id]))} /> : local(r.says)}
                    {why(r.id) && <small className="problem">{why(r.id)}</small>}
                  </th>
                  <td className="right"><Link className="link" to={`/members/${r.person_id}`} aria-label={`Open ${r.person}`}>Open</Link></td>
                </tr>
              ))}
            </tbody>
          </table>
          {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
          {writes && <div className="actions settle"><Button disabled={!chosen.length || settle.isPending} onClick={() => act(false)}>Leave out {count(chosen.length)}</Button><Button kind="main" disabled={!chosen.length} busy={settle.isPending} onClick={() => act(true)}>Allow {count(chosen.length)}</Button></div>}
        </>
      )}
    </Section>
  );
}
