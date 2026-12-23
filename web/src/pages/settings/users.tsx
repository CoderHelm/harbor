import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { Failure, once, sure } from "../../api";
import { useClub } from "../../club";
import { many, moment } from "../../format";
import { may, useSession } from "../../session";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, Section, TextButton, toast, Views } from "../../ui";
import { History, useClock } from "../history";
import { Email } from "./email";
import { Beside, Changes, changes, type Club, complete, type Grant, GrantEditor, type Role, type Staff, useClubs, useOptions, useRoles, useStaff, when } from "./parts";
import { shortClubs } from "./rights";

const views = [["active", "Active"], ["waiting", "No role yet"], ["invited", "Invited"], ["off", "Turned off"]] as const;
const held = (s: Staff) => [...s.roles, ...s.group_roles.filter((g) => !s.roles.some((r) => r.role_id === g.role_id))];
const roleNames = (s: Staff, roles: Role[]) => held(s).map((g) => roles.find((r) => r.id === g.role_id)?.name).join(", ") || "None";
const signsInWith = (s: Staff) => [...new Set(s.ways.map((w) => (w.provider_id ? w.name : "Password and app")))].join(", ");
const first = (s: Staff) => s.name.split(" ")[0];

export function Users() {
  const [query] = useSearchParams();
  const { club } = useClub();
  const [staff, roles, clubs, options] = [useStaff(), useRoles(), useClubs(), useOptions()];
  const here = staff.data?.filter((s) => !club || !held(s).length || held(s).some((g) => !g.clubs || g.clubs.includes(club.id)));
  const count = (state: string) => here?.filter((s) => s.state === state).length ?? 0;
  const show = query.get("show") ?? "active";
  const rows = here?.filter((s) => s.state === show) ?? [];
  const error = staff.error ?? roles.error ?? clubs.error;
  const at = (s: Staff) => (held(s).some((g) => !g.clubs) ? null : [...new Set(held(s).flatMap((g) => g.clubs ?? []))]);
  return (
    <Page title="Users" about={here && `${many(here.length - count("off"), "person", "people")} can sign in to Harbor${club ? ` at ${club.name}` : ""}.`} actions={<LinkButton to="/settings/staff/invite" kind="main">Invite someone</LinkButton>}>
      {error ? <Failed error={error} again={() => { staff.refetch(); roles.refetch(); clubs.refetch(); }} /> : !here || !roles.data || !clubs.data ? <Loading rows={8} /> : (
        <>
          <Views label="Users by state" items={views.filter(([state]) => state === "active" || state === show || count(state)).map(([state, name]) => ({ to: state === "active" ? "?" : `?show=${state}`, name, count: count(state), on: state === show }))} />
          {!rows.length ? <Empty title="Nobody here" /> : (
            <div className="tidy people"><List
              label="Users" rows={rows} id={(s) => s.id} to={(s) => `/settings/staff/${s.id}`} name={(s) => s.name} sub={(s) => <><Email at={s.email} />{s.problem && <span className="problem own-line">{s.problem}</span>}</>}
              columns={[
                { name: "Role", phone: true, cell: (s) => roleNames(s, roles.data.roles) },
                { name: "Clubs", cell: (s) => held(s).length > 0 && shortClubs(at(s), clubs.data) },
                { name: "Signs in with", cell: (s) => (s.state === "invited" ? <span className="quiet">Invited {when(s.added_at)}</span> : signsInWith(s) || <span className="quiet">{options.data?.links ? "One time link" : "Nothing yet"}</span>) },
                { name: "Last seen", cell: (s) => <time dateTime={s.last_seen_at ?? undefined} title={s.last_seen_at ? moment(s.last_seen_at) : undefined}>{when(s.last_seen_at)}</time> },
                { name: "Edit", quiet: true, right: true, cell: () => <span className="link">Edit</span> },
              ]}
            /></div>
          )}
        </>
      )}
    </Page>
  );
}

const blank: Staff = { id: "", name: "", email: "", state: "invited", roles: [], group_roles: [], ways: [], added_at: "", open_sessions: 0, version: 1 };

