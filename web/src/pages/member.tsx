import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, once, type Schemas } from "../api";
import { age, ago, date, every, local, moment, money, phone } from "../format";
import { Button, Dialog, Empty, Failed, Field, Icon, type IconName, LinkButton, Loading, Page, Panel, State } from "../ui";
import { Entry } from "./activity";

type Person = Schemas["Person"];
const rights: Record<string, string> = { book_for: "book", pay_for: "pay", view: "see details", sign_for: "sign", pick_up: "pick up" };
const list = new Intl.ListFormat(undefined, { type: "conjunction" });

export function Member() {
  const { id = "" } = useParams();
  const [editing, setEditing] = useState(false);
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })) });
  const back = <Link className="back" to="/members"><Icon name="back" size={16} />Members</Link>;
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <>{back}<Page title="Not found"><Empty title="There is no such person" action={<LinkButton to="/members">Find someone else</LinkButton>} /></Page></>;
  if (q.error) return <>{back}<Page title="Member"><Failed error={q.error} again={() => q.refetch()} /></Page></>;
  if (!q.data) return <>{back}<Page title="Member"><Loading rows={12} /></Page></>;
  const p = q.data;
  const facts = [p.preferred_name && `Goes by ${p.preferred_name}`, p.birth_date && `${age(p.birth_date)} years old, born ${date(p.birth_date)}`, p.home_club, p.joined_on && `Joined ${date(p.joined_on)}`].filter(Boolean);
  return (
    <>
      {back}
      <Page title={`${p.first_name} ${p.last_name}`} about={facts.join(" · ")} actions={<Button onClick={() => setEditing(true)}>Edit</Button>}>
        <Standing person={p} />
        <div className="grid wide-left">
          <div className="stack">
            <Memberships person={p} />
            <Notes person={p} />
            <History id={p.id} />
          </div>
          <div className="stack">
            <Contacts person={p} />
            <Family person={p} />
            <Accounts person={p} />
            {p.old_ids.length > 0 && <Panel title="Known elsewhere as"><dl className="pairs">{p.old_ids.map((o) => <div key={o.system + o.value}><dt>{o.system === "card" ? "Card" : o.system}</dt><dd className="code">{o.value}</dd></div>)}</dl></Panel>}
          </div>
        </div>
        {editing && <Edit person={p} onClose={() => setEditing(false)} />}
      </Page>
    </>
  );
}

/** The first thing on the page: is everything in order, and if not, what needs doing. */
function Standing({ person: p }: { person: Person }) {
  const live = p.memberships.filter((m) => m.state === "active" && m.people.some((c) => c.person_id === p.id));
  const icon: Record<string, IconName> = { stop: "alert", warn: "alert", info: "info" };
  if (!p.flags.length && live.length) return <p className="standing good"><Icon name="check" /><span><strong>All in order.</strong> {list.format([...new Set(live.map((m) => m.plan))])} at {list.format([...new Set(live.map((m) => m.club))])}.</span></p>;
  if (!p.flags.length) return <p className="standing"><Icon name="stop" /><span><strong>No active membership.</strong></span></p>;
  return <ul className={`standing ${p.flags[0]!.level}`} aria-label="Needs attention">{p.flags.map((f, n) => <li key={f.code + n} className={f.level}><Icon name={icon[f.level] ?? "info"} /><span>{local(f.text)}</span></li>)}</ul>;
}

