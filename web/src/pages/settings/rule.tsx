import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { many, moment } from "../../format";
import { useKept } from "../../kept";
import type { Session } from "../../session";
import { Button, Choose, Dialog, Failed, LinkButton, List, Logo, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { signOut } from "../sign-in";
import { openTrip, useArrival } from "./door";
import { Email } from "./email";
import { type Role, useOptions } from "./parts";

type Rule = Schemas["SignInRule"];
type Directory = { id: string; name: string };
const useRule = () => useQuery({
  queryKey: ["sign-in-rule"], refetchOnMount: "always",
  queryFn: async (): Promise<Rule & { etag: string }> => { const r = await api.GET("/v1/sign-in/rule"); return { ...(await ask(Promise.resolve(r))), etag: r.response.headers.get("etag") ?? "" }; },
});
const touched = ["sign-in-rule", "sign-in", "staff", "roles", "audit", "session"];

/** Whether staff need the company directory, and who can still come in when it does not work. */
export function WhoCanSignIn({ session, directories }: { session: Session; directories: Directory[] }) {
  const client = useQueryClient();
  const rule = useRule();
  const [form, setForm] = useState<{ only: boolean; emergency: string }>();
  const [seeing, setSeeing] = useState(false);
  const save = useKept(
    (body: { directory_only: boolean; emergency_id: string | null }, key) => sure(() => api.PUT("/v1/sign-in/rule", { params: { header: { "If-Match": rule.data!.etag } }, headers: key, body })),
    async () => { await client.invalidateQueries({ queryKey: ["sign-in-rule"] }); for (const kind of touched) client.invalidateQueries({ queryKey: [kind] }); setForm(undefined); toast("Changes saved."); },
  );
  if (rule.error) return <Section title="Who can sign in"><Failed error={rule.error} again={() => rule.refetch()} /></Section>;
  const r = rule.data;
  if (!r) return null;
  if (session.emergency) {
    return (
      <Section title="Who can sign in">
        <p>{r.directory_only ? "Staff sign in with the company directory only." : "Staff sign in with the company directory or a password."}</p>
        {save.error && <Failed error={save.error} />}
        {r.directory_only && (
          <>
            <p className="quiet">If the directory cannot be repaired, let everyone use a password again. Then sign in once more to get your own role back.</p>
            <p><Button busy={save.isPending} onClick={() => save.mutate({ directory_only: false, emergency_id: r.emergency?.id ?? null })}>Let staff use a password again</Button></p>
          </>
        )}
      </Section>
    );
  }
  const now = form ?? { only: r.directory_only, emergency: r.emergency?.id ?? "" };
  const change = (more: Partial<typeof now>) => { save.reset(); setForm({ ...now, ...more }); };
  const needed = now.only || (r.needs_emergency && !r.directory_only);
  const choices = !r.emergency || r.can_be_emergency.some((p) => p.id === r.emergency?.id) ? r.can_be_emergency : [r.emergency, ...r.can_be_emergency];
  const wrong = save.error instanceof Failure && save.error.field === "emergency_id" ? save.error.message : undefined;
  return (
    <Section title="Who can sign in">
      <form className="narrow" noValidate onSubmit={(e) => { e.preventDefault(); if (form && !save.isPending) save.mutate({ directory_only: now.only, emergency_id: now.emergency || null }); }}>
        <fieldset className="ticks">
          <legend className="hidden">Who can sign in</legend>
          <label className="tick"><input type="radio" name="who" checked={!now.only} onChange={() => change({ only: false })} />With the company directory or a password</label>
          <label className="tick"><input type="radio" name="who" checked={now.only} disabled={!r.has_directory && !now.only} onChange={() => change({ only: true })} /><span>With the company directory only{!r.has_directory && <small>Connect a company account and turn it on first.</small>}</span></label>
        </fieldset>
        {(needed || r.emergency) && (choices.length ? (
          <Choose label="Emergency administrator" value={now.emergency} error={wrong} hint="Can still sign in with a password when the directory does not work, for one hour, and only to repair how staff sign in. Every administrator is told each time." onChange={(e) => change({ emergency: e.target.value })}>
            <option value="">{needed ? "Choose an administrator" : "Nobody"}</option>
            {choices.map((p) => <option key={p.id} value={p.id}>{p.name}, {p.email}</option>)}
          </Choose>
        ) : <Problem>The emergency administrator needs a password. Have an administrator sign in with one first.</Problem>)}
        {now.only && r.left_out > 0 && (
          <p>{r.left_out === 1 ? "One person has only a password and cannot sign in" : `${many(r.left_out, "person", "people")} have only a password and cannot sign in`}{r.directory_only ? "." : " after this."} <TextButton onClick={() => setSeeing(true)}>See who</TextButton></p>
        )}
        {now.only && !r.directory_only && <p className="quiet">Everyone who signed in another way is signed out when you save.</p>}
        {save.error && !wrong && <Failed error={save.error} />}
        {form && <div className="actions end"><Button onClick={() => { setForm(undefined); save.reset(); }}>Undo changes</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></div>}
      </form>
      {seeing && <LeftOut rule={r} directories={directories} onClose={() => setSeeing(false)} />}
    </Section>
  );
}

function LeftOut({ rule: r, directories, onClose }: { rule: Rule; directories: Directory[]; onClose: () => void }) {
  const client = useQueryClient();
  const [way, setWay] = useState(directories[0]?.id ?? "");
  const name = directories.find((d) => d.id === way)?.name ?? "the directory";
  const invite = useKept(
    (staff: string[] | null, key) => sure(() => api.POST("/v1/sign-in/providers/{id}/invitations", { params: { path: { id: way } }, headers: key, body: { staff } })),
    async (said, staff) => {
      for (const kind of ["sign-in-rule", "staff", "audit"]) await client.invalidateQueries({ queryKey: [kind] });
      toast(staff || !said.invited ? (said.invited ? "Invited." : `Nobody has an address for ${name}.`) : `${many(said.invited, "person is", "people are")} invited.${said.more ? " Press again for the rest." : ""}`);
    },
  );
  const more = r.left_out - r.left_out_people.length;
  return (
    <Dialog wide title="People with only a password" onClose={onClose}>
      <div className="stack">
        {r.left_out ? (
          <>
            <p>Invite them to the directory, and they keep their account and role. Harbor finds them by their work email the first time they sign in with it.</p>
            {directories.length > 1 && <Choose label="Directory" value={way} onChange={(e) => setWay(e.target.value)}>{directories.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}</Choose>}
            <div className="left-out">
              <List label="People with only a password" rows={r.left_out_people} id={(p) => p.id} name={(p) => p.name} sub={(p) => <Email at={p.email} />}
                columns={[{ name: "Invite", quiet: true, right: true, phone: true, cell: (p) => <TextButton disabled={invite.isPending || !way} aria-label={`Invite ${p.name} to ${name}`} onClick={() => invite.mutate([p.id])}>Invite</TextButton> }]} />
            </div>
            {more > 0 && <p className="quiet">And {many(more, "more person", "more people")}.</p>}
          </>
        ) : <p>Everyone can sign in with the directory.</p>}
        {invite.error && <Failed error={invite.error} />}
        <footer><Button onClick={onClose}>Close</Button>{r.left_out > 1 && <Button kind="main" busy={invite.isPending} disabled={!way} onClick={() => invite.mutate(null)}>Invite everyone to {name}</Button>}</footer>
      </div>
    </Dialog>
  );
}

/** Whether a role counts only with the directory. It is saved by itself, because the role nobody can change has it too. */
export function NeedsDirectory({ role, may, after }: { role: Role; may: boolean; after?: boolean }) {
  const client = useQueryClient();
  const [on, setOn] = useState(role.needs_directory);
  const save = useKept(
    (needs_directory: boolean, key) => sure(() => api.PUT("/v1/roles/{id}/directory", { params: { path: { id: role.id }, header: { "If-Match": `"${role.version}"` } }, headers: key, body: { needs_directory } })),
    () => { for (const kind of touched) client.invalidateQueries({ queryKey: [kind] }); toast("Role saved."); },
  );
  if (!may) return role.needs_directory ? <p className="quiet">This role counts only after a sign in with the company directory.</p> : null;
  return (
    <Section title="Signing in">
      <div className="ticks"><Tick label={<span>Needs the company directory<small>The role counts only for someone who signed in with it. Their other roles stay.</small></span>} checked={on} disabled={after} onChange={(e) => { save.reset(); setOn(e.target.checked); }} /></div>
      {after && <p className="quiet">Save or cancel the changes above first.</p>}
      {on && role.without_directory > 0 && <p>{role.without_directory === 1 ? "One person who has this role signs in another way" : `${many(role.without_directory, "person", "people")} who have this role sign in another way`}. For them it waits until they use the directory.</p>}
      {save.error && <Failed error={save.error} />}
      {on !== role.needs_directory && !after && <div className="actions end"><Button onClick={() => { save.reset(); setOn(role.needs_directory); }}>Undo changes</Button><Button kind="main" busy={save.isPending} onClick={() => save.mutate(on)}>Save</Button></div>}
    </Section>
  );
}

const happened = (n: Schemas["EmergencyNotice"]) =>
  n.what === "signed_in" ? `${n.name} signed in as the emergency administrator`
    : n.what === "second_step_reset" ? `${n.by} reset two step for ${n.name}, the emergency administrator`
      : `${n.by} let staff sign in without the company directory again, as the emergency administrator`;

/** Above every page of every administrator, until they have read it. */
export function EmergencyNotices({ session }: { session: Session }) {
  const client = useQueryClient();
  // What this browser kept of an older session may lack them.
  const [latest] = session.notices ?? [];
  const read = useMutation({ mutationFn: (id: string) => ask(api.POST("/v1/sign-in/emergency/read", { body: { id } })), onSuccess: () => client.invalidateQueries({ queryKey: ["session"] }) });
  if (!latest) return null;
  const more = session.notices.length - 1;
  return (
    <div className="told-bar" role="region" aria-label="About the emergency administrator">
      <div className="wide">
        <p role="alert"><b>{happened(latest)}</b>, {moment(latest.at)}.{more > 0 && ` There is ${many(more, "earlier line", "earlier lines")} under Activity.`} If you do not know why, sign them out under Settings, Staff.</p>
        <span className="actions"><LinkButton to="/activity">See Activity</LinkButton><Button busy={read.isPending} onClick={() => read.mutate(latest.id)}>I have read this</Button></span>
      </div>
    </div>
  );
}

/** Above every page of the emergency administrator. */
export const EmergencyBar = ({ session }: { session: Session }) => (
  <div className="told-bar" role="region" aria-label="Emergency sign in">
    <div className="wide"><p><b>You are the emergency administrator until {moment(session.expires_at!)}.</b> You can repair how staff sign in, sign people out and read what was done. Every administrator was told.</p></div>
  </div>
);

/** Signed in, with a role that waits for the company directory. */
export function RoleWaits({ session }: { session: Session }) {
  const client = useQueryClient();
  const options = useOptions();
  const me = useQuery({ queryKey: ["profile"], queryFn: () => ask(api.GET("/v1/session/profile")) });
  useArrival(() => { for (const kind of ["profile", "session"]) client.invalidateQueries({ queryKey: [kind] }); });
  const [failed, setFailed] = useState<unknown>();
  const enter = (way: string) => ask(api.POST("/v1/session/begin", { body: { purpose: "sign_in", way, address: window.location.origin } })).then((trip) => window.location.assign(trip.url), setFailed);
  const directories = options.data?.ways.filter((w) => w.kind !== "password") ?? [];
  const has = (id: string) => Boolean(me.data?.ways.some((w) => w.provider_id === id));
  const several = session.waiting_roles.length > 1;
  return (
    <div className="sign-in">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main>
        <h1>Sign in with the company directory</h1>
        <p>Your {several ? "roles" : "role"} {session.waiting_roles.join(" and ")} {several ? "count" : "counts"} only when you come in that way. You are signed in as {session.email || session.name}.</p>
        {failed !== undefined && <Failed error={failed} />}
        {me.data && directories.map((d) => (has(d.id)
          ? <Button key={d.id} kind="main" onClick={() => enter(d.id)}>Continue with {d.name}</Button>
          : <Button key={d.id} kind="main" onClick={() => openTrip("link", d.id)}>Add {d.name} to your account</Button>))}
        {me.data && directories.some((d) => !has(d.id)) && <p className="quiet">Add it once, with your work account. Then continue with it.</p>}
        <Button onClick={() => signOut(client)}>Sign out</Button>
      </main>
    </div>
  );
}
