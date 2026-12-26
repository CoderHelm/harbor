import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useKept } from "../kept";
import { Button, type Bulk, type Col, Dialog, Failed, Field, type FilterField, ListPage, Panel, TextButton, toast, type View } from "../ui";
import { EmailChange } from "./email-change";
import { AllImports, Does, FromImports, kinds, useImports } from "./imported-rights";
import { club, Facts, options, useColumns } from "./lists/shared";
import { list, seen } from "./memberships/data";
import { can } from "./memberships/household";
import { Ask, useSave, wrongIn } from "./memberships/saving";
import "./memberships/memberships.css";

type One = Schemas["EmailToConfirm"];
type Right = Schemas["RightToConfirm"];
type Refused = Schemas["EmailProblem"] & { name: string };

const may = (p: One, r: Right) => `${p.name} may ${can(r.rights)} for ${r.name}${r.ends_on ? ` until ${date(r.ends_on)}` : ""}.`;
/** Whom it is about. While an email is open nothing of it is theirs yet, and otherwise only the rights that wait. */
const others = (p: One) => [...new Set([...p.rights.map((r) => r.name), ...(p.emails.length ? [...p.acts_for, ...p.pays_for] : [])])];
/** The others they act for, beside those named with the rights that wait. Two of them can have the same name. */
const besides = (p: One) => { const names = [...p.acts_for]; for (const r of p.rights) { const at = names.indexOf(r.name); if (at >= 0) names.splice(at, 1); } return names; };
const does = (p: One) => (p.emails.length ? p.may : p.rights.flatMap((r) => r.rights));
const few = (names: string[]) => (names.length > 1 ? `${names[0]} and ${count(names.length - 1)} more` : names[0]);
const blocks: Record<string, string> = { child: "Under 18", club: "Another club has a say" };
const open = (p: One) => (p.why && blocks[p.why]) || (p.emails.length ? (p.rights.length ? "Email and right" : "Email") : "Right");
const mail = (p: One) => p.emails[0] ?? p.email;

const all: Col<One>[] = [
  { key: "email", name: "Email", width: 230, cell: (p) => <span title={p.emails.join(", ") || undefined}>{mail(p)}{p.emails.length > 1 && ` and ${count(p.emails.length - 1)} more`}</span>, phone: "below" },
  { key: "may", name: "May", width: 170, cell: (p) => <Does rights={does(p)} /> },
  { key: "for", name: "For", width: 200, cell: (p) => { const names = others(p); return names.length ? <span title={list.format(names)}>{few(names)}</span> : <span className="quiet">Somebody at another club</span>; } },
  { key: "club", name: "Club", width: 170, sort: "club", spare: 2, cell: (p) => p.club },
  { key: "open", name: "Open", width: 180, cell: open, phone: "right" },
  { key: "by", name: "Brought by", width: 150, spare: 1, held: (p) => p.from_a_program, cell: (p) => p.from_a_program && "Key, feed or script" },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "ready", name: "You can confirm", where: ["why:any:ready"] }, { id: "blocked", name: "You cannot confirm", where: ["why:any:child,club"] },
  { id: "program", name: "From a key, feed or script", where: ["from_a_program:is:yes"], later: true },
];
const fields: FilterField[] = [
  { key: "open", name: "Open", kind: "choice", options: options({ email: "Email", right: "Right" }) }, club, { key: "right", name: "May", kind: "choice", options: options(kinds) },
  { key: "why", name: "In the way", kind: "choice", options: options({ ready: "Nothing", child: "Under 18", club: "Another club has a say" }) },
  { key: "from_a_program", name: "From a key, feed or script", kind: "yes" },
];

/** Whoever reads such an email could act for somebody else, so nothing is chosen at first and all of it is shown again before it is confirmed. */
export function EmailsToConfirm() {
  const client = useQueryClient(), columns = useColumns(all), imports = useImports();
  const [asking, setAsking] = useState<{ people: One[]; done: () => void }>(), [change, setChange] = useState<string>(), [end, setEnd] = useState<{ of: One; right: Right }>(), [every, setEvery] = useState(false);
  const again = () => { for (const key of ["emails-to-confirm", "list", "person", "people", "family", "audit"]) void client.invalidateQueries({ queryKey: [key] }); };
  const bulk: Bulk<One>[] = [{ name: "Confirm", action: "", may: (p) => !p.why, run: ({ rows, clear }) => setAsking({ people: rows, done: clear }) }];
  return (
    <>
      <ListPage<One>
        list="emails-to-confirm" title="Emails and rights" noun={["member", "members"]} hint="Name or email" sort="first" always={["apart:is:yes"]} first={{ name: "Person", width: 210, sort: "name", cell: (p) => p.name }}
        columns={columns} views={views} fields={fields} bulk={bulk} to={(p) => `/members/${p.id}`} actions={imports.error ? <span className="problem" role="alert">The imports could not be read. <TextButton onClick={() => imports.refetch()}>Try again</TextButton></span> : imports.data && imports.data.length > 0 && <FromImports all={imports.data} onAll={() => setEvery(true)} />} more={imports.data?.length ? [{ name: "Rights from an import", do: () => setEvery(true) }] : []}
        empty={{ title: imports.data?.length ? "Nothing to look at one by one" : "Everything is confirmed", children: "Members who act or pay for others show here, with an email or a right that nobody at the club has confirmed. Until somebody does, they do nothing for the others." }}
        panel={(p, close) => (
          <Panel key={p.id} title={p.name} about={p.club} to={`/members/${p.id}`} follows onClose={close} foot={!p.why && <Button kind="main" onClick={() => setAsking({ people: [p], done: close })}>Confirm</Button>}>
            <Facts rows={[["Born", p.birth_date ? date(p.birth_date) : "Not known"], ["Acts for", list.format(besides(p))], ["Pays for", list.format(p.pays_for)], ["Brought by", p.from_a_program && "A key, a feed or a script"]]} />
            {p.why && <p className="hint">{p.why === "child" ? `${p.name} is under 18, so nobody can confirm that they sign or pay for somebody. End the right, or correct the birth date.` : "Another club looks after them or somebody they act for. Whoever looks after members at all of these clubs can confirm this."}</p>}
            {(p.emails.length > 0 || p.shared.length > 0) && <h3>Email</h3>}
            <ul className="plain-rows">
              {[...new Set([...p.emails, ...p.shared.map((s) => s.email)])].map((email) => <Mail key={email} of={p} email={email} onChange={() => setChange(p.id)} />)}
            </ul>
            {p.rights.length > 0 && <h3>Rights that nobody has confirmed</h3>}
            <ul className="plain-rows">
              {p.rights.map((r) => <li key={r.id}><div className="stacked"><Link className="link" to={`/members/${r.person_id}`}>{r.name}</Link><small><Does rights={r.rights} />{r.ends_on && ` until ${date(r.ends_on)}`}</small></div><TextButton aria-label={`End it: what ${p.name} may do for ${r.name}`} onClick={() => setEnd({ of: p, right: r })}>End it</TextButton></li>)}
            </ul>
          </Panel>
        )}
      />
      {every && imports.data && <AllImports all={imports.data} onClose={() => setEvery(false)} />}
      {asking && <Confirm people={asking.people} onDone={() => { asking.done(); again(); }} onClose={() => setAsking(undefined)} />}
      {change && <Change id={change} onClose={() => { setChange(undefined); again(); }} />}
      {end && <End {...end} onClose={() => { setEnd(undefined); again(); }} />}
    </>
  );
}

