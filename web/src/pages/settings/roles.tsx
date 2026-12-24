import { useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { Failure, sure } from "../../api";
import { useKept } from "../../kept";
import { useClub } from "../../club";
import { count, many } from "../../format";
import { among, find } from "../../lists";
import { type Session, useSession } from "../../session";
import { Button, type Col, Dialog, Empty, Failed, Field, LinkButton, Loading, Page, PickerField, Rows, Section, Tick, toast, useFirstWrong, useLine } from "../../ui";
import { canGive, Changes, RightsPicker, type Role, useClubs, useRoles, useStaff } from "./parts";
import { clubNames, grouped, right, why } from "./rights";

const people = (r: Role) => `${many(r.people, "person", "people")}${r.groups ? ` and ${many(r.groups, "group")}` : ""}`;
const everywhere = (s?: Session) => s?.permissions["staff.manage"] === null;
const Yes = () => <svg className="yes" width="18" height="18" viewBox="0 0 18 18" role="img" aria-label="Yes"><path d="M3.500 9.500l3.600 3.600L14.500 5" fill="none" stroke="currentColor" strokeWidth="2.200" /></svg>;

/** Every right in its group, with columns that say who has it. */
function Matrix({ label, head, every, cells, plain }: { label: string; head: ReactNode; every: string[]; cells: (permission: string) => ReactNode[]; plain?: boolean }) {
  const box = useRef<HTMLDivElement>(null);
  useLine(box);
  return (
    <div className="scroll" ref={box} role="region" aria-label={label} tabIndex={0}>
      <table className={plain ? "matrix two-wide" : "matrix"} aria-label={label}>
        <thead><tr><td />{head}</tr></thead>
        {grouped(every).map((g) => (
          <tbody key={g.group}>
            <tr className="group"><th colSpan={20} scope="rowgroup">{g.group}</th></tr>
            {g.items.map(([p, words]) => <tr key={p}><th scope="row">{words}</th>{cells(p).map((c, n) => <td key={n}>{c === true ? <Yes /> : c === false ? <span className="no">No</span> : c}</td>)}</tr>)}
          </tbody>
        ))}
      </table>
    </div>
  );
}

const asks = (role: Role) => role.offered.length + role.offered_away.length > 0;

/** What an update suggests for this role: a permission that is new, and ones it can do without. Either answer saves the role, and it is not asked again. */
function Offer({ role }: { role: Role }) {
  const client = useQueryClient();
  const { offered: more, offered_away: less } = role;
  const answer = useKept(
    (permissions: string[], key) => sure(() => api.PUT("/v1/roles/{id}", { params: { path: { id: role.id }, header: { "If-Match": `"${role.version}"` } }, headers: key, body: { name: role.name, about: role.about, permissions } })),
    (_, permissions) => { for (const kind of ["roles", "session", "audit"]) client.invalidateQueries({ queryKey: [kind] }); toast(permissions === role.permissions ? `${role.name} stays as it is.` : less.length ? `${role.name} can no longer: ${less.map((p) => right(p)).join(", ")}.` : "Role saved."); },
  );
  const lacks = more.map((p) => right(p)).map((w) => (w.charAt(0).toLowerCase() + w.slice(1)).replace(" and ", " or ")).join(", ");
  const next = [...role.permissions.filter((p) => !less.includes(p)), ...more];
  const yes = !less.length ? "Allow" : !more.length ? "Take away" : "Change the role";
  return (
    <div className="section" role="group" aria-label={`New for ${role.name}`}>
      {more.length > 0 && <p>{role.name} cannot {lacks} yet.{!less.length && " Allow it?"}</p>}
      {less.length > 0 && <><p>{role.name} can do more than this work needs. Take these away?</p><ul>{less.map((p) => <li key={p}>{right(p)}</li>)}</ul>{less.includes("billing.read") && <p className="quiet">The balance, bills and payments of one member stay open to them.</p>}</>}
      {answer.error && <Failed error={answer.error} />}
      <div className="actions"><Button busy={answer.isPending} onClick={() => answer.mutate(next)}>{yes}</Button><Button kind="plain" disabled={answer.isPending} onClick={() => answer.mutate(role.permissions)}>{less.length ? "Keep as it is" : "Not now"}</Button></div>
    </div>
  );
}

const columns: Col<Role>[] = [
  { key: "about", name: "What it is for", width: 520, cell: (r) => r.about, phone: "below" },
  { key: "people", name: "People", width: 110, right: true, sort: "people", cell: (r) => (r.people ? count(r.people) : <span className="quiet">Nobody</span>), phone: "right" },
  { key: "groups", name: "Directory groups", width: 150, right: true, sort: "groups", held: (r) => r.groups, cell: (r) => (r.groups ? count(r.groups) : null) },
];
const by = { name: (r: Role) => r.name, people: (r: Role) => r.people, groups: (r: Role) => r.groups };

/** Two or three roles side by side, first with what one can do and another cannot. */
export function Compare() {
  const [query, setQuery] = useSearchParams(), roles = useRoles(), [whole, setWhole] = useState(false);
  const all = roles.data?.roles ?? [], find = useMemo(() => among("roles", (roles.data?.roles ?? []).map((r) => ({ id: r.id, name: r.name }))), [roles.data]);
  const chosen = (query.get("roles") ?? "").split(",").flatMap((id) => all.find((r) => r.id === id) ?? []);
  const has = (r: Role, p: string) => r.everything || r.permissions.includes(p);
  const every = (roles.data?.permissions ?? []).filter((p) => whole || new Set(chosen.map((r) => has(r, p))).size > 1);
  return (
    <Page title="Compare roles">
      {roles.error ? <Failed error={roles.error} again={() => roles.refetch()} /> : !roles.data ? <Loading rows={12} /> : (
        <>
          <div className="narrow over-table">
            <PickerField label="Roles" hint="Two or three." many find={find} value={chosen.map((r) => r.id)} onChange={(ids) => setQuery(ids.length ? { roles: ids.slice(-3).join(",") } : {}, { replace: true })} />
            {chosen.length > 1 && <Tick label="Also show what they have in common" checked={whole} onChange={(e) => setWhole(e.target.checked)} />}
          </div>
          {chosen.length > 1 && (every.length ? <Matrix plain label="Roles side by side" every={every} cells={(p) => chosen.map((r) => has(r, p))} head={chosen.map((r) => <th key={r.id} scope="col"><Link to={`/settings/roles/${r.id}`}>{r.name}</Link><small>{people(r)}</small></th>)} /> : <p>These roles can do the same.</p>)}
        </>
      )}
    </Page>
  );
}

export function Roles() {
  const [roles, session] = [useRoles(), useSession()];
  const all = roles.data?.roles ?? [];
  return (
    <Page title="Roles" actions={<><LinkButton to="/settings/roles/check">Check a person</LinkButton><LinkButton to="/settings/roles/compare">Compare roles</LinkButton>{everywhere(session.data) && <LinkButton kind="main" to="/settings/roles/new">Add a role</LinkButton>}</>}>
      {roles.error ? <Failed error={roles.error} again={() => roles.refetch()} /> : !roles.data ? <Loading rows={12} /> : (
        <>
          {everywhere(session.data) && all.filter((r) => asks(r) && canGive(session.data, r, roles.data.permissions)).map((r) => <Offer key={r.id} role={r} />)}
          <Rows<Role> name="roles" label="Roles" rows={all} first={{ name: "Role", width: 230, sort: "name", cell: (r) => r.name }} columns={columns} by={by} sort="name" to={(r) => `/settings/roles/${r.id}`} hint="Find a role" words={(r) => `${r.name} ${r.about}`} />
        </>
      )}
    </Page>
  );
}

export function RolePage() {
  const { id } = useParams();
  const [query] = useSearchParams();
  const [roles, session] = [useRoles(), useSession()];
  if (roles.error) return <Page title="Role"><Failed error={roles.error} again={() => roles.refetch()} /></Page>;
  if (!roles.data) return <Page title="Role"><Loading /></Page>;
  const from = roles.data.roles.find((r) => r.id === (id ?? query.get("copy")));
  if (id && !from) return <Page title="Role"><Empty title="There is no such role" action={<LinkButton to="/settings/roles">See all roles</LinkButton>} /></Page>;
  const role = id ? from : undefined;
  const key = `${id}-${from?.id}-${from?.version}`;
  if (role && (role.everything || !everywhere(session.data) || !canGive(session.data, role, roles.data.permissions))) return <Fixed role={role} every={roles.data.permissions} session={session.data} />;
  return <Edit key={key} role={role} from={from} every={roles.data.permissions} session={session.data} />;
}

const copy = (role: Role, session?: Session) => everywhere(session) && <LinkButton to={`/settings/roles/new?copy=${role.id}`}>Copy role</LinkButton>;

function Fixed({ role, every, session }: { role: Role; every: string[]; session?: Session }) {
  return (
    <Page title={role.name} about={role.about} actions={copy(role, session)}>
      <p>{role.everything ? "This role can do everything at every club, and Harbor always keeps it." : "You can see this role and not change it, because it can do more than you can or reaches every club."}</p>
      <Matrix plain label={`What ${role.name} can do`} every={every} head={<th scope="col">{role.name}</th>} cells={(p) => [role.everything || role.permissions.includes(p)]} />
    </Page>
  );
}

function Edit({ role, from, every, session }: { role?: Role; from?: Role; every: string[]; session?: Session }) {
  const go = useNavigate();
  const client = useQueryClient();
  const clubs = useClubs();
  const start = { name: role ? role.name : from ? `${from.name} copy` : "", about: from?.about ?? "", permissions: from?.everything ? every : (from?.permissions ?? []) };
  const [form, setForm] = useState(start);
  const [removing, setRemoving] = useState(false);
  const settle = (said: string) => { for (const key of ["roles", "session", "audit"]) client.invalidateQueries({ queryKey: [key] }); toast(said); go("/settings/roles"); };
  const save = useKept(
    (_: void, key) => role
      ? sure(() => api.PUT("/v1/roles/{id}", { params: { path: { id: role.id }, header: { "If-Match": `"${role.version}"` } }, headers: key, body: form }))
      : sure(() => api.POST("/v1/roles", { headers: key, body: form })),
    () => settle(role ? "Role saved." : `${form.name.trim()} is added.`),
  );
  const remove = useKept(
    (_: void, key) => sure(() => api.DELETE("/v1/roles/{id}", { params: { path: { id: role!.id } }, headers: key })),
    () => settle(`${role!.name} is deleted.`),
  );
  const top = useFirstWrong(save.error);
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const diff = (a: string[], b: string[]) => every.filter((p) => a.includes(p) && !b.includes(p)).map((permission) => ({ permission, at: null }));
  const changed = JSON.stringify(form) !== JSON.stringify(start);
  const holders = role && (role.people || role.groups) ? people(role) : undefined;
  const submit = (e: FormEvent) => { e.preventDefault(); if (role && !changed) go("/settings/roles"); else if (!save.isPending) save.mutate(); };
  return (
    <Page title={role ? role.name : "Add a role"} about={role && (holders ? `${holders} ${role.people + role.groups === 1 ? "has" : "have"} this role.` : "Nobody has this role.")} actions={role && copy(role, session)}>
      {role && asks(role) && <Offer role={role} />}
      <form className="narrow" noValidate ref={top} onSubmit={submit}>
        <Field label="Name" value={form.name} error={wrong("name")} maxLength={80} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        <Field label="What it is for" optional value={form.about} error={wrong("about")} onChange={(e) => setForm({ ...form, about: e.target.value })} />
        <Section title="Can do">{wrong("permissions") && <p className="wrong" role="alert">{wrong("permissions")}</p>}<RightsPicker every={every} chosen={form.permissions} session={session} onChange={(permissions) => setForm({ ...form, permissions })} /></Section>
        {holders && <Changes name={`Everyone with ${role!.name}`} gains={diff(form.permissions, start.permissions)} loses={diff(start.permissions, form.permissions)} clubs={clubs.data ?? []} />}
        {save.error && !wrong("name") && !wrong("about") && !wrong("permissions") && <Failed error={save.error} />}
        <div className="actions end"><LinkButton to="/settings/roles">Cancel</LinkButton><Button type="submit" kind="main" busy={save.isPending}>{role ? "Save role" : "Add role"}</Button></div>
      </form>
      {role && <div className="narrow last"><Section title="Delete this role">{holders ? <p>First give {role.people + role.groups === 1 ? "whoever has it" : "everyone who has it"} another role.</p> : <p><Button onClick={() => { remove.reset(); setRemoving(true); }}>Delete role</Button></p>}</Section></div>}
      {removing && (
        <Dialog title={`Delete ${role!.name}?`} onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>Nobody has this role. Deleting it cannot be undone.</p>
            {remove.error && <Failed error={remove.error} />}
            <footer><Button onClick={() => setRemoving(false)}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Delete role</Button></footer>
          </div>
        </Dialog>
      )}
    </Page>
  );
}

const anyStaff = find("staff"), anyClub = find("clubs");

/** What one person can do, and which role is the reason. */
export function Check() {
  const [query, setQuery] = useSearchParams();
  const working = useClub();
  const [person, club] = [query.get("person") ?? "", query.get("club") ?? working.id];
  const [staff, roles, clubs] = [useStaff(person), useRoles(), useClubs()];
  const error = staff.error ?? roles.error ?? clubs.error;
  const set = (name: string, value: string) => setQuery((q) => { q.set(name, value); return q; }, { replace: true });
  const who = person ? staff.data : undefined;
  const body = () => {
    if (error) return <Failed error={error} again={() => { staff.refetch(); roles.refetch(); clubs.refetch(); }} />;
    if (!roles.data || !clubs.data) return <Loading />;
    const all = clubs.data;
    return (
      <>
        <div className="two pickers">
          <PickerField label="Person" empty="Choose a person" find={anyStaff} value={person ? [person] : []} onChange={([id = ""]) => set("person", id)} />
          <PickerField label="Club" empty="Any club" find={anyClub} value={club ? [club] : []} onChange={([id = ""]) => set("club", id)} />
        </div>
        {person && !who ? <Loading /> : who?.state === "off" ? <p>{who.name} is turned off and can do nothing.</p> : who && (
          <Matrix plain label={`What ${who.name} can do`} every={roles.data.permissions} head={<><th scope="col">{who.name}</th><th scope="col">Because of</th></>}
            cells={(p) => {
              const reasons = why(who, roles.data.roles, p, club || undefined);
              return [reasons.length > 0, <>{reasons.map((r) => <span key={`${r.role}-${r.group}`} className="own-line">{r.role}, {r.at ? clubNames(r.at, all) : "all clubs"}{r.group && ", from a directory group"}</span>)}</>];
            }} />
        )}
      </>
    );
  };
  return <Page title="Check a person" about="What someone can do, and which role lets them." actions={who && <LinkButton to={`/settings/staff/${who.id}`}>Change role</LinkButton>}>{body()}</Page>;
}
