import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useKept } from "../kept";
import { useMay } from "../session";
import { Button, Empty, Failed, Field, Loading, More, Page, Section, TextButton, Tick, toast } from "../ui";
import { EmailChange } from "./email-change";
import { list, seen } from "./memberships/data";
import { can } from "./memberships/household";
import { Ask, useSave, wrongIn } from "./memberships/saving";
import "./memberships/memberships.css";
import "./move.css";

type One = Schemas["EmailToConfirm"];
type Right = Schemas["RightToConfirm"];
type Refused = Schemas["EmailProblem"] & { name: string };
const here = "/emails-to-confirm";
const lookAt = (after?: string) => ask(api.GET("/v1/emails-to-confirm", { params: { query: { after } } }));

/** Says that there are some, where members begin to sign in. */
export function EmailsWait() {
  const reads = useMay("people.read"), writes = useMay("people.write");
  const q = useQuery({ queryKey: ["emails-to-confirm", "any"], queryFn: () => lookAt(), enabled: reads && writes, refetchOnMount: "always" });
  if (!q.data?.length) return null;
  return <p className="waits">Some members act or pay for others with an email or a right that nobody has confirmed. They can sign in, and do nothing for the others until somebody does. <Link className="link" to={here}>Confirm them</Link></p>;
}

const may = (p: One, r: Right) => `${p.name} may ${can(r.rights)} for ${r.name}${r.ends_on ? ` until ${date(r.ends_on)}` : ""}.`;
function does(p: One) {
  const open = p.rights.map((r) => r.name), acts = p.acts_for.filter((name) => !open.includes(name));
  const parts = [acts.length > 0 && `Acts for ${list.format(acts)}.`, p.pays_for.length > 0 && `Pays for ${list.format(p.pays_for)}.`].filter(Boolean);
  return parts.length || open.length ? parts.join(" ") : "Acts or pays for somebody at a club you do not look after.";
}
/** What somebody says yes to. When any of it changes, nobody has looked at it yet. */
const shown = (p: One) => JSON.stringify([[...p.emails].sort(), p.rights.map((r) => [r.id, r.version, r.name])]);