function Memberships({ person: p }: { person: Person }) {
  return (
    <Panel title="Memberships">
      {!p.memberships.length && <p className="nothing">None yet.</p>}
      <ul className="cards">
        {p.memberships.map((m) => (
          <li key={m.id} className={m.state === "ended" ? "past" : ""}>
            <div className="line"><h3>{m.plan}</h3><State of={m.state} /><span className="price">{money(m.amount_minor, m.currency)} <small>{every[m.billing_cadence]}</small></span></div>
            <p className="sub">{m.club}. {m.state === "pending" ? "Starts" : "Since"} {date(m.starts_on)}{m.ends_on && `, ${m.state === "ended" ? "ended" : "ends"} ${date(m.ends_on)}`}{m.commitment_ends_on && m.state !== "ended" && `. Committed until ${date(m.commitment_ends_on)}`}.</p>
            {m.freezes.map((f) => <p key={f.starts_on} className="sub">Frozen {date(f.starts_on)} {f.ends_on ? `to ${date(f.ends_on)}` : "with no end date"}{f.reason && `, ${f.reason.toLowerCase()}`}.</p>)}
            <p className="names">
              {m.people.length ? <>Covers {m.people.map((c, n) => <span key={c.person_id}>{n > 0 && ", "}{c.person_id === p.id ? c.first_name : <Link to={`/members/${c.person_id}`}>{c.last_name === p.last_name ? c.first_name : `${c.first_name} ${c.last_name}`}</Link>}</span>)}</> : "Covers nobody"}
              {m.payer_id !== p.id && <>. Paid by <Link to={`/members/${m.payer_id}`}>{m.payer_name}</Link></>}
            </p>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Contacts({ person: p }: { person: Person }) {
  const icon: Record<string, IconName> = { email: "mail", phone: "phone", address: "home" };
  return (
    <Panel title="Contact">
      {!p.contacts.length && <p className="nothing">No email, phone or address.</p>}
      <ul className="contacts">
        {p.contacts.map((c) => (
          <li key={c.id}>
            <Icon name={icon[c.kind] ?? "info"} />
            <div>
              {c.kind === "email" && <a href={`mailto:${c.value}`}>{c.value}</a>}
              {c.kind === "phone" && <a href={`tel:${c.value}`}>{phone(c.value ?? "")}</a>}
              {c.kind === "address" && <address>{[c.line1, c.line2, [c.city, c.region, c.postal_code].filter(Boolean).join(" ")].filter(Boolean).map((l) => <span key={l}>{l}</span>)}</address>}
              {(c.label || !c.is_primary) && <span className="sub">{[c.label, !c.is_primary && "extra"].filter(Boolean).join(", ")}</span>}
            </div>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Family({ person: p }: { person: Person }) {
  const ties = new Map<string, { name: string; says: string[]; role?: string }>();
  const of = (id: string, name: string) => ties.get(id) ?? ties.set(id, { name, says: [] }).get(id)!;
  for (const h of p.household) if (h.person_id !== p.id) of(h.person_id, `${h.first_name} ${h.last_name}`).role = h.birth_date && age(h.birth_date) < 18 ? `Child, ${age(h.birth_date)}` : h.role === "child" ? "Child, grown up" : "Adult";
  for (const r of p.relationships) {
    const can = r.rights.map((x) => rights[x] ?? x);
    of(r.person_id, `${r.first_name} ${r.last_name}`).says.push(can.length ? (r.holds ? `${p.first_name} can ${list.format(can)} for ${r.first_name}` : `${r.first_name} can ${list.format(can)} for ${p.first_name}`) : r.reads);
  }
  return (
    <Panel title="Household" aside={p.household[0] && <span className="sub">{p.household[0].household_name}</span>}>
      {!ties.size && <p className="nothing">Nobody else.</p>}
      <ul className="ties">
        {[...ties].map(([id, t]) => <li key={id}><div className="line"><Link to={`/members/${id}`}>{t.name}</Link>{t.role && <span className="sub">{t.role}</span>}</div>{t.says.map((s) => <p key={s} className="sub">{s.replace("see details for", "see the details of")}</p>)}</li>)}
      </ul>
    </Panel>
  );
}

function Accounts({ person: p }: { person: Person }) {
  if (!p.accounts.length) return null;
  return (
    <Panel title="Balance">
      <ul className="accounts">
        {p.accounts.map((a) => (
          <li key={a.id}>
            <div className="line"><span>{a.club}</span><strong className={a.owes_minor > 0 ? "owes" : ""}>{a.owes_minor < 0 ? `${money(-a.owes_minor, a.currency)} credit` : a.owes_minor > 0 ? `Owes ${money(a.owes_minor, a.currency)}` : "Paid up"}</strong></div>
            <p className="sub">{a.pays_with ? `Pays with ${a.pays_with}${a.pays_with_expires_on ? `, good until ${date(a.pays_with_expires_on)}` : ""}` : "No way to pay stored"}</p>
          </li>
        ))}
      </ul>
    </Panel>
  );
}

function Notes({ person: p }: { person: Person }) {
  const client = useQueryClient();
  const [text, setText] = useState("");
  const [key, setKey] = useState(once);
  const add = useMutation({
    mutationFn: () => ask(api.POST("/v1/people/{id}/notes", { params: { path: { id: p.id } }, headers: key, body: { body: text } })),
    onSuccess: () => { setText(""); setKey(once()); client.invalidateQueries({ queryKey: ["person", p.id] }); client.invalidateQueries({ queryKey: ["audit"] }); },
    onError: () => setKey(once()),
  });
  return (
    <Panel title="Notes">
      <form className="write" onSubmit={(e) => { e.preventDefault(); if (text.trim() && !add.isPending) add.mutate(); }}>
        <label><span className="hidden">Write a note</span><textarea rows={text ? 3 : 1} value={text} onChange={(e) => setText(e.target.value)} placeholder="Write a note for the team" /></label>
        {text.trim() && <Button type="submit" kind="main" busy={add.isPending}>Save note</Button>}
      </form>
      {add.error && <Failed error={add.error} />}
      <ul className="notes">{p.notes.map((n) => <li key={n.id}><p>{n.body}</p><p className="sub">{n.author ?? "Unknown"}, <time dateTime={n.written_at} title={moment(n.written_at)}>{ago(n.written_at)}</time></p></li>)}</ul>
    </Panel>
  );
}

function History({ id }: { id: string }) {
  const q = useInfiniteQuery({
    queryKey: ["audit", id], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/audit-log", { params: { query: { person_id: id, after: pageParam, limit: 10 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const entries = q.data?.pages.flatMap((p) => p.entries) ?? [];
  return (
    <Panel title="Changes in Harbor">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !entries.length ? <p className="nothing">Unchanged since it was moved in.</p> : <ol className="entries">{entries.map((e) => <Entry key={e.id} entry={e} own />)}</ol>}
      {q.hasNextPage && <div className="more"><Button busy={q.isFetchingNextPage} onClick={() => q.fetchNextPage()}>Show more</Button></div>}
    </Panel>
  );
}

function Edit({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const client = useQueryClient();
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
  const save = useMutation({
    mutationFn: (form: FormData) => {
      const get = (name: string) => String(form.get(name) ?? "").trim();
      return ask(api.PATCH("/v1/people/{id}", {
        params: { path: { id: p.id }, header: { "If-Match": `"${p.version}"` } }, headers: once(),
        body: { first_name: get("first_name"), last_name: get("last_name"), preferred_name: get("preferred_name"), birth_date: get("birth_date"), home_club_id: get("home_club_id") || null },
      }));
    },
    onSuccess: () => { for (const key of ["person", "people", "audit"]) client.invalidateQueries({ queryKey: [key] }); onClose(); },
  });
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const stale = save.error instanceof Failure && save.error.status === 412;
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!save.isPending) save.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title={`Edit ${p.first_name} ${p.last_name}`} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {save.error && !(save.error instanceof Failure && save.error.field) && <Failed error={save.error} again={stale ? () => { client.invalidateQueries({ queryKey: ["person", p.id] }); onClose(); } : undefined} />}
        <div className="two"><Field label="First name" name="first_name" defaultValue={p.first_name} autoFocus error={wrong("first_name")} autoComplete="off" /><Field label="Last name" name="last_name" defaultValue={p.last_name} error={wrong("last_name")} autoComplete="off" /></div>
        <Field label="Goes by" name="preferred_name" defaultValue={p.preferred_name ?? ""} hint="What they like to be called, if it is different." autoComplete="off" />
        <div className="two">
          <Field label="Birth date" name="birth_date" type="date" defaultValue={p.birth_date ?? ""} error={wrong("birth_date")} />
          <div className="field"><label htmlFor="home">Home club</label><select key={clubs.data?.length} id="home" name="home_club_id" defaultValue={p.home_club_id ?? ""}>{!p.home_club_id && <option value="">Not chosen</option>}{clubs.data?.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select></div>
        </div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}
