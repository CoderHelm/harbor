import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { age, date } from "../../format";
import { useMay } from "../../session";
import { Button, Choose, DateField, Empty, Failed, Field, Loading, Menu, PersonField, Problem, Section, type Someone, stateWord, TextButton, Tick, toast } from "../../ui";
import { list, seen, useFamily, useFresh } from "./data";
import { useDoubts } from "./doubts";
import { EndRights, Leave, rightsLeft, type Tie } from "./leave";
import { Ask, useSave, wrongIn } from "./saving";

type Family = Schemas["Family"];
type Home = Schemas["Home"];
type HomePerson = Schemas["HomePerson"];
const roles: Record<string, string> = { primary: "Main contact", partner: "Partner", child: "Child", other: "Other" };
export const rights: Record<string, string> = { book_for: "Book", pay_for: "Pay", view: "See the details", sign_for: "Sign", pick_up: "Pick up" };
export const can = (all: string[]) => (all.length ? list.format(all.map((r) => (rights[r] ?? r).toLowerCase())) : "nothing");

/** Who somebody lives with, and who may do what for whom. */
export function Household({ person, name }: { person: string; name: string }) {
  const q = useFamily(person), writes = useMay("people.write"), companies = useMay("memberships.write", "billing.read");
  const [doing, setDoing] = useState<"start" | "tie">();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  const f = q.data;
  return (
    <>
      {f.homes.map((h) => <HomeOf key={h.id} home={h} person={person} />)}
      {!f.homes.length && <Section title="Household"><Empty title={`${name} is in no household`} action={writes && <Button onClick={() => setDoing("start")}>Start a household</Button>} /></Section>}
      <Section title="Who may do what" aside={writes && <TextButton onClick={() => setDoing("tie")}>Add</TextButton>}>
        {f.ties.length ? <table className="log headed few"><thead><tr><th scope="col">Person</th><th scope="col">May</th><th scope="col"><span className="hidden">Change</span></th></tr></thead><tbody>{f.ties.map((t) => <TieRow key={t.id} tie={t} person={person} name={name} />)}</tbody></table>
          : <p className="quiet">Nobody may book, pay or sign for {name}, and {name} may not for anyone.</p>}
      </Section>
      {f.companies.length > 0 && <Section title="Works at"><ul className="plain-rows">{f.companies.map((c) => <li key={c.company_id}>{companies ? <Link className="link" to={`/companies/${c.company_id}`}>{c.company}</Link> : c.company}{c.number && <small>Number {c.number}</small>}</li>)}</ul></Section>}
      {f.merged.length > 0 && <Section title="Other records of this person"><ul className="plain-rows">{f.merged.map((m) => <li key={m.id}>{m.name}<small>Made one on {date(m.at.slice(0, 10))} by {m.by}. {m.reason}</small></li>)}</ul></Section>}
      {doing === "start" && <Start person={person} name={name} onClose={() => setDoing(undefined)} />}
      {doing === "tie" && <NewTie person={person} name={name} family={f} onClose={() => setDoing(undefined)} />}
    </>
  );
}

function HomeOf({ home: h, person }: { home: Home; person: string }) {
  const [doing, setDoing] = useState<"add" | "name">();
  const [leaving, setLeaving] = useState<{ place: HomePerson; ties: Tie[] }>();
  const writes = useMay("people.write");
  return (
    <Section title={h.name} aside={writes && <><TextButton onClick={() => setDoing("add")}>Add a person</TextButton><TextButton onClick={() => setDoing("name")}>Rename</TextButton></>}>
      <table className="log headed few">
        <thead><tr><th scope="col">Name</th><th scope="col">Role</th><th scope="col">Membership</th><th scope="col"><span className="hidden">Change</span></th></tr></thead>
        <tbody>{h.people.map((p) => <Living key={p.id} home={h} place={p} own={p.person_id === person} onAsk={(ties) => setLeaving({ place: p, ties })} />)}</tbody>
      </table>
      {leaving && <Leave home={h} {...leaving} onClose={() => setLeaving(undefined)} />}
      {doing === "add" && <Join home={h} onClose={() => setDoing(undefined)} />}
      {doing === "name" && <Rename home={h} onClose={() => setDoing(undefined)} />}
    </Section>
  );
}

