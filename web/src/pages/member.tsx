import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, once, type Schemas } from "../api";
import { age, date, every, local, money, month, phone, today } from "../format";
import { Area, Aside, Button, Choose, Columns, DateField, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Now, Page, Problem, Section, stateWord, TextButton, toast, Views } from "../ui";
import { Log } from "./activity";
import { MemberMessages, MemberPapers, MemberVisits } from "./desk/member-parts";
import { AdultOrNot } from "./adult";
import { MemberBookings } from "./schedule/member";
import { SignedIn } from "./signed-in";

type Person = Schemas["Person"];
type Membership = Person["memberships"][number];
const rights: Record<string, string> = { book_for: "book", pay_for: "pay", sign_for: "sign", pick_up: "pick up" };
const list = new Intl.ListFormat(undefined, { type: "conjunction" });

export function Member() {
  const { id = "", "*": view = "" } = useParams();
  const [editing, setEditing] = useState(false);
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })) });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such person" action={<LinkButton to="/members">Go to members</LinkButton>} /></Page>;
  if (q.error) return <Page title="Member"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Member"><Loading rows={8} /></Page>;
  const p = q.data;
  const name = `${p.first_name} ${p.last_name}`;
  const live = p.memberships.find((m) => m.state !== "ended" && m.people.some((c) => c.person_id === p.id));
  const since = p.joined_on && `since ${month(p.joined_on, true)}`;
  const about = p.status === "closed" ? "This record is closed." : [live ? `${live.plan} member` : "No membership", since && (live ? since : `known ${since}`)].filter(Boolean).join(live ? " " : ", ");
  return (
    <Page title={name} initials={name} about={about} actions={<Button kind="main" onClick={() => setEditing(true)}>Edit details</Button>}>
      <Views label="Member" items={[{ to: `/members/${id}`, name: "Overview", end: true }, { to: `/members/${id}/visits`, name: "Visits" }, { to: `/members/${id}/bookings`, name: "Bookings" }, { to: `/members/${id}/documents`, name: "Documents" }, { to: `/members/${id}/messages`, name: "Messages" }, { to: `/members/${id}/history`, name: "History" }]} />
      {view === "history" ? <Log person={id} /> : view === "visits" ? <MemberVisits person={p} /> : view === "bookings" ? <MemberBookings person={p} /> : view === "documents" ? <MemberPapers person={p} /> : view === "messages" ? <MemberMessages person={p} /> : view ? <Empty title="There is nothing at this address" /> : (
        <Columns aside={<Beside person={p} />}>
          <Attention person={p} />
          <Memberships person={p} />
        </Columns>
      )}
      {editing && <Edit person={p} onClose={() => setEditing(false)} />}
    </Page>
  );
}

/** What needs doing. The end of a membership and a freeze stand with the membership itself. */
function Attention({ person: p }: { person: Person }) {
  const flags = p.flags.filter((f) => !["closed", "frozen", "ending", "starting"].includes(f.code)).map((f) => local(f.text));
  const [first, ...others] = flags;
  if (!first) return null;
  return <Now label="Needs attention" problem title={first.replace(/\.$/, "")}>{others.map((o) => <p key={o}>{o}</p>)}</Now>;
}

function Memberships({ person: p }: { person: Person }) {
  const now = p.memberships.filter((m) => m.state !== "ended"), over = p.memberships.filter((m) => m.state === "ended");
  return (
    <>
      {now.map((m) => <Section key={m.id} title="Membership"><Facts rows={terms(m, p)} /></Section>)}
      {!now.length && <Section title="Membership"><p className="quiet">None now.</p></Section>}
      {over.length > 0 && (
        <Section title="Earlier memberships">
          <List label="Earlier memberships" first="Plan" rows={over} id={(m) => m.id} name={(m) => m.plan} sub={(m) => m.club} columns={[
            { name: "When", phone: true, cell: (m) => `${date(m.starts_on)}${m.ends_on ? ` to ${date(m.ends_on)}` : ""}` },
            { name: "Price", right: true, cell: (m) => <>{money(m.amount_minor, m.currency)}<small>{every[m.billing_cadence]}</small></> },
          ]} />
        </Section>
      )}
    </>
  );
}

