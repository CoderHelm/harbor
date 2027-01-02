import { useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { useParams } from "react-router";
import api, { Failure, sure } from "../../api";
import { useGoAfter, useKept } from "../../kept";
import { clock, many, moment } from "../../format";
import { useSession } from "../../session";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, Loading, Page, Problem, Section, TextButton, toast } from "../../ui";
import { Recorded } from "../log";
import { Email } from "./email";
import { Beside, Changes, changes, type Club, complete, type Grant, GrantEditor, type Role, type Staff, useClubs, useOptions, useRoles, useStaff, when } from "./parts";
import { StaffPasskeys } from "./passkeys";
import { shortClubs } from "./rights";

const held = (s: Staff) => [...s.roles, ...s.group_roles.filter((g) => !s.roles.some((r) => r.role_id === g.role_id))];
const roleNames = (s: Staff, roles: Role[]) => held(s).map((g) => roles.find((r) => r.id === g.role_id)?.name).join(", ") || "None";
/** Roles that count only with the company directory, for someone who has not signed in with it yet. */
const waits = (s: Staff, roles: Role[]) => (s.has_directory !== false ? [] : s.roles.flatMap((g) => roles.filter((r) => r.id === g.role_id && r.needs_directory).map((r) => r.name)));
const first = (s: Staff) => s.name.split(" ")[0];

const blank: Staff = { id: "", name: "", email: "", state: "invited", roles: [], group_roles: [], ways: [], has_directory: false, added_at: "", open_sessions: 0, version: 1 };

export function Invite() {
  const go = useGoAfter();
  const client = useQueryClient();
  const [roles, clubs, options, session] = [useRoles(), useClubs(), useOptions(), useSession()];
  const [form, setForm] = useState({ name: "", email: "", way: "" });
  const [grants, setGrants] = useState<Grant[]>([]);
  const [checked, setChecked] = useState(false);
  const ways = [...(options.data?.ways ?? []), ...(options.data?.links ? [{ id: "link", name: "A one time link", kind: "link" }] : [])];
  const way = form.way || ways[0]?.id || "";
  const send = useKept(
    (_: void, key) => sure(() => api.POST("/v1/staff", { headers: key, body: { ...form, way, roles: grants } })),
    (made) => { for (const key of ["staff", "list"]) client.invalidateQueries({ queryKey: [key] }); toast(`${made.name} is invited.`); go(`/settings/staff/${made.id}`); },
  );
  const wrong = (field: string) => (send.error instanceof Failure && send.error.field === field ? send.error.message : undefined);
  const error = roles.error ?? clubs.error ?? options.error;
  if (error) return <Page title="Invite someone"><Failed error={error} again={() => { roles.refetch(); clubs.refetch(); options.refetch(); }} /></Page>;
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
  const { id = "" } = useParams();
  const [staff, roles, clubs] = [useStaff(id), useRoles(), useClubs()];
  const who = staff.data;
  if (staff.error instanceof Failure && [400, 404].includes(staff.error.status)) return <Page title="Staff"><Empty title="Nobody here has this address" action={<LinkButton to="/settings/staff">See all staff</LinkButton>} /></Page>;
  const error = staff.error ?? roles.error ?? clubs.error;
  if (error) return <Page title="Staff"><Failed error={error} again={() => { staff.refetch(); roles.refetch(); clubs.refetch(); }} /></Page>;
  if (!who || !roles.data || !clubs.data) return <Page title="Staff"><Loading /></Page>;
  return <One key={`${who.id}-${who.version}`} who={who} roles={roles.data.roles} every={roles.data.permissions} clubs={clubs.data} />;
}

const states: Record<string, string> = { active: "Active", invited: "Invited, and has not signed in yet", waiting: "Has no role, so sees nothing", off: "Turned off, and cannot sign in" };

/** What became of the email with the first password, for as long as they have not signed in. */
function Invitation({ it, problem, again, error }: { it: NonNullable<Staff["invitation"]>; problem?: string | null; again: ReactNode; error: Error | null }) {
  const [sent, until] = [it.sent_at && moment(it.sent_at), it.works_until && moment(it.works_until)];
  return (
    <Section title="Invitation">
      <div className="stack">
        <div role="status">
          {it.state === "sending" ? <p>On its way</p>
            : it.state === "not_sent" ? <><p><Problem>{problem}{it.again_after && (new Date(it.again_after) > new Date() ? ` Send it again after ${new Date(it.again_after).toDateString() === new Date().toDateString() ? clock(it.again_after) : moment(it.again_after)}.` : " You can send it again now.")}</Problem></p>{sent && <p className="quiet">The one before went out on {sent}.</p>}</>
            : it.state === "ended" ? <p><Problem>The invitation ran out on {until}.</Problem></p>
            : sent ? <p>Sent on {sent}. It works until {until}.</p>
            : <p>Sent. Harbor did not keep the day.</p>}
        </div>
        {error && <Failed error={error} />}
        {it.state !== "sending" && again && <div className="actions">{again}</div>}
      </div>
    </Section>
  );
}