/** Whoever reads such an email could act for somebody else, so each is looked at, and nothing is chosen at first. */
export function EmailsToConfirm() {
  const client = useQueryClient();
  // Each as it was on the screen when it was ticked. That is what is sent, whatever has come since.
  const [on, setOn] = useState<Record<string, One>>({});
  const [asking, setAsking] = useState(false), [how, setHow] = useState("");
  const [refused, setRefused] = useState<Refused[]>([]);
  const [change, setChange] = useState<string>(), [end, setEnd] = useState<{ of: One; right: Right }>();
  const q = useInfiniteQuery({
    queryKey: ["emails-to-confirm", "all"], initialPageParam: undefined as string | undefined, refetchOnMount: "always",
    queryFn: ({ pageParam }) => lookAt(pageParam), getNextPageParam: (last) => (last.length === 100 ? last.at(-1)?.person_id : undefined),
  });
  const rows = q.data?.pages.flat() ?? [];
  const still = (r: One) => { const was = on[r.person_id]; return was && shown(was) === shown(r) ? was : undefined; };
  const chosen = rows.flatMap((r) => still(r) ?? []);
  const again = () => { for (const key of ["emails-to-confirm", "person", "people", "family", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const confirm = useKept(
    async (_: void, key) => {
      const all = { confirmed: 0, refused: 0 }, names = new Map(chosen.map((r) => [r.person_id, r.name]));
      setRefused([]);
      for (let at = 0; at < chosen.length; at += 100) {
        const people = chosen.slice(at, at + 100).map(({ person_id, emails, rights }) => ({ person_id, emails, rights: rights.map(({ id, version }) => ({ id, version })) }));
        // Named after the first of them, because those before are gone from the list when this is sent again.
        const done = await sure(() => api.POST("/v1/emails-to-confirm", { headers: { "idempotency-key": `${key["idempotency-key"]}-${people[0]!.person_id}` }, body: { people, how } }));
        all.confirmed += done.confirmed;
        all.refused += done.refused.length;
        setRefused((before) => [...before, ...done.refused.map((r) => ({ ...r, name: names.get(r.person_id) ?? "" }))]);
      }
      return all;
    },
    (done) => { again(); setAsking(false); setHow(""); if (done.confirmed) toast(`${many(done.confirmed, "person", "people")} confirmed${done.refused ? `, ${count(done.refused)} not` : ""}.`); },
    again,
  );
  const tick = (r: One, yes: boolean) => setOn((all) => { const { [r.person_id]: _, ...rest } = all; return yes ? { ...rest, [r.person_id]: r } : rest; });
  const table = (title: string, some: One[]) => some.length > 0 && (
    <Section title={title}>
      <table className="log confirms" aria-label={title}>
        <tbody>
          {some.map((r) => (
            <tr key={r.person_id}>
              <th scope="row">
                <Tick label={r.emails.length ? r.emails.join(", ") : r.name} checked={Boolean(still(r))} onChange={(e) => tick(r, e.target.checked)} />
                <small><Link className="link" to={`/members/${r.person_id}`}>{r.name}</Link>, {r.birth_date ? `born ${date(r.birth_date)}` : "no birth date"}. {does(r)}</small>
                {r.rights.map((x) => <small key={x.id}>Nobody has confirmed that {may(r, x)} <TextButton aria-label={`End what ${r.name} may do for ${x.name}`} onClick={() => setEnd({ of: r, right: x })}>End it</TextButton></small>)}
                {on[r.person_id] && !still(r) && <small className="problem" role="status">This changed since you ticked it. Look at it again.</small>}
              </th>
              <td className="right">{r.emails.length > 0 && <TextButton aria-label={`Change the email of ${r.name}`} onClick={() => setChange(r.person_id)}>Change</TextButton>}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </Section>
  );
  return (
    <Page title="Emails and rights" about="These members act or pay for others, with an email or a right that nobody here has confirmed. Until somebody does, they sign in and do nothing for the others.">
      {refused.length > 0 && !asking && <NotConfirmed all={refused} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : !rows.length ? !refused.length && <Empty title="Everything is confirmed" /> : (
        <>
          {table("Look at these first. A key, a feed or a script brought them", rows.filter((r) => r.from_a_program))}
          {table(rows.some((r) => r.from_a_program) ? "The others" : "Members", rows.filter((r) => !r.from_a_program))}
          {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
          <div className="actions settle"><Button kind="main" disabled={!chosen.length} onClick={() => { confirm.reset(); setAsking(true); }}>{chosen.length ? `Confirm ${count(chosen.length)}` : "Confirm"}</Button></div>
        </>
      )}
      {asking && (
        <Ask title={`Confirm ${many(chosen.length, "person", "people")}?`} button="This is right" ready={chosen.length > 0} save={confirm} onClose={() => setAsking(false)} fields={["how"]}>
          <Chosen people={chosen} />
          <p>From then on they act for these people. Your name stays in the history of each one.</p>
          <Field label="How do you know?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />
        </Ask>
      )}
      {change && <Change id={change} onClose={() => { setChange(undefined); again(); }} />}
      {end && <End {...end} onClose={() => { setEnd(undefined); again(); }} />}
    </Page>
  );
}

/** Whoever was refused, also when they are no longer on the list, so that nobody takes them for confirmed. */
function NotConfirmed({ all }: { all: Refused[] }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => box.current?.focus(), [all]);
  return (
    <div ref={box} tabIndex={-1} role="group" aria-label="Not confirmed">
      <Section title={`${many(all.length, "person was", "people were")} not confirmed`}>
        <ul className="plain-rows stacked">
          {all.map((r) => <li key={r.person_id}><Link className="link" to={`/members/${r.person_id}`}>{r.name}</Link><small className="problem">{r.detail}</small></li>)}
        </ul>
      </Section>
    </div>
  );
}

const FEW = 5;
function Chosen({ people }: { people: One[] }) {
  const [all, setAll] = useState(false);
  return (
    <>
      <ul className="plain-rows stacked" aria-label="What you confirm">
        {(all ? people : people.slice(0, FEW)).map((p) => (
          <li key={p.person_id}>{p.emails.length ? `${p.emails.join(", ")} ${p.emails.length === 1 ? "is" : "are"} the email${p.emails.length === 1 ? "" : "s"} of ${p.name}.` : p.name}{p.rights.map((r) => <small key={r.id}>{may(p, r)}</small>)}</li>
        ))}
      </ul>
      {people.length > FEW && !all && <p><TextButton onClick={() => setAll(true)}>Show all {count(people.length)}</TextButton></p>}
    </>
  );
}

function End({ of: p, right: r, onClose }: { of: One; right: Right; onClose: () => void }) {
  const save = useSave((key) => ask(api.POST("/v1/relationships/{id}/end", { params: seen(r.id, r.version), headers: key })), onClose, () => `${p.name} may do nothing for ${r.name} now.`);
  return (
    <Ask title={`End what ${p.name} may do for ${r.name}?`} button="End it" save={save} onClose={onClose}>
      <p>The right of {p.name} over {r.name} ends: {p.name} may {can(r.rights)} for {r.name}. Nobody has confirmed it.</p>
      <p>You can give it again at any time, under Household on the page of either. Both keep it in their history.</p>
    </Ask>
  );
}

function Change({ id, onClose }: { id: string; onClose: () => void }) {
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })), refetchOnMount: "always", staleTime: 0 });
  if (q.error) return <Failed error={q.error} />;
  if (!q.data || !q.isFetchedAfterMount) return null;
  return <EmailChange person={q.data} old={q.data.contacts.find((c) => c.kind === "email" && c.decided === false)} onClose={onClose} />;
}