function terms(m: Membership, p: Person): [string, ReactNode][] {
  const covers = m.people.map((c): ReactNode => (c.person_id === p.id ? c.first_name : <Link key={c.person_id} className="link" to={`/members/${c.person_id}`}>{c.last_name === p.last_name ? c.first_name : `${c.first_name} ${c.last_name}`}</Link>));
  return [
    ["Plan", `${m.plan}, ${money(m.amount_minor, m.currency)} ${every[m.billing_cadence] ?? ""}`],
    ["Status", <>{stateWord(m.state)}{m.state === "pending" ? `, on ${date(m.starts_on)}` : ` since ${date(m.starts_on)}`}{m.freezes.map((f) => <small key={f.starts_on}>Frozen {date(f.starts_on)}{f.ends_on ? ` to ${date(f.ends_on)}` : ", no end date"}{f.reason && `. ${f.reason}`}</small>)}</>],
    ["Ends", m.ends_on && date(m.ends_on)],
    ["Club", m.club],
    ["Covers", covers.length ? covers.flatMap((c, n) => (n === 0 ? [c] : [n === covers.length - 1 ? " and " : ", ", c])) : <Problem>Nobody</Problem>],
    ["Paid by", m.payer_id !== p.id && <Link className="link" to={`/members/${m.payer_id}`}>{m.payer_name}</Link>],
    ["Billed through", m.billed_through && date(m.billed_through)],
    ["Commitment", m.commitment_ends_on ? `${m.commitment_ends_on < today() ? "Ended" : "Until"} ${date(m.commitment_ends_on)}` : "None"],
  ];
}

/** Who may do what for whom. People with the same rights share a line: Can book and pay for Yara and Mateo. */
function rightsOf(p: Person) {
  const lines = new Map<string, { holds: boolean; can: string; names: string[] }>();
  const add = (holds: boolean, can: string, name: string) => {
    const line = lines.get(`${holds} ${can}`) ?? { holds, can, names: [] };
    line.names.push(name);
    lines.set(`${holds} ${can}`, line);
  };
  for (const r of p.relationships) {
    const act = r.rights.filter((x) => x !== "view").map((x) => rights[x] ?? x);
    if (act.length) add(r.holds, `${list.format(act)} for`, r.first_name);
    if (r.rights.includes("view")) add(r.holds, "see the details of", r.first_name);
  }
  const said = [...lines.values()].map((l) => (l.holds ? `Can ${l.can} ${list.format(l.names)}` : `${list.format(l.names)} can ${l.can} ${p.first_name}`));
  return [...said, ...p.relationships.filter((r) => !r.rights.length).map((r) => `${r.reads} ${r.first_name}`)];
}

function Beside({ person: p }: { person: Person }) {
  const [writing, setWriting] = useState(false);
  // Everyone in the household, and whoever may do something for them.
  const family = new Map(p.household.filter((h) => h.person_id !== p.id).map((h) => [h.person_id, { name: `${h.first_name} ${h.last_name}`, age: h.birth_date ? age(h.birth_date) : undefined }]));
  for (const r of p.relationships) if (!family.has(r.person_id)) family.set(r.person_id, { name: `${r.first_name} ${r.last_name}`, age: undefined });
  const may = rightsOf(p);
  return (
    <>
      <Aside title="Contact">
        {!p.contacts.length && <p className="quiet">No email, phone or address</p>}
        <ul>
          {p.contacts.map((c) => (
            <li key={c.id}>
              {c.kind === "email" ? <a href={`mailto:${c.value}`}>{c.value}</a> : c.kind === "phone" ? <a href={`tel:${c.value}`}>{phone(c.value ?? "")}</a>
                : <address>{[c.line1, c.line2, [c.city, c.region, c.postal_code].filter(Boolean).join(" ")].filter(Boolean).map((l) => <span key={l}>{l}</span>)}</address>}
              {c.label && <small>{c.label}</small>}
            </li>
          ))}
        </ul>
      </Aside>
      <Aside title="Details">
        <ul>
          {p.preferred_name && <li>Goes by {p.preferred_name}</li>}
          <li>{p.birth_date ? `${age(p.birth_date)} years old, born ${date(p.birth_date)}` : <AdultOrNot person={p} />}</li>
          <li>{p.home_club ?? "No home club"}</li>
        </ul>
      </Aside>
      {family.size > 0 && <Aside title="Household"><ul>{[...family].map(([id, f]) => <li key={id}><Link className="link" to={`/members/${id}`}>{f.name}</Link>{f.age !== undefined && f.age < 18 && `, ${f.age}`}</li>)}</ul>{may.map((m) => <small key={m} className="may">{m}</small>)}</Aside>}
      {p.accounts.length > 0 && (
        <Aside title="Pays with">
          <ul>
            {p.accounts.map((a) => (
              <li key={a.id}>
                {a.pays_with ?? "Nothing stored"}
                {a.pays_with_expires_on && <small>Expires {date(a.pays_with_expires_on)}</small>}
                <small>{a.owes_minor > 0 ? <Problem>Owes {money(a.owes_minor, a.currency)}</Problem> : a.owes_minor < 0 ? `${money(-a.owes_minor, a.currency)} credit` : "Nothing due"}{p.accounts.length > 1 && ` at ${a.club}`}</small>
              </li>
            ))}
          </ul>
        </Aside>
      )}
      {p.old_ids.length > 0 && <Aside title="Numbers"><ul>{p.old_ids.map((o) => <li key={o.system + o.value}>{o.value}<small>{o.system === "card" ? "Card" : o.system}</small></li>)}</ul></Aside>}
      <SignedIn id={p.id} name={p.first_name} />
      <Aside title="Notes">
        <ul className="notes">{p.notes.map((n) => <li key={n.id}><p>{n.body}</p><small>{n.author ?? "Unknown"}, {date(n.written_at.slice(0, 10))}</small></li>)}</ul>
        <TextButton onClick={() => setWriting(true)}>Add a note</TextButton>
      </Aside>
      {writing && <Note person={p} onClose={() => setWriting(false)} />}
    </>
  );
}