function Mail({ of: p, email, onChange }: { of: One; email: string; onChange: () => void }) {
  const with_ = p.shared.find((s) => s.email === email.toLowerCase())?.people, waits = p.emails.includes(email);
  return (
    <li>
      <div className="stacked">{email}{with_ && <small><Link className="link" to={`/members?own=1&search=${encodeURIComponent(email)}`}>{count(with_)} people have this email</Link></small>}</div>
      {waits && <TextButton aria-label={`Change the email of ${p.name}`} onClick={onChange}>Change</TextButton>}
    </li>
  );
}

/** Sends what is shown here, whatever has come since. Whoever is refused is named with the reason, so that nobody takes them for confirmed. */
function Confirm({ people, onDone, onClose }: { people: One[]; onDone: () => void; onClose: () => void }) {
  const [how, setHow] = useState(""), [not, setNot] = useState<Refused[]>([]);
  const confirm = useKept(
    async (_: void, key) => {
      const names = new Map(people.map((p) => [p.id, p.name])), refused: Refused[] = [];
      let confirmed = 0;
      for (let at = 0; at < people.length; at += 100) {
        const some = people.slice(at, at + 100).map(({ id, emails, rights }) => ({ person_id: id, emails, rights: rights.map(({ id, version }) => ({ id, version })) }));
        const done = await sure(() => api.POST("/v1/emails-to-confirm", { headers: { "idempotency-key": `${key["idempotency-key"]}-${at}` }, body: { people: some, how } }));
        confirmed += done.confirmed;
        refused.push(...done.refused.map((r) => ({ ...r, name: names.get(r.person_id) ?? "" })));
      }
      return { confirmed, refused };
    },
    (done) => {
      onDone();
      if (done.confirmed) toast(`${many(done.confirmed, "person", "people")} confirmed${done.refused.length ? `, ${count(done.refused.length)} not` : ""}.`);
      if (done.refused.length) setNot(done.refused); else onClose();
    },
  );
  if (not.length) return (
    <Dialog title={`${many(not.length, "person was", "people were")} not confirmed`} onClose={onClose}>
      <ul className="plain-rows stacked" aria-label="Not confirmed">{not.map((r) => <li key={r.person_id}><Link className="link" to={`/members/${r.person_id}`}>{r.name}</Link><small className="problem">{r.detail}</small></li>)}</ul>
      <footer><Button kind="main" onClick={onClose}>Close</Button></footer>
    </Dialog>
  );
  return (
    <Ask title={`Confirm ${many(people.length, "person", "people")}?`} button="This is right" save={confirm} onClose={onClose} fields={["how"]}>
      <Chosen people={people} />
      <p>From then on they act for these people. Your name stays in the history of each one.</p>
      <Field label="How do you know?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />
    </Ask>
  );
}

const FEW = 5;
function Chosen({ people }: { people: One[] }) {
  const [every, setEvery] = useState(false);
  return (
    <>
      <ul className="plain-rows stacked" aria-label="What you confirm">
        {(every ? people : people.slice(0, FEW)).map((p) => (
          <li key={p.id}>{p.emails.length ? `${p.emails.join(", ")} ${p.emails.length === 1 ? "is" : "are"} the email${p.emails.length === 1 ? "" : "s"} of ${p.name}.` : p.name}{p.shared.filter((s) => p.emails.includes(s.email)).map((s) => <small key={s.email}>{count(s.people)} people have {s.email}.</small>)}{p.rights.map((r) => <small key={r.id}>{may(p, r)}</small>)}</li>
        ))}
      </ul>
      {people.length > FEW && !every && <p><TextButton onClick={() => setEvery(true)}>Show all {count(people.length)}</TextButton></p>}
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