function One({ who, roles, every, clubs }: { who: Staff; roles: Role[]; every: string[]; clubs: Club[] }) {
  const client = useQueryClient();
  const [session, options] = [useSession(), useOptions()];
  const [grants, setGrants] = useState<Grant[]>(who.roles);
  const [checked, setChecked] = useState(false);
  const [asking, setAsking] = useState<"off" | "step">();
  const settle = () => { for (const key of ["staff", "list", "roles", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  const path = { path: { id: who.id } };
  const change = useKept(
    (body: { roles?: Grant[]; off?: boolean }, key) => sure(() => api.PATCH("/v1/staff/{id}", { params: { ...path, header: { "If-Match": `"${who.version}"` } }, headers: key, body })),
    (_, body) => { setAsking(undefined); settle(); toast(body.off === undefined ? "Role saved." : body.off ? `Access is off for ${who.name}.` : `Access is back on for ${who.name}.`); },
  );
  const out = useKept((_: void, key) => sure(() => api.DELETE("/v1/staff/{id}/sessions", { params: path, headers: key })), () => { settle(); toast(`${who.name} is signed out everywhere.`); });
  const step = useKept((_: void, key) => sure(() => api.POST("/v1/staff/{id}/second-step", { params: path, headers: key })), () => { setAsking(undefined); settle(); toast("Two step is reset."); });
  const again = useKept((_: void, key) => sure(() => api.POST("/v1/staff/{id}/invitation", { params: path, headers: key })), settle);
  const me = session.data?.id === who.id;
  const changed = JSON.stringify(grants) !== JSON.stringify(who.roles);
  const off = who.state === "off";
  const password = who.ways.some((w) => !w.provider_id);
  const administrator = roles.find((r) => r.everything);
  const emergency = Boolean(session.data?.emergency);
  const waiting = waits(who, roles);
  const only = administrator?.people === 1 && who.roles.some((g) => g.role_id === administrator.id);
  const save = () => { setChecked(true); if (complete(grants)) change.mutate({ roles: grants }); };
  return (
    <Page title={who.name} about={<Email at={who.email} />} actions={<LinkButton to={`/settings/roles/check?person=${who.id}`}>Check what {first(who)} can do</LinkButton>}>
      <div className="narrow">
        {who.invitation && <Invitation it={who.invitation} problem={who.problem} again={!emergency && options.data?.ways.some((w) => w.kind === "password") && <Button busy={again.isPending} onClick={() => again.mutate()}>Send again</Button>} error={again.error} />}
        {who.problem && !who.invitation && <p role="status"><Problem>{who.problem}</Problem></p>}
        <Section title="Role">
          {waiting.length > 0 && <p><Problem>{waiting.join(" and ")} {waiting.length > 1 ? "count" : "counts"} only with the company directory, and {first(who)} has not signed in with it.</Problem></p>}
          {emergency ? <p>{roleNames(who, roles)}</p> : only ? <p>{administrator.name}, all clubs. Harbor always keeps one, and {who.name} is the only one. Give someone else the role before you change this.</p> : (
            <div className="stack">
              {!grants.length && <p className="quiet">No role yet.</p>}
              <GrantEditor grants={grants} onChange={(g) => { setGrants(g); change.reset(); }} roles={roles} clubs={clubs} session={session.data} every={every} checked={checked} />
              {changed && <Changes name={who.name} {...changes(who, { ...who, roles: grants }, roles, every, clubs)} clubs={clubs} />}
              {change.error && !asking && <Failed error={change.error} />}
              {changed && <div className="actions end"><Button onClick={() => { setGrants(who.roles); setChecked(false); }}>Undo changes</Button><Button kind="main" busy={change.isPending} onClick={save}>Save role</Button></div>}
            </div>
          )}
          {who.group_roles.length > 0 && <p className="quiet">From a directory group: {who.group_roles.map((g) => `${roles.find((r) => r.id === g.role_id)?.name}, ${shortClubs(g.clubs, clubs)}`).join("; ")}. Change it in the directory or under Sign-in.</p>}
        </Section>
        {!emergency && <StaffPasskeys id={who.id} name={who.name} me={me} />}
        <Section title="Access">
          <Facts rows={[
            ["State", states[who.state] ?? who.state],
            ["Signs in with", <Beside key="with" action={password && !off && !me && !emergency && <TextButton onClick={() => { step.reset(); setAsking("step"); }}>Reset two step</TextButton>}>{who.ways.length ? who.ways.map((w) => <span key={`${w.provider_id}-${w.email}`} className="own-line">{w.provider_id ? w.name : "Password and authenticator app"}<small>{w.email && <Email at={w.email} />}</small></span>) : options.data?.links ? "One time link" : "Nothing yet"}</Beside>],
            ["Last seen", when(who.last_seen_at)],
            ["Signed in now", <Beside key="now" action={who.open_sessions > 0 && <TextButton disabled={out.isPending} onClick={() => out.mutate()}>Sign out everywhere</TextButton>}>{who.open_sessions ? `On ${many(who.open_sessions, "device")}` : "Nowhere"}</Beside>],
          ]} />
          {out.error && <Failed error={out.error} />}
          {me ? <p className="quiet">This is you. Another administrator can turn your access off.</p> : !only && !(emergency && (off || who.roles.some((g) => g.role_id === administrator?.id))) && <p><Button busy={off && change.isPending} onClick={() => { change.reset(); if (off) change.mutate({ off: false }); else setAsking("off"); }}>{off ? "Turn access back on" : "Turn off access"}</Button></p>}
        </Section>
        <Recorded id={who.id} />
      </div>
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