function Living({ home, place: p, own, onAsk }: { home: Home; place: HomePerson; own: boolean; /** They hold rights that somebody should decide about first. */ onAsk: (ties: Tie[]) => void }) {
  const fresh = useFresh(), writes = useMay("people.write");
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const run = async (what: () => Promise<Home>, says: string, back?: (now: Home) => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    try {
      const now = await what();
      fresh();
      toast(says, back && (async () => { await back(now); fresh(); }));
    } catch (e) {
      toast(e instanceof Error ? e.message : "Something went wrong. Try again.");
    }
    setBusy(false);
  };
  const setRole = (at: { id: string; version: number }, role: string) => sure(() => api.PATCH("/v1/household-people/{id}", { params: seen(at.id, at.version), body: { role } }));
  const change = (role: string) => run(() => setRole(p, role), `${p.name}: ${roles[role]!.toLowerCase()}.`, p.role === "primary" || role === "primary" ? undefined : (now) => setRole(now.people.find((x) => x.id === p.id)!, p.role));
  const leave = () => run(() => sure(() => api.POST("/v1/household-people/{id}/leave", { params: seen(p.id, p.version), body: { end_ties: [] } })), `${p.name} left ${home.name}.`,
    p.role === "primary" ? undefined : (now) => ask(api.POST("/v1/households/{id}/people", { params: seen(home.id, now.version), body: { person_id: p.person_id, role: p.role } })));
  const out = async () => {
    const path = { params: { path: { id: p.person_id } } };
    try {
      const { ties } = await client.fetchQuery({ queryKey: ["family", p.person_id], queryFn: () => ask(api.GET("/v1/people/{id}/family", path)) });
      const left = rightsLeft(home, p.person_id, ties);
      if (left.length) onAsk(left);
      else await leave();
    } catch (e) {
      toast(e instanceof Error ? e.message : "Something went wrong. Try again.");
    }
  };
  return (
    <tr aria-busy={busy}>
      <th scope="row">{own ? p.name : <Link className="link" to={`/members/${p.person_id}`}>{p.name}</Link>}{p.birth_date && age(p.birth_date) < 18 && <small>{age(p.birth_date)} years old</small>}</th>
      <td>{roles[p.role] ?? p.role}</td>
      <td>{p.plan ? <>{p.plan}{p.membership_state !== "active" && <small>{stateWord(p.membership_state ?? "")}</small>}</> : <span className="quiet">No membership</span>}</td>
      <td className="right">{writes && <Menu words="Change" label={`Change ${p.name}`} look="link" items={[...Object.entries(roles).map(([code, word]) => ({ name: word, on: code === p.role, do: () => { if (code !== p.role) void change(code); } })), { name: "Take out of the household", line: true, do: () => void out() }]} />}</td>
    </tr>
  );
}

function Rename({ home, onClose }: { home: Home; onClose: () => void }) {
  const [name, setName] = useState(home.name);
  const save = useSave((key) => ask(api.PATCH("/v1/households/{id}", { params: seen(home.id, home.version), headers: key, body: { name } })), onClose, () => "Household renamed.");
  return <Ask title="Rename the household" button="Save" save={save} onClose={onClose} fields={["name"]}><Field label="Name" value={name} onChange={(e) => setName(e.target.value)} error={wrongIn(save)("name")} autoComplete="off" /></Ask>;
}

function Start({ person, name, onClose }: { person: string; name: string; onClose: () => void }) {
  const [called, setCalled] = useState(`${name.split(" ").at(-1)} household`);
  const save = useSave((key) => ask(api.POST("/v1/households", { headers: key, body: { name: called, person_id: person } })), onClose, () => `${called} started.`);
  return <Ask title="Start a household" button="Start" save={save} onClose={onClose} fields={["name"]}><Field label="Name" value={called} onChange={(e) => setCalled(e.target.value)} hint={`${name} becomes the main contact.`} error={wrongIn(save)("name")} autoComplete="off" /></Ask>;
}

