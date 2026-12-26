import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { useKept } from "../kept";
import { useToday } from "../club";
import { age, date, local, many, money, month, phone } from "../format";
import { everywhere, may, useSession } from "../session";
import { Area, Aside, Button, Choose, Columns, DateField, Dialog, Empty, Failed, Field, Icon, LinkButton, Loading, Menu, Now, Page, Problem, TextButton, toast, Views } from "../ui";
import { AdultOrNot } from "./adult";
import { MemberPayments, Owes, TakeOwed } from "./billing/account";
import { EmailChange } from "./email-change";
import { MemberMessages, MemberPapers, MemberVisits } from "./desk/member-parts";
import { BlockDialog, Blocked } from "./memberships/blocks";
import { History } from "./memberships/history";
import { Household, rights, unconfirmed } from "./memberships/household";
import { EndFreeze, Memberships } from "./memberships/membership";
import { Merge } from "./memberships/merge";
import { wrongIn } from "./memberships/saving";
import { RunBy } from "./moving/run-by";
import { AppointmentForm } from "./schedule/appointment";
import { MemberBookings, NextBookings } from "./schedule/member";
import { SignedIn } from "./signed-in";
import { Needs } from "./settings/entry";

type Person = Schemas["Person"];
/** What the views of a member need beside the right to see members. */
const needs: Record<string, string[]> = { bookings: ["schedule.read"], payments: ["accounts.read"], visits: ["desk.use"], documents: ["documents.read"], history: ["memberships.read"], merge: ["people.write"] };
const list = new Intl.ListFormat(undefined, { type: "conjunction" });

export function Member() {
  const { id = "", "*": view = "" } = useParams();
  const [doing, setDoing] = useState<"edit" | "block" | "book">();
  const session = useSession().data, today = useToday("");
  const q = useQuery({ queryKey: ["person", id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id } } })) });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such person" action={<LinkButton to="/members">Go to members</LinkButton>} /></Page>;
  if (q.error) return <Page title="Member"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Member"><Loading rows={8} /></Page>;
  const p = q.data;
  const name = `${p.first_name} ${p.last_name}`;
  const theirs = p.memberships.filter((m) => m.state !== "ended" && m.people.some((c) => c.person_id === p.id)), live = theirs.find((m) => m.state === "active") ?? theirs[0];
  const others = [...new Map(p.memberships.filter((m) => m.state !== "ended" && m.payer_id === p.id).flatMap((m) => m.people).map((c) => [c.person_id, `${c.first_name} ${c.last_name}`])).values()];
  const none = others.length ? `Pays for ${others.length > 2 ? `${others.length} people` : list.format(others)}` : "No membership";
  const last = p.memberships.filter((m) => m.state === "ended" && m.ends_on && m.people.some((c) => c.person_id === p.id)).sort((a, b) => b.ends_on!.localeCompare(a.ends_on!))[0];
  const frozen = live?.freezes.find((f) => f.starts_on <= today && (!f.ends_on || f.ends_on >= today));
  const state = !live ? (others.length || !last ? none : `Membership ended ${date(last.ends_on!)}`) : live.state === "pending" ? `Starts ${date(live.starts_on)}` : live.state === "frozen" ? `Frozen${frozen?.ends_on ? ` until ${date(frozen.ends_on)}` : ""}` : live.ends_on ? `Leaving ${date(live.ends_on)}` : "Active";
  const number = p.old_ids.map((o) => o.value).sort()[0], credit = p.accounts.length === 1 && p.accounts[0]!.owes_minor < 0 ? p.accounts[0]! : undefined;
  const writes = may(session, ["people.write"]), sees = may(session, ["memberships.read"]), reads = may(session, ["accounts.read"]), calendar = may(session, ["schedule.read"]);
  const standing: ReactNode[] = p.status === "closed" ? ["This record is closed"] : [
    <b>{state}</b>, live?.plan, live?.club ?? p.home_club, p.birth_date && many(age(p.birth_date), "year"), number && `Number ${number}`,
    credit && reads && `${money(-credit.owes_minor, credit.currency)} in credit`,
  ];
  const open = p.status !== "closed", sells = open && may(session, ["memberships.sell"]), books = open && may(session, ["bookings.write"]);
  // What this person needs next is the black button. The payments page has its own.
  const owing = open && view !== "payments" && reads && may(session, ["billing.write"]) ? p.accounts.find((a) => a.owes_minor > 0) : undefined;
  const joins = sells && !live && !others.length;
  const book = (main: boolean) => books && <Menu words="Book" look={main ? "button main" : "button plain"} items={[{ name: "A class", note: "Choose it in the calendar", to: "/schedule" }, { name: "Time with a coach", note: "From the free times", do: () => setDoing("book") }]} />;
  const join = (main: boolean) => joins && <LinkButton kind={main ? "main" : undefined} to={`/members/join?person=${id}`}>{last ? "Renew" : "Sell a membership"}</LinkButton>;
  // Somebody frozen can still book for a day after it, but that is not what they come for.
  const ending = open && live?.state === "frozen", next = joins ? join(true) : ending ? <>{book(false)}<EndFreeze person={id} /></> : book(true);
  const more = [
    ...(sells && !joins ? [{ name: "Sell a membership", to: `/members/join?person=${id}` }] : []),
    ...(everywhere(session, "people.write") ? [{ name: "Make two records one", line: true, to: `/members/${id}/merge` }] : []),
    ...(writes ? [{ name: "Block", do: () => setDoing("block") }] : []),
  ];
  if (session && needs[view] && !may(session, needs[view])) return <Needs session={session} any={needs[view]}>{null}</Needs>;
  if (view === "merge") return <Merge person={p.id} name={name} />;
  return (
    <Page title={name} initials={name} standing={standing} actions={<>{more.length > 0 && <Menu label={`More for ${name}`} look="button plain icon-only dots" words={<Icon name="more" size={18} />} items={more} />}{(owing || joins) && book(false)}{owing ? <>{join(false)}<TakeOwed main person={id} account={owing.id} /></> : next}</>}>
      <Views label="Member" items={[{ to: `/members/${id}`, name: "Overview", on: !view || view === "household" }, ...(may(session, ["desk.use"]) ? [{ to: `/members/${id}/visits`, name: "Visits" }] : []), ...(sees && calendar ? [{ to: `/members/${id}/bookings`, name: "Bookings" }] : []), ...(reads ? [{ to: `/members/${id}/payments`, name: "Payments" }] : []), ...(may(session, ["documents.read"]) ? [{ to: `/members/${id}/documents`, name: "Documents" }] : []), { to: `/members/${id}/messages`, name: "Messages" }, ...(sees ? [{ to: `/members/${id}/history`, name: "History" }] : [])]} />
      {!view && may(session, ["imports.run"]) && <RunBy person={id} club={p.home_club_id} />}
      {view === "history" ? <History person={id} /> : view === "household" ? <Household person={p.id} name={name} /> : view === "bookings" ? <MemberBookings person={p} /> : view === "payments" ? <MemberPayments person={p.id} /> : view === "visits" ? <MemberVisits person={p} /> : view === "documents" ? <MemberPapers person={p} /> : view === "messages" ? <MemberMessages person={p} /> : view ? <Empty title="There is nothing at this address" /> : (
        <Columns aside={<Beside person={p} onEdit={writes ? () => setDoing("edit") : undefined} />}>
          <Blocked person={p.id} />
          <Attention person={p} />
          {sees ? <Memberships person={p.id} ending={ending && !owing} /> : calendar && <MemberBookings person={p} />}
          {sees && calendar && <NextBookings person={p.id} />}
        </Columns>
      )}
      {doing === "edit" && <Edit person={p} onClose={() => setDoing(undefined)} />}
      {doing === "book" && <AppointmentForm person={p} onClose={() => setDoing(undefined)} />}
      {doing === "block" && <BlockDialog person={p.id} name={name} onClose={() => setDoing(undefined)} />}
    </Page>
  );
}

