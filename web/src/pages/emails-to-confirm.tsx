import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, once, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useMay } from "../session";
import { Button, Empty, Failed, Field, Loading, More, Page, Section, TextButton, Tick, toast } from "../ui";
import { EmailChange } from "./email-change";
import { Ask, wrongIn } from "./memberships/saving";

type One = Schemas["EmailToConfirm"];
const here = "/emails-to-confirm";
const lookAt = (after?: string) => ask(api.GET("/v1/emails-to-confirm", { params: { query: { after } } }));

/** Says that there are some, where members begin to sign in. */
export function EmailsWait() {
  const writes = useMay("people.write");
  const q = useQuery({ queryKey: ["emails-to-confirm", "any"], queryFn: () => lookAt(), enabled: writes, refetchOnMount: "always" });
  if (!q.data?.length) return null;
  return <p className="waits">Some members act or pay for others, and nobody has confirmed their email. They can sign in, and do nothing for the others until somebody does. <Link className="link" to={here}>Confirm emails</Link></p>;
}

const both = new Intl.ListFormat("en", { type: "conjunction" });
function does(p: One) {
  const parts = [p.acts_for.length > 0 && `Acts for ${both.format(p.acts_for)}.`, p.pays_for.length > 0 && `Pays for ${both.format(p.pays_for)}.`].filter(Boolean);
  return parts.length ? parts.join(" ") : "Acts for somebody at a club you do not look after.";
}

/** Whoever reads such an email could act for somebody else, so each is looked at, and nothing is chosen at first. */
export function EmailsToConfirm() {
  const client = useQueryClient();
  const [on, setOn] = useState<string[]>([]);
  const [asking, setAsking] = useState(false), [how, setHow] = useState("");
  const [change, setChange] = useState<string>();
  const q = useInfiniteQuery({
    queryKey: ["emails-to-confirm", "all"], initialPageParam: undefined as string | undefined, refetchOnMount: "always",
    queryFn: ({ pageParam }) => lookAt(pageParam), getNextPageParam: (last) => (last.length === 100 ? last.at(-1)?.person_id : undefined),
  });
  const rows = q.data?.pages.flat() ?? [], chosen = rows.filter((r) => on.includes(r.person_id));
  const again = () => { for (const key of ["emails-to-confirm", "person", "people", "family", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const confirm = useMutation({
    mutationFn: async () => {
      const all = { confirmed: 0, refused: [] as Schemas["EmailProblem"][] };
      for (let at = 0; at < chosen.length; at += 100) {
        const key = once(), people = chosen.slice(at, at + 100).map(({ person_id, emails }) => ({ person_id, emails }));
        const done = await sure(() => api.POST("/v1/emails-to-confirm", { headers: key, body: { people, how } }));
        all.confirmed += done.confirmed;
        all.refused.push(...done.refused);
      }
      return all;
    },
    onSuccess: (done) => { setAsking(false); setHow(""); if (done.confirmed) toast(`${many(done.confirmed, "person", "people")} confirmed.`); },
    onSettled: again,
  });
  const why = (id: string) => confirm.data?.refused.find((r) => r.person_id === id)?.detail;
  const list = (title: string, some: One[]) => some.length > 0 && (
    <Section title={title}>
      <table className="log confirms" aria-label={title}>
        <tbody>
          {some.map((r) => (
            <tr key={r.person_id}>
              <th scope="row">
                <Tick label={<span>{r.emails.join(", ")}<small>{r.name}</small></span>} checked={on.includes(r.person_id)} onChange={(e) => setOn((all) => (e.target.checked ? [...all, r.person_id] : all.filter((x) => x !== r.person_id)))} />
                <small><Link className="link" to={`/members/${r.person_id}`}>{r.name}</Link>, {r.birth_date ? `born ${date(r.birth_date)}` : "no birth date"}. {does(r)}</small>
                {why(r.person_id) && <small className="problem">{why(r.person_id)}</small>}
              </th>
              <td><TextButton aria-label={`Change the email of ${r.name}`} onClick={() => setChange(r.person_id)}>Change</TextButton></td>
            </tr>
          ))}
        </tbody>
      </table>
    </Section>
  );
  return (
    <Page title="Emails to confirm" about="These members hold rights over somebody or pay for others. Whoever reads their email can use that, so nobody does before somebody here says that the email is theirs.">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : !rows.length ? <Empty title="Every email is confirmed" /> : (
        <>
          {list("Look at these first. A key, a feed or a script brought them", rows.filter((r) => r.from_a_program))}
          {list(rows.some((r) => r.from_a_program) ? "The others" : "Members", rows.filter((r) => !r.from_a_program))}
          {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
          <div className="actions settle"><Button kind="main" disabled={!chosen.length} onClick={() => { confirm.reset(); setAsking(true); }}>{chosen.length ? `Confirm ${count(chosen.length)}` : "Confirm"}</Button></div>
        </>
      )}
      {asking && (
        <Ask title={`Confirm the email of ${many(chosen.length, "person", "people")}?`} button="They are theirs" save={confirm} onClose={() => setAsking(false)} fields={["how"]}>
          <p>From then on they act for the people named beside them. Your name stays in the history of each one.</p>
          <Field label="How do you know they are theirs?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />
        </Ask>
      )}
      {change && <Change id={change} onClose={() => { setChange(undefined); again(); }} />}
    </Page>
  );
}

function Change({ id, onClose }: { id: string; onClose: () => void }) {
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })), refetchOnMount: "always", staleTime: 0 });
  if (q.error) return <Failed error={q.error} />;
  if (!q.data || !q.isFetchedAfterMount) return null;
  return <EmailChange person={q.data} old={q.data.contacts.find((c) => c.kind === "email" && c.decided === false)} onClose={onClose} />;
}
