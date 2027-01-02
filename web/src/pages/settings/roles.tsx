import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { Failure, sure } from "../../api";
import { useKept } from "../../kept";
import { useClub } from "../../club";
import { count, many } from "../../format";
import { among, find } from "../../lists";
import { type Session, useSession } from "../../session";
import { Button, type Col, Dialog, Empty, Failed, Field, LinkButton, Loading, Page, PickerField, recent, Rows, Tick, toast, useFirstWrong, useLine } from "../../ui";
import { Recorded } from "../log";
import { canGive, Changes, type Role, RightsTable, useClubs, useRoles, useStaff, Yes } from "./parts";
import { clubNames, grouped, readsOf, right, type SeenWith, why, withReads } from "./rights";
import { DirectoryTick, NeedsDirectory, saveDirectory, touched } from "./rule";

const people = (r: Role) => `${many(r.people, "person", "people")}${r.groups ? ` and ${many(r.groups, "group")}` : ""}`;
const everywhere = (s?: Session) => s?.permissions["staff.manage"] === null && !s.emergency;
/** The emergency administrator can only take the need for the directory away. */
const setsDirectory = (s: Session | undefined, r: Role, every: string[]) => (s?.emergency ? r.needs_directory : everywhere(s) && canGive(s, r, every));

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
function Offer({ role, answered }: { role: Role; answered?: () => void }) {
  const client = useQueryClient();
  const { offered: more, offered_away: less } = role;
  const answer = useKept(
    (permissions: string[], key) => sure(() => api.PUT("/v1/roles/{id}", { params: { path: { id: role.id }, header: { "If-Match": `"${role.version}"` } }, headers: key, body: { name: role.name, about: role.about, permissions } })),
    async (now, permissions) => { for (const kind of ["session", "audit"]) client.invalidateQueries({ queryKey: [kind] }); await client.invalidateQueries({ queryKey: ["roles"] }); answered?.(); toast(permissions === role.permissions && !((now.permissions ?? []).length > permissions.length) ? `${role.name} stays as it is.` : less.length ? `${role.name} can no longer: ${less.map((p) => right(p)).join(", ")}.` : "Role saved."); },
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
  { key: "directory", name: "Signs in with", width: 150, held: (r) => r.needs_directory, cell: (r) => (r.needs_directory ? "Directory only" : r.needs_directory === false && <span className="quiet">Any way</span>) },
  { key: "people", name: "People", width: 110, right: true, sort: "people", cell: (r) => (r.people ? count(r.people) : <span className="quiet">Nobody</span>), phone: "right" },
  { key: "groups", name: "Directory groups", width: 150, right: true, sort: "groups", held: (r) => r.groups, cell: (r) => (r.groups ? count(r.groups) : null) },
];
const by = { name: (r: Role) => r.name, people: (r: Role) => r.people, groups: (r: Role) => r.groups };

/** Two to four roles side by side, first with what one can do and another cannot. */
export function Compare() {
  const [query, setQuery] = useSearchParams(), roles = useRoles(), [whole, setWhole] = useState(false);
  const all = roles.data?.roles ?? [], find = useMemo(() => among("roles", (roles.data?.roles ?? []).map((r) => ({ id: r.id, name: r.name }))), [roles.data]);
  // Until somebody chooses, the first three stand there, so that one sees what the page is for.
  const asked = query.get("roles"), chosen = asked === null ? all.slice(0, 3) : asked.split(",").flatMap((id) => all.find((r) => r.id === id) ?? []);
  const has = (r: Role, p: string) => r.everything || r.permissions.includes(p);
  const every = (roles.data?.permissions ?? []).filter((p) => whole || new Set(chosen.map((r) => has(r, p))).size > 1);
  return (
    <Page title="Compare roles">
      {roles.error ? <Failed error={roles.error} again={() => roles.refetch()} /> : !roles.data ? <Loading rows={12} /> : (
        <>
          <div className="narrow over-table">
            <PickerField label="Roles" hint="Two to four." many find={find} value={chosen.map((r) => r.id)} onChange={(ids) => setQuery({ roles: ids.slice(-4).join(",") }, { replace: true })} />
            {chosen.length > 1 && <Tick label="Also show what they have in common" checked={whole} onChange={(e) => setWhole(e.target.checked)} />}
          </div>
          {chosen.length > 1 && (every.length ? <Matrix plain label="Roles side by side" every={every} cells={(p) => chosen.map((r) => has(r, p))} head={chosen.map((r) => <th key={r.id} scope="col"><Link to={`/settings/roles/${r.id}`}>{r.name}</Link><small>{people(r)}{r.needs_directory && ", directory only"}</small></th>)} /> : <p>These roles can do the same.</p>)}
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
  const [round, setRound] = useState(0);
  const [roles, session] = [useRoles(), useSession()];
  if (roles.error) return <Page title="Role"><Failed error={roles.error} again={() => roles.refetch()} /></Page>;
  if (!roles.data) return <Page title="Role"><Loading /></Page>;
  const from = roles.data.roles.find((r) => r.id === (id ?? query.get("copy")));
  if (id && !from) return <Page title="Role"><Empty title="There is no such role" action={<LinkButton to="/settings/roles">See all roles</LinkButton>} /></Page>;
  const role = id ? from : undefined;
  // Not the version: what is typed must outlast a save of which only one half went through.
  const key = `${id}-${from?.id}-${round}`;
  if (role && (role.everything || !everywhere(session.data) || !canGive(session.data, role, roles.data.permissions))) return <Fixed role={role} every={roles.data.permissions} seen={roles.data.seen_with ?? []} session={session.data} />;
  return <Edit key={key} role={role} from={from} every={roles.data.permissions} seen={roles.data.seen_with ?? []} session={session.data} answered={() => setRound(round + 1)} />;
}

const copy = (role: Role, session?: Session) => everywhere(session) && <LinkButton to={`/settings/roles/new?copy=${role.id}`}>Copy role</LinkButton>;

/** A role from before can change things and not see them. Nothing is added to it until somebody saves it. */
function Unseen({ role, seen, saves }: { role: Role; seen: SeenWith[]; saves?: boolean }) {
  const lacks = [...new Set(role.permissions.flatMap((p) => readsOf(p, seen)))].filter((r) => !role.everything && !role.permissions.includes(r));
  if (!lacks.length) return null;
  return (
    <div className="section" role="note">
      <p>This role can change things it cannot see, so some pages and previews are refused.</p>
      <ul>{lacks.map((r) => <li key={r}><strong>{right(r)}</strong> is missing. It is needed for: {role.permissions.filter((p) => readsOf(p, seen).includes(r)).map(right).join("; ")}.</li>)}</ul>
      <p className="quiet">{saves ? "It is ticked below. Save the role to add it." : "It is added when somebody who can change this role saves it."}</p>
    </div>
  );
}

function Fixed({ role, every, seen, session }: { role: Role; every: string[]; seen: SeenWith[]; session?: Session }) {
  return (
    <Page title={role.name} about={role.about} actions={copy(role, session)}>
      <p>{role.everything ? "This role can do everything at every club, and Harbor always keeps it." : "You can see this role and not change it, because it can do more than you can or reaches every club."}</p>
      <Unseen role={role} seen={seen} />
      <div className="narrow over-table"><NeedsDirectory key={role.version} role={role} may={setsDirectory(session, role, every)} /></div>
      <RightsTable every={every} chosen={role.everything ? every : role.permissions} />
      <Recorded id={role.id} />
    </Page>
  );
}

function Edit({ role, from, every, seen, session, answered }: { role?: Role; from?: Role; every: string[]; seen: SeenWith[]; session?: Session; answered: () => void }) {
  const go = useNavigate();
  const client = useQueryClient();
  const clubs = useClubs();
  const had = role?.permissions ?? [];
  const start = { name: role ? role.name : from ? `${from.name} copy` : "", about: from?.about ?? "", permissions: from?.everything ? every : withReads(from?.permissions ?? [], seen) };
  const [form, setForm] = useState(start);
  const [needs, setNeeds] = useState(from?.needs_directory ?? false);
  // What the server has. The rights and the directory are two changes, and the second is sent to what the first one made.
  const [kept, setKept] = useState({ id: role?.id, version: role?.version ?? 0, form: role ? { ...start, permissions: had } : undefined, needs: role?.needs_directory ?? false });
  const [removing, setRemoving] = useState(false);
  const [half, setHalf] = useState<string>();
  const settle = (said: string) => { for (const key of touched) client.invalidateQueries({ queryKey: [key] }); toast(said); go("/settings/roles"); };
  const differs = (now: typeof kept) => JSON.stringify(form) !== JSON.stringify(now.form);
  const terms = useKept((now: typeof kept, key) => now.id
    ? sure(() => api.PUT("/v1/roles/{id}", { params: { path: { id: now.id! }, header: { "If-Match": `"${now.version}"` } }, headers: key, body: form }))
    : sure(() => api.POST("/v1/roles", { headers: key, body: form })));
  const directory = useKept((now: typeof kept, key) => saveDirectory(now.id!, now.version, needs, key));
  const save = useMutation({
    mutationFn: async () => {
      setHalf(undefined);
      let now = kept;
      const did = (made: Role, more: Partial<typeof kept>) => { now = { ...now, id: made.id, version: made.version, ...more }; setKept(now); };
      const steps = [
        { due: () => differs(now), run: async () => did(await terms.mutateAsync(now), { form }), missing: "The directory setting is saved. The name and what the role can do are not." },
        { due: () => needs !== now.needs, run: async () => did(await directory.mutateAsync(now), { needs }), missing: "The name and what the role can do are saved. The directory setting is not." },
      ];
      // A role that will need the directory needs it before it can do more.
      if (needs && now.id) steps.reverse();
      let done = 0;
      for (const step of steps) {
        if (!step.due()) continue;
        try { await step.run(); } catch (e) { if (done) { setHalf(step.missing); for (const key of touched) client.invalidateQueries({ queryKey: [key] }); } throw e; }
        done++;
      }
    },
    onSuccess: () => settle(role ? "Role saved." : `${form.name.trim()} is added.`),
  });
  const remove = useKept(
    (_: void, key) => sure(() => api.DELETE("/v1/roles/{id}", { params: { path: { id: role!.id } }, headers: key })),
    () => settle(`${role!.name} is deleted.`),
  );
  const top = useFirstWrong(save.error);
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const diff = (a: string[], b: string[]) => every.filter((p) => a.includes(p) && !b.includes(p)).map((permission) => ({ permission, at: null }));
  const changed = differs(kept) || needs !== kept.needs;
  const holders = role && (role.people || role.groups) ? people(role) : undefined;
  const submit = (e: FormEvent) => { e.preventDefault(); if (kept.id && !changed) go("/settings/roles"); else if (!save.isPending) save.mutate(); };
  return (
    <Page title={role ? role.name : "Add a role"} about={role && (holders ? `${holders} ${role.people + role.groups === 1 ? "has" : "have"} this role.` : "Nobody has this role.")} actions={role && <><Button kind="plain" onClick={() => { remove.reset(); setRemoving(true); }}>Delete role</Button>{copy(role, session)}</>}>
      {role && <Unseen role={role} seen={seen} saves />}
      {role && asks(role) && <Offer role={role} answered={answered} />}
      <form className="one-role" noValidate ref={top} onSubmit={submit}>
        <div className="two">
          <Field label="Name" value={form.name} error={wrong("name")} maxLength={80} onChange={(e) => setForm({ ...form, name: e.target.value })} />
          <Field label="What it is for" optional value={form.about} error={wrong("about")} onChange={(e) => setForm({ ...form, about: e.target.value })} />
        </div>
        {(role ? setsDirectory(session, role, every) : everywhere(session)) && <DirectoryTick role={role} on={needs} onChange={setNeeds} />}
        <div>
          <RightsTable every={every} chosen={form.permissions} seenWith={seen} session={session} error={wrong("permissions")} onChange={(permissions) => setForm({ ...form, permissions })} />
        </div>
        {holders && <Changes name={`Everyone with ${role!.name}`} gains={diff(form.permissions, had)} loses={diff(had, form.permissions)} clubs={clubs.data ?? []} />}
        {half && <p className="problem">{half}</p>}
        {save.error && !wrong("name") && !wrong("about") && !wrong("permissions") && <Failed error={save.error} />}
        <div className="actions end"><LinkButton to="/settings/roles">Cancel</LinkButton><Button type="submit" kind="main" busy={save.isPending}>{kept.id ? "Save role" : "Add role"}</Button></div>
      </form>
      {role && <Recorded id={role.id} />}
      {removing && (
        <Dialog title={`Delete ${role!.name}?`} onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>{holders ? `${holders} ${role!.people + role!.groups === 1 ? "has" : "have"} this role. Give them another one first.` : "Nobody has this role. Deleting it cannot be undone."}</p>
            {remove.error && <Failed error={remove.error} />}
            <footer>{holders ? <Button onClick={() => setRemoving(false)}>Close</Button> : <><Button onClick={() => setRemoving(false)}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Delete role</Button></>}</footer>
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
  const who = person ? staff.data : undefined, last = recent("staff");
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
        {!person && last.length > 0 && <div className="narrow"><h2>Chosen last</h2><ul className="plain-rows">{last.map((f) => <li key={f.id}><button type="button" className="link" onClick={() => set("person", f.id)}>{f.name}</button><span>{f.detail}</span></li>)}</ul></div>}
        {person && !who ? <Loading /> : who?.state === "off" ? <p>{who.name} is turned off and can do nothing.</p> : who && (
          <Matrix plain label={`What ${who.name} can do`} every={roles.data.permissions} head={<><th scope="col">Allowed</th><th scope="col">Because of</th></>}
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