function Join({ home, onClose }: { home: Home; onClose: () => void }) {
  const [who, setWho] = useState<Someone | null>(null);
  const [role, setRole] = useState("child");
  const [move, setMove] = useState(true);
  const [end, setEnd] = useState(true);
  const theirs = useFamily(who?.id ?? "");
  const lived = theirs.data?.homes.filter((h) => h.id !== home.id) ?? [];
  const ties = who && move ? [...new Map(lived.flatMap((h) => rightsLeft(h, who.id, theirs.data!.ties)).map((t) => [t.id, t])).values()] : [];
  const save = useSave((key) => sure(() => api.POST("/v1/households/{id}/people", { params: seen(home.id, home.version), headers: key, body: { person_id: who!.id, role, leave_others: move, end_ties: end ? ties.map((t) => t.id) : [] } })), onClose, () => `${who!.name} is in ${home.name}.`);
  const wrong = wrongIn(save);
  return (
    <Ask title={`Add to ${home.name}`} button={who ? `Add ${who.name}` : "Add"} ready={theirs.data !== undefined} save={save} onClose={onClose} fields={["person_id", "role"]}>
      {theirs.error && <Failed error={theirs.error} again={() => theirs.refetch()} />}
      <PersonField label="Who" value={who} onChange={setWho} error={wrong("person_id")} />
      <Choose label="Role" value={role} onChange={(e) => setRole(e.target.value)} error={wrong("role")}>{Object.entries(roles).map(([code, word]) => <option key={code} value={code}>{word}</option>)}</Choose>
      <Tick label="Leaves the household they are in now" checked={move} onChange={(e) => setMove(e.target.checked)} />
      {who && ties.length > 0 && <EndRights name={who.name} ties={ties} end={end} onChange={setEnd} />}
    </Ask>
  );
}

/** What stands beside rights that nobody at the club has confirmed. */
export const unconfirmed = (rights: string[]) => (rights.includes("pick_up") ? "Not confirmed yet. Ask a manager before handing the child over." : "Not confirmed yet.");

function TieRow({ tie: t, person, name }: { tie: Tie; person: string; name: string }) {
  const [changing, setChanging] = useState(false);
  const writes = useMay("people.write");
  const [who, whom] = t.holds ? [name, t.name] : [t.name, name];
  return (
    <tr>
      <th scope="row"><Link className="link" to={`/members/${t.person_id}`}>{t.name}</Link><small>{name} is {t.reads.toLowerCase()} {t.name}</small></th>
      <td className="wraps">{t.rights.length ? <>{who} may {can(t.rights)} for {whom}.</> : <span className="quiet">Nothing</span>}{t.ends_on && <small>Until {date(t.ends_on)}</small>}{t.unconfirmed && <><small><Problem>{unconfirmed(t.rights)}</Problem></small><small>{who} cannot use it when they sign in.{writes && <> <Link className="link" to="/emails-to-confirm">Confirm it</Link></>}</small></>}{writes && t.here === "nothing" && <small>Your current system has this right. Change or end it there, and it comes with the next load.</small>}{writes && t.here === "settle" && <small>Your current system has this right, and it was changed in Harbor too. Under Changed in Harbor, choose Keep theirs on its line and load the next export.</small>}</td>
      <td className="right">{writes && t.here === "change" && <TextButton aria-label={`Change what ${who} may do for ${whom}`} onClick={() => setChanging(true)}>Change</TextButton>}{writes && t.here === "end" && <TextButton aria-label={`End what ${who} may do for ${whom}`} onClick={() => setChanging(true)}>End</TextButton>}
        {changing && (t.here === "end" ? <EndTie tie={t} who={who} whom={whom} onClose={() => setChanging(false)} /> : <ChangeTie tie={t} holder={t.holds ? person : t.person_id} who={who} whom={whom} onClose={() => setChanging(false)} />)}</td>
    </tr>
  );
}

const Rights = ({ value, onChange, legend }: { value: string[]; onChange: (all: string[]) => void; legend: string }) =>
  <fieldset><legend>{legend}</legend>{Object.entries(rights).map(([code, word]) => <Tick key={code} label={word} checked={value.includes(code)} onChange={(e) => onChange(e.target.checked ? [...value, code] : value.filter((x) => x !== code))} />)}</fieldset>;