export function Invite() {
  const go = useNavigate();
  const client = useQueryClient();
  const [roles, clubs, options, session] = [useRoles(), useClubs(), useOptions(), useSession()];
  const [form, setForm] = useState({ name: "", email: "", way: "" });
  const [grants, setGrants] = useState<Grant[]>([]);
  const [checked, setChecked] = useState(false);
  const ways = [...(options.data?.ways ?? []), ...(options.data?.links ? [{ id: "link", name: "A one time link", kind: "link" }] : [])];
  const way = form.way || ways[0]?.id || "";
  const [key] = useState(once);
  const send = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/staff", { headers: key, body: { ...form, way, roles: grants } })),
    onSuccess: (made) => { client.invalidateQueries({ queryKey: ["staff"] }); toast(`${made.name} is invited.`); go(`/settings/staff/${made.id}`); },
    onError: () => Object.assign(key, once()),
  });
  const wrong = (field: string) => (send.error instanceof Failure && send.error.field === field ? send.error.message : undefined);
  const error = roles.error ?? clubs.error ?? options.error;
  if (error) return <Page title="Invite someone"><Failed error={error} /></Page>;
  if (!roles.data || !clubs.data || !options.data) return <Page title="Invite someone"><Loading /></Page>;
  const effect = changes(blank, { ...blank, roles: grants }, roles.data.roles, roles.data.permissions, clubs.data);
  const submit = (e: FormEvent) => { e.preventDefault(); setChecked(true); if (complete(grants) && !send.isPending) send.mutate(); };
  return (
    <Page title="Invite someone">
      <form className="narrow" onSubmit={submit} noValidate>
        <Field label="Name" autoComplete="off" value={form.name} error={wrong("name")} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        <Field label="Work email" type="email" autoComplete="off" value={form.email} error={wrong("email")} onChange={(e) => setForm({ ...form, email: e.target.value })} />
        <Choose label="Signs in with" value={way} error={wrong("way")} hint={ways.find((w) => w.id === way)?.kind === "password" ? "Harbor sends a first password by email and asks for an authenticator app." : undefined} onChange={(e) => setForm({ ...form, way: e.target.value })}>
          {ways.map((w) => <option key={w.id} value={w.id}>{w.name}</option>)}
        </Choose>
        <Section title="Role">
          <GrantEditor grants={grants} onChange={setGrants} roles={roles.data.roles} clubs={clubs.data} session={session.data} every={roles.data.permissions} checked={checked} />
          {!grants.length && <p className="quiet">Without a role this person can sign in and see nothing.</p>}
        </Section>
        <Changes name={form.name.trim() || "This person"} {...effect} clubs={clubs.data} />
        {send.error && !["name", "email", "way"].some(wrong) && <Failed error={send.error} />}
        <div className="actions end"><LinkButton to="/settings/staff">Cancel</LinkButton><Button type="submit" kind="main" busy={send.isPending}>Send the invitation</Button></div>
      </form>
    </Page>
  );
}

export function User() {
  const { id } = useParams();
  const [staff, roles, clubs] = [useStaff(), useRoles(), useClubs()];
  const who = staff.data?.find((s) => s.id === id);
  const error = staff.error ?? roles.error ?? clubs.error;
  if (error) return <Page title="User"><Failed error={error} /></Page>;
  if (!staff.data || !roles.data || !clubs.data) return <Page title="User"><Loading /></Page>;
  if (!who) return <Page title="User"><Empty title="Nobody here has this address" action={<LinkButton to="/settings/staff">See all users</LinkButton>} /></Page>;
  return <One key={`${who.id}-${who.version}`} who={who} roles={roles.data.roles} every={roles.data.permissions} clubs={clubs.data} />;
}

const states: Record<string, string> = { active: "Active", invited: "Invited, and has not signed in yet", waiting: "Has no role, so sees nothing", off: "Turned off, and cannot sign in" };