/** What needs doing. The end of a membership and a freeze stand with the membership itself. */
function Attention({ person: p }: { person: Person }) {
  const reads = may(useSession().data, ["accounts.read"]);
  const flags = p.flags.filter((f) => !["closed", "frozen", "ending", "starting", ...(reads ? ["owes"] : [])].includes(f.code)).map((f) => local(f.text));
  const owing = reads ? p.accounts.filter((a) => a.owes_minor > 0) : [];
  const [first, ...others] = flags;
  if (owing.length) return owing.map((a, n) => <Owes key={a.id} person={p.id} account={a} many={p.accounts.length > 1} label={n ? `Owed at ${a.club}` : "Needs attention"} first={n === 0}>{!n && flags.map((f) => <p key={f}>{f}</p>)}</Owes>);
  if (!first) return null;
  return <Now label="Needs attention" problem title={first.replace(/\.$/, "")}>{others.map((o) => <p key={o}>{o}</p>)}</Now>;
}

/** Who may do what for whom, under the name of the other: Petra may book and pay. */
function rightsWith(p: Person, other: string): { says: string; doubt?: string }[] {
  return p.relationships.filter((r) => r.person_id === other).map((r) => {
    if (!r.rights.length) return { says: `${r.reads} ${r.first_name}` };
    const all = Object.keys(rights).every((x) => r.rights.includes(x));
    const does = all ? "do everything" : list.format(Object.entries(rights).filter(([x]) => r.rights.includes(x)).map(([, word]) => word.toLowerCase()));
    return { says: r.holds ? `${p.first_name} may ${does}` : `May ${does}`, doubt: r.unconfirmed ? unconfirmed(r.rights) : undefined };
  });
}