const useEnd = (t: Tie, who: string, whom: string, onClose: () => void) =>
  useSave((key) => ask(api.POST("/v1/relationships/{id}/end", { params: seen(t.id, t.version), headers: key })), onClose, () => `${who} may do nothing for ${whom} now.`);

/** Another system runs the club and does not have this right, so it can only end here. */
function EndTie({ tie: t, who, whom, onClose }: { tie: Tie; who: string; whom: string; onClose: () => void }) {
  return (
    <Ask title={`${who} for ${whom}`} button="End it now" save={useEnd(t, who, whom, onClose)} onClose={onClose}>
      <p>{who} may {can(t.rights)} for {whom}. This was given in Harbor, and your current system does not have it. You can end it here. New rights are given in your current system.</p>
    </Ask>
  );
}

function ChangeTie({ tie: t, holder, who, whom, onClose }: { tie: Tie; holder: string; who: string; whom: string; onClose: () => void }) {
  const [all, setAll] = useState(t.rights);
  const [until, setUntil] = useState(t.ends_on ?? null);
  const save = useSave((key) => sure(() => api.PATCH("/v1/relationships/{id}", { params: seen(t.id, t.version), headers: key, body: { rights: all, ends_on: until, emails: doubts.emails } })), onClose, () => "Rights changed.");
  const doubts = useDoubts(holder, save.error);
  const end = useEnd(t, who, whom, onClose);
  const wrong = wrongIn(save);
  return (
    <Ask title={`${who} for ${whom}`} button="Save" save={save.error ? save : { ...save, error: end.error }} onClose={onClose} fields={["ends_on"]}>
      {doubts.ask}
      <Rights legend={`${who} may`} value={all} onChange={setAll} />
      <DateField label="Last day" optional value={until} onChange={setUntil} hint="Leave it empty for no end." error={wrong("ends_on")} />
      <p><TextButton onClick={() => { if (!end.isPending) end.mutate(); }}>End it now</TextButton></p>
    </Ask>
  );
}

function NewTie({ person, name, family, onClose }: { person: string; name: string; family: Family; onClose: () => void }) {
  const near = family.homes.flatMap((h) => h.people).filter((p) => p.person_id !== person).map((p) => ({ id: p.person_id, name: p.name }));
  const [who, setWho] = useState<Someone | null>(null);
  const [code, setCode] = useState(family.kinds[0]?.code ?? "");
  const [gets, setGets] = useState(true);
  const kind = family.kinds.find((k) => k.code === code);
  const [all, setAll] = useState(kind?.default_rights ?? []);
  const [until, setUntil] = useState<string | null>(null);
  const [from, to] = gets ? [who?.name ?? "They", name] : [name, who?.name ?? "them"];
  const save = useSave((key) => sure(() => api.POST("/v1/relationships", { headers: key, body: { from_person_id: gets ? who!.id : person, to_person_id: gets ? person : who!.id, kind: code, rights: all, ends_on: until, emails: doubts.emails } })), onClose, () => "Rights added.");
  const doubts = useDoubts(gets ? who?.id : person, save.error);
  const wrong = wrongIn(save);
  return (
    <Ask title="Who may do what" button="Add" ready={who !== null && kind !== undefined} save={save} onClose={onClose} fields={["ends_on", "from_person_id", "to_person_id", "kind"]}>
      {doubts.ask}
      <PersonField label="Other person" value={who} onChange={setWho} first={near} error={wrong("from_person_id") ?? wrong("to_person_id")} />
      <div className="two">
        <Choose label="Kind" value={code} onChange={(e) => { setCode(e.target.value); setAll(family.kinds.find((k) => k.code === e.target.value)?.default_rights ?? []); }} error={wrong("kind")}>{family.kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
        <Choose label="Who gets the rights" value={gets ? "them" : "own"} onChange={(e) => setGets(e.target.value === "them")}><option value="them">{who?.name ?? "The other person"}</option><option value="own">{name}</option></Choose>
      </div>
      <Rights legend={`${from} may, for ${to}`} value={all} onChange={setAll} />
      <DateField label="Last day" optional value={until} onChange={setUntil} hint="Leave it empty for no end." error={wrong("ends_on")} />
    </Ask>
  );
}