function One({ who, roles, every, clubs }: { who: Staff; roles: Role[]; every: string[]; clubs: Club[] }) {
  const clock = useClock();
  const client = useQueryClient();
  const [session, options] = [useSession(), useOptions()];
  const had: Grant[] = who.roles.map(({ role_id, clubs }) => ({ role_id, clubs }));
  const [grants, setGrants] = useState(had);
  const [checked, setChecked] = useState(false);
  const [asking, setAsking] = useState<"off" | "step">();
  const settle = () => { for (const key of ["staff", "roles", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const path = { path: { id: who.id } };
  const change = useMutation({
    mutationFn: (body: { roles?: Grant[]; off?: boolean }) => { const key = once(); return sure(() => api.PATCH("/v1/staff/{id}", { params: { ...path, header: { "If-Match": `"${who.version}"` } }, headers: key, body })); },
    onSuccess: (_, body) => { setAsking(undefined); settle(); toast(body.off === undefined ? "Role saved." : body.off ? `Access is off for ${who.name}.` : `Access is back on for ${who.name}.`); },
  });
  const out = useMutation({ mutationFn: () => { const key = once(); return sure(() => api.DELETE("/v1/staff/{id}/sessions", { params: path, headers: key })); }, onSuccess: () => { settle(); toast(`${who.name} is signed out everywhere.`); } });
  const step = useMutation({ mutationFn: () => { const key = once(); return sure(() => api.POST("/v1/staff/{id}/second-step", { params: path, headers: key })); }, onSuccess: () => { setAsking(undefined); settle(); toast("Two step is reset."); } });
  const me = session.data?.id === who.id, reads = may(session.data, ["audit.read"]);
  const changed = JSON.stringify(grants) !== JSON.stringify(had);
  const off = who.state === "off";
  const password = who.ways.some((w) => !w.provider_id);
  const administrator = roles.find((r) => r.everything);
  const only = administrator?.people === 1 && who.roles.some((g) => g.role_id === administrator.id);
  const save = () => { setChecked(true); if (complete(grants)) change.mutate({ roles: grants }); };
  return (
    <Page title={who.name} about={<Email at={who.email} />} actions={<LinkButton to={`/settings/roles/check?person=${who.id}`}>Check what {first(who)} can do</LinkButton>}>
      <div className="narrow">
        {who.problem && <p role="status"><Problem>{who.problem}</Problem></p>}
        <Section title="Role">
          {only ? <p>{administrator.name}, all clubs. Harbor always keeps one, and {who.name} is the only one. Give someone else the role before you change this.</p> : (
            <div className="stack">
              {!grants.length && <p className="quiet">No role yet.</p>}
              <GrantEditor grants={grants} onChange={(g) => { setGrants(g); change.reset(); }} roles={roles} clubs={clubs} session={session.data} every={every} checked={checked} />
              {changed && <Changes name={who.name} {...changes(who, { ...who, roles: grants }, roles, every, clubs)} clubs={clubs} />}
              {change.error && !asking && <Failed error={change.error} />}
              {changed && <div className="actions end"><Button onClick={() => { setGrants(had); setChecked(false); }}>Undo changes</Button><Button kind="main" busy={change.isPending} onClick={save}>Save role</Button></div>}
            </div>
          )}
          {who.roles.some((g) => g.given_by) && <p className="quiet">{who.roles.filter((g) => g.given_by).map((g) => <span key={g.role_id} className="own-line">{roles.find((r) => r.id === g.role_id)?.name} at {shortClubs(g.clubs, clubs)}, given by {g.given_by}{g.given_at && `, ${moment(g.given_at, clock)}`}</span>)}</p>}
          {who.group_roles.length > 0 && <p className="quiet">From a directory group: {who.group_roles.map((g) => `${roles.find((r) => r.id === g.role_id)?.name}, ${shortClubs(g.clubs, clubs)}`).join("; ")}. Change it in the directory or under Sign-in.</p>}
        </Section>
        <Section title="Access">
          <Facts rows={[
            ["State", states[who.state] ?? who.state],
            ["Signs in with", <Beside key="with" action={password && !off && !me && <TextButton onClick={() => { step.reset(); setAsking("step"); }}>Reset two step</TextButton>}>{who.ways.length ? who.ways.map((w) => <span key={`${w.provider_id}-${w.email}`} className="own-line">{w.provider_id ? w.name : "Password and authenticator app"}<small>{w.email && <Email at={w.email} />}</small></span>) : options.data?.links ? "One time link" : "Nothing yet"}</Beside>],
            ["Last seen", when(who.last_seen_at)],
            ["Signed in now", <Beside key="now" action={who.open_sessions > 0 && <TextButton disabled={out.isPending} onClick={() => out.mutate()}>Sign out everywhere</TextButton>}>{who.open_sessions ? `On ${many(who.open_sessions, "device")}` : "Nowhere"}</Beside>],
          ]} />
          {out.error && <Failed error={out.error} />}
          {me ? <p className="quiet">This is you. Another administrator can turn your access off.</p> : !only && <p><Button busy={off && change.isPending} onClick={() => { change.reset(); if (off) change.mutate({ off: false }); else setAsking("off"); }}>{off ? "Turn access back on" : "Turn off access"}</Button></p>}
        </Section>
      </div>
      {reads && <Section title="Changes to this access"><History find={{ subject_type: "staff_user", subject_id: who.id }} here={who.id} /></Section>}
      {reads && <Section title={`What ${who.name} did`} aside={<Link to={`/activity?by=${who.id}`}>Search in it</Link>}><History find={{ by: who.id, limit: 10 }} empty="Nothing yet." /></Section>}
      {asking === "off" && (
        <Dialog title={`Turn off access for ${who.name}?`} onClose={() => setAsking(undefined)}>
          <div className="stack">
            <p>{who.name} is signed out everywhere at once and cannot sign in again. The role and the history stay, and you can turn access back on.</p>
            {change.error && <Failed error={change.error} />}
            <footer><Button onClick={() => setAsking(undefined)}>Cancel</Button><Button kind="main" busy={change.isPending} onClick={() => change.mutate({ off: true })}>Turn off access</Button></footer>
          </div>
        </Dialog>
      )}
      {asking === "step" && (
        <Dialog title={`Reset two step for ${who.name}?`} onClose={() => setAsking(undefined)}>
          <div className="stack">
            <p>Do this when a phone is lost, and only when you are sure who is asking. {who.name} is signed out everywhere, and the next sign in with the password sets up a new authenticator app.</p>
            {step.error && <Failed error={step.error} />}
            <footer><Button onClick={() => setAsking(undefined)}>Cancel</Button><Button kind="main" busy={step.isPending} onClick={() => step.mutate()}>Reset two step</Button></footer>
          </div>
        </Dialog>
      )}
    </Page>
  );
}