function Note({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const client = useQueryClient();
  const [key] = useState(once);
  const add = useMutation({
    mutationFn: (body: string) => ask(api.POST("/v1/people/{id}/notes", { params: { path: { id: p.id } }, headers: key, body: { body } })),
    onSuccess: () => { for (const k of ["person", "audit"]) client.invalidateQueries({ queryKey: [k] }); toast("Note saved."); onClose(); },
    onError: () => Object.assign(key, once()),
  });
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!add.isPending) add.mutate(String(new FormData(e.currentTarget).get("body") ?? "")); };
  return (
    <Dialog title={`Note about ${p.first_name}`} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Area label="Note" name="body" rows={4} error={add.error ? (add.error instanceof Failure ? add.error.message : "Something went wrong. Try again.") : undefined} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Save note</Button></footer>
      </form>
    </Dialog>
  );
}

function Edit({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const client = useQueryClient();
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
  const send = (version: number, body: Schemas["PersonChange"]) => ask(api.PATCH("/v1/people/{id}", { params: { path: { id: p.id }, header: { "If-Match": `"${version}"` } }, headers: once(), body }));
  const fresh = () => { for (const key of ["person", "people", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const save = useMutation({
    mutationFn: (form: FormData) => {
      const get = (name: string) => String(form.get(name) ?? "").trim();
      return send(p.version, { first_name: get("first_name"), last_name: get("last_name"), preferred_name: get("preferred_name"), birth_date: get("birth_date"), home_club_id: get("home_club_id") || null });
    },
    onSuccess: (now) => {
      fresh();
      onClose();
      if (now.version === p.version) return;
      const before = { first_name: p.first_name, last_name: p.last_name, preferred_name: p.preferred_name ?? "", birth_date: p.birth_date ?? "", home_club_id: p.home_club_id };
      // Harbor keeps a home club once there is one, so a first one cannot be taken back.
      toast("Changes saved.", p.home_club_id || !now.home_club_id ? async () => { await send(now.version, before); fresh(); } : undefined);
    },
  });
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const stale = save.error instanceof Failure && save.error.status === 412;
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!save.isPending) save.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title={`Edit ${p.first_name} ${p.last_name}`} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {save.error && !(save.error instanceof Failure && save.error.field) && <Failed error={save.error} again={stale ? () => { client.invalidateQueries({ queryKey: ["person", p.id] }); onClose(); } : undefined} />}
        <div className="two"><Field label="First name" name="first_name" defaultValue={p.first_name} error={wrong("first_name")} autoComplete="off" /><Field label="Last name" name="last_name" defaultValue={p.last_name} error={wrong("last_name")} autoComplete="off" /></div>
        <Field label="Goes by" optional name="preferred_name" defaultValue={p.preferred_name ?? ""} autoComplete="off" />
        <div className="two">
          <DateField label="Birth date" optional known name="birth_date" start={p.birth_date} error={wrong("birth_date")} />
          <Choose key={clubs.data?.length} label="Home club" name="home_club_id" defaultValue={p.home_club_id ?? ""}>{!p.home_club_id && <option value="">Not chosen</option>}{clubs.data?.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        </div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}
