import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, once, type Schemas, sure } from "../api";
import { age, date, local, money, month, phone } from "../format";
import { everywhere, may, useSession } from "../session";
import { Area, Aside, Button, Choose, Columns, DateField, Dialog, Empty, Failed, Field, LinkButton, Loading, Menu, Now, Page, Problem, TextButton, toast, Views } from "../ui";
import { AdultOrNot } from "./adult";
import { MemberPayments } from "./billing/account";
import { AddressChange, Earlier, EmergencyChange, linesOf, PhoneChange, WayChange, wayOf } from "./contact-changes";
import { EmailChange } from "./email-change";
import { BlockDialog, Blocked } from "./memberships/blocks";
import { History } from "./memberships/history";
import { Household, unconfirmed } from "./memberships/household";
import { Memberships } from "./memberships/membership";
import { Merge } from "./memberships/merge";
import { RunBy } from "./moving/run-by";
import { MemberBookings } from "./schedule/member";
import { SignedIn } from "./signed-in";

type Person = Schemas["Person"];
const rights: Record<string, string> = { book_for: "book", pay_for: "pay", sign_for: "sign", pick_up: "pick up" };
const list = new Intl.ListFormat(undefined, { type: "conjunction" });

export function Member() {
  const { id = "", "*": view = "" } = useParams();
  const [doing, setDoing] = useState<"edit" | "block">();
  const session = useSession().data;
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })) });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such person" action={<LinkButton to="/members">Go to members</LinkButton>} /></Page>;
  if (q.error) return <Page title="Member"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Member"><Loading rows={8} /></Page>;
  const p = q.data;
  const name = `${p.first_name} ${p.last_name}`;
  const live = p.memberships.find((m) => m.state !== "ended" && m.people.some((c) => c.person_id === p.id));
  const since = p.joined_on && `since ${month(p.joined_on, true)}`;
  const about = p.status === "closed" ? "This record is closed." : [live ? `${live.plan} member` : "No membership", since && (live ? since : `known ${since}`)].filter(Boolean).join(live ? " " : ", ");
  const writes = may(session, ["people.write"]), sees = may(session, ["memberships.read"]);
  const more = [
    ...(may(session, ["memberships.write"]) ? [{ name: "Sell a membership", to: `/members/join?person=${id}` }] : []),
    ...(everywhere(session, "people.write") ? [{ name: "Make two records one", line: true, to: `/members/${id}/merge` }] : []),
    ...(writes ? [{ name: "Block", do: () => setDoing("block") }] : []),
  ];
  if (view === "merge") return <Merge person={p.id} name={name} />;
  return (
    <Page title={name} initials={name} about={about} actions={<>{more.length > 0 && <Menu words="More" items={more} />}{writes && <Button kind="main" onClick={() => setDoing("edit")}>Edit details</Button>}</>}>
      <Views label="Member" items={[{ to: `/members/${id}`, name: "Overview", end: true }, { to: `/members/${id}/household`, name: "Household" }, ...(may(session, ["schedule.read"]) ? [{ to: `/members/${id}/bookings`, name: "Bookings" }] : []), ...(may(session, ["billing.read"]) ? [{ to: `/members/${id}/payments`, name: "Payments" }] : []), ...(sees ? [{ to: `/members/${id}/history`, name: "History" }] : [])]} />
      {!view && may(session, ["imports.run"]) && <RunBy person={id} club={p.home_club_id} />}
      {view === "history" ? <History person={id} /> : view === "household" ? <Household person={p.id} name={name} /> : view === "bookings" ? <MemberBookings person={p} /> : view === "payments" ? <MemberPayments person={p.id} /> : view ? <Empty title="There is nothing at this address" /> : (
        <Columns aside={<Beside person={p} />}>
          <Blocked person={p.id} />
          <Attention person={p} />
          {sees && <Memberships person={p.id} />}
        </Columns>
      )}
      {doing === "edit" && <Edit person={p} onClose={() => setDoing(undefined)} />}
      {doing === "block" && <BlockDialog person={p.id} name={name} onClose={() => setDoing(undefined)} />}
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

/** Who may do what for whom. People with the same rights share a line: Can book and pay for Yara and Mateo. */
function rightsOf(p: Person): { says: string; doubt?: string }[] {
  const lines = new Map<string, { holds: boolean; can: string; names: string[]; doubt?: string }>();
  const add = (holds: boolean, can: string, name: string, doubt?: string) => {
    const key = `${holds} ${can} ${doubt}`;
    const line = lines.get(key) ?? { holds, can, names: [], doubt };
    line.names.push(name);
    lines.set(key, line);
  };
  for (const r of p.relationships) {
    const act = r.rights.filter((x) => x !== "view");
    if (act.length) add(r.holds, `${list.format(act.map((x) => rights[x] ?? x))} for`, r.first_name, r.unconfirmed ? unconfirmed(act) : undefined);
    if (r.rights.includes("view")) add(r.holds, "see the details of", r.first_name, r.unconfirmed ? unconfirmed([]) : undefined);
  }
  const said = [...lines.values()].map((l) => ({ says: l.holds ? `Can ${l.can} ${list.format(l.names)}` : `${list.format(l.names)} can ${l.can} ${p.first_name}`, doubt: l.doubt }));
  return [...said, ...p.relationships.filter((r) => !r.rights.length).map((r) => ({ says: `${r.reads} ${r.first_name}` }))];
}

function Beside({ person: p }: { person: Person }) {
  const [writing, setWriting] = useState(false);
  // What is being changed about how to reach them, and which one. Without one it is a new one.
  const [doing, setDoing] = useState<{ what: "email" | "phone" | "address" | "way" | "emergency" | "earlier"; old?: Person["contacts"][number] }>();
  const close = () => setDoing(undefined);
  const writes = may(useSession().data, ["people.write"]);
  // Everyone in the household, and whoever may do something for them.
  const family = new Map(p.household.filter((h) => h.person_id !== p.id).map((h) => [h.person_id, { name: `${h.first_name} ${h.last_name}`, age: h.birth_date ? age(h.birth_date) : undefined }]));
  for (const r of p.relationships) if (!family.has(r.person_id)) family.set(r.person_id, { name: `${r.first_name} ${r.last_name}`, age: undefined });
  const rights = rightsOf(p);
  return (
    <>
      <Aside title="Contact">
        {!p.contacts.length && <p className="quiet">No email, phone or address</p>}
        <ul>
          {p.contacts.map((c) => (
            <li key={c.id}>
              {c.kind === "email" ? <a href={`mailto:${c.value}`}>{c.value}</a> : c.kind === "phone" ? <a href={`tel:${c.value}`}>{phone(c.value ?? "")}</a>
                : <address>{linesOf(c).map((l) => <span key={l}>{l}</span>)}</address>}
              {c.label && <small>{c.label}</small>}
              {c.decided === false && <small>Nobody has confirmed that it is theirs</small>}
              {c.kind === "email" && c.proven === false && <small>New, and nobody has signed in with it yet</small>}
              {c.by_key && <small>Written by a program</small>}
              {writes && p.status !== "closed" && <div><TextButton aria-label={`Change the ${c.kind} ${c.value ?? c.line1}`} onClick={() => setDoing({ what: c.kind as "email" | "phone" | "address", old: c })}>Change</TextButton></div>}
            </li>
          ))}
        </ul>
        {p.contact_by && <p>Likes to be reached by {wayOf(p.contact_by).toLowerCase()}</p>}
        <Menu words={writes && p.status !== "closed" ? "Add or change" : "More"} items={[
          ...(writes && p.status !== "closed" ? [
            ...(p.contacts.some((c) => c.kind === "email") ? [] : [{ name: "Add an email", do: () => setDoing({ what: "email" }) }]),
            { name: "Add a phone", do: () => setDoing({ what: "phone" }) },
            { name: "Add an address", do: () => setDoing({ what: "address" }) },
            { name: "How they like to be reached", do: () => setDoing({ what: "way" }) },
          ] : []),
          { name: "Earlier contacts", do: () => setDoing({ what: "earlier" }) },
        ]} />
      </Aside>
      {(p.emergency_contacts?.length || (writes && p.status !== "closed")) && (
        <Aside title="In an emergency">
          {p.emergency_contacts?.length ? <ul>{p.emergency_contacts.map((c) => <li key={c.name + c.phone}>{c.name}{c.relation && <small>{c.relation}</small>}<div><a href={`tel:${c.phone}`}>{phone(c.phone)}</a></div></li>)}</ul> : <p className="quiet">Nobody to call yet</p>}
          {writes && p.status !== "closed" && <TextButton onClick={() => setDoing({ what: "emergency" })}>{p.emergency_contacts?.length ? "Change" : "Add somebody to call"}</TextButton>}
        </Aside>
      )}
      <Aside title="Details">
        <ul>
          {p.preferred_name && <li>Goes by {p.preferred_name}</li>}
          <li>{p.birth_date ? `${age(p.birth_date)} years old, born ${date(p.birth_date)}` : <AdultOrNot person={p} />}</li>
          <li>{p.home_club ?? "No home club"}</li>
        </ul>
      </Aside>
      {family.size > 0 && <Aside title="Household"><ul>{[...family].map(([id, f]) => <li key={id}><Link className="link" to={`/members/${id}`}>{f.name}</Link>{f.age !== undefined && f.age < 18 && `, ${f.age}`}</li>)}</ul>{rights.map((m) => <div key={m.says + m.doubt} className="may"><small>{m.says}</small>{m.doubt && <small><Problem>{m.doubt}</Problem></small>}</div>)}</Aside>}
      {p.accounts.length > 0 && (
        <Aside title="Pays with">
          <ul>
            {p.accounts.map((a) => (
              <li key={a.id}>
                {a.pays_with ?? (a.way_to_pay === "none_chosen" ? "No way to pay is chosen" : "Nothing stored")}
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
        {writes && <TextButton onClick={() => setWriting(true)}>Add a note</TextButton>}
      </Aside>
      {doing?.what === "email" && <EmailChange person={p} old={doing.old} onClose={close} />}
      {doing?.what === "phone" && <PhoneChange person={p} old={doing.old} onClose={close} />}
      {doing?.what === "address" && <AddressChange person={p} old={doing.old} onClose={close} />}
      {doing?.what === "way" && <WayChange person={p} onClose={close} />}
      {doing?.what === "emergency" && <EmergencyChange person={p} onClose={close} />}
      {doing?.what === "earlier" && <Earlier person={p} writes={writes && p.status !== "closed"} onClose={close} />}
      {writing && <Note person={p} onClose={() => setWriting(false)} />}
    </>
  );
}

function Note({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const client = useQueryClient();
  const [key] = useState(once);
  const add = useMutation({
    mutationFn: (body: string) => ask(api.POST("/v1/people/{id}/notes", { params: { path: { id: p.id } }, headers: key, body: { body } })),
    onSuccess: () => { for (const k of ["person", "audit", "timeline"]) client.invalidateQueries({ queryKey: [k] }); toast("Note saved."); onClose(); },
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
  const send = (version: number, body: Schemas["PersonChange"]) => { const key = once(); return sure(() => api.PATCH("/v1/people/{id}", { params: { path: { id: p.id }, header: { "If-Match": `"${version}"` } }, headers: key, body })); };
  const fresh = () => { for (const key of ["person", "people", "audit", "timeline", "family"]) client.invalidateQueries({ queryKey: [key] }); };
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