function Beside({ person: p, onEdit }: { person: Person; onEdit?: () => void }) {
  const [writing, setWriting] = useState(false);
  // The email that is being put right, or a first one.
  const [email, setEmail] = useState<Person["contacts"][number] | "new">();
  const writes = may(useSession().data, ["people.write"]);
  // Everyone in the household, and whoever may do something for them.
  const family = new Map(p.household.filter((h) => h.person_id !== p.id).map((h) => [h.person_id, { name: `${h.first_name} ${h.last_name}`, age: h.birth_date ? age(h.birth_date) : undefined }]));
  for (const r of p.relationships) if (!family.has(r.person_id)) family.set(r.person_id, { name: `${r.first_name} ${r.last_name}`, age: undefined });
  return (
    <>
      {(writes || p.notes.length > 0) && <Aside title="Notes">
        <ul className="notes">{p.notes.map((n) => <li key={n.id}><p>{n.body}</p><small>{n.author ?? "Unknown"}, {date(n.written_at.slice(0, 10))}</small></li>)}</ul>
        {writes && <TextButton onClick={() => setWriting(true)}>Add a note</TextButton>}
      </Aside>}
      <Aside title="Contact">
        {!p.contacts.length && <p className="quiet">No email, phone or address</p>}
        <ul>
          {p.contacts.map((c) => (
            <li key={c.id}>
              {c.kind === "email" ? <a href={`mailto:${c.value}`}>{c.value}</a> : c.kind === "phone" ? <a href={`tel:${c.value}`}>{phone(c.value ?? "")}</a>
                : <address>{[c.line1, c.line2, [c.city, c.region, c.postal_code].filter(Boolean).join(" ")].filter(Boolean).map((l) => <span key={l}>{l}</span>)}</address>}
              {c.label && <small className="first-big">{c.label}</small>}
              {c.decided === false && <small>Nobody has confirmed that it is theirs</small>}
              {writes && c.kind === "email" && <div><TextButton aria-label={`Change the email ${c.value}`} onClick={() => setEmail(c)}>Change</TextButton></div>}
            </li>
          ))}
        </ul>
        {writes && p.status !== "closed" && !p.contacts.some((c) => c.kind === "email") && <TextButton onClick={() => setEmail("new")}>Add an email</TextButton>}
      </Aside>
      <Aside title="Details" action={onEdit && <TextButton aria-label="Edit details" onClick={onEdit}>Edit</TextButton>}>
        <ul>
          {p.preferred_name && <li>Goes by {p.preferred_name}</li>}
          <li>{p.birth_date ? `${age(p.birth_date)} years old, born ${date(p.birth_date)}` : <AdultOrNot person={p} />}</li>
          <li>{p.home_club ?? "No home club"}</li>
          {p.joined_on && <li>Added {month(p.joined_on, true)}</li>}
        </ul>
      </Aside>
      <Aside title="Household" action={<Link className="link" aria-label="Open the household" to={`/members/${p.id}/household`}>Open</Link>}>{!family.size && <p className="quiet">Nobody else</p>}<ul>{[...family].map(([id, f]) => <li key={id}><Link className="link" to={`/members/${id}`}>{f.name}</Link>{f.age !== undefined && f.age < 18 && `, ${f.age}`}{rightsWith(p, id).map((m) => <div key={m.says}><small>{m.says}</small>{m.doubt && <small><Problem>{m.doubt}</Problem></small>}</div>)}</li>)}</ul></Aside>
      {p.accounts.length > 0 && (
        <Aside title="Pays with">
          <ul>
            {p.accounts.map((a) => (
              <li key={a.id}>
                {a.pays_with ?? (a.way_to_pay === "none_chosen" ? "No way to pay is chosen" : "Nothing stored")}
                {a.pays_with_expires_on && <small>Expires {date(a.pays_with_expires_on)}</small>}
                {(a.owes_minor <= 0 || p.accounts.length > 1) && <small>{[a.owes_minor > 0 ? "" : a.owes_minor < 0 ? `${money(-a.owes_minor, a.currency)} credit` : "Nothing due", p.accounts.length > 1 && `at ${a.club}`].filter(Boolean).join(" ").replace(/^at /, "At ")}</small>}
              </li>
            ))}
          </ul>
        </Aside>
      )}
      {p.old_ids.length > 0 && <Aside title="Member and card numbers"><ul>{p.old_ids.map((o) => <li key={o.system + o.value}>{o.value}<small className="first-big">{o.system.replace(/[-_]+/g, " ")}</small></li>)}</ul></Aside>}
      <SignedIn id={p.id} name={p.first_name} />
      {email && <EmailChange person={p} old={email === "new" ? undefined : email} onClose={() => setEmail(undefined)} />}
      {writing && <Note person={p} onClose={() => setWriting(false)} />}
    </>
  );
}

function Note({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const client = useQueryClient();
  const add = useKept(
    (body: string, key) => ask(api.POST("/v1/people/{id}/notes", { params: { path: { id: p.id } }, headers: key, body: { body } })),
    () => { for (const k of ["person", "audit", "timeline"]) client.invalidateQueries({ queryKey: [k] }); toast("Note saved."); onClose(); },
  );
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
  const send = (version: number, body: Schemas["PersonChange"]) => sure(() => api.PATCH("/v1/people/{id}", { params: { path: { id: p.id }, header: { "If-Match": `"${version}"` } }, body }));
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
  const wrong = wrongIn(save, ["first_name", "last_name"]);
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
