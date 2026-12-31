import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useDeferredValue, useState } from "react";
import api, { ask, Failure, type Key, type Schemas, sure } from "../../api";
import { count, many, moment } from "../../format";
import { useKept } from "../../kept";
import type { Session } from "../../session";
import { Button, Choose, Dialog, Failed, LinkButton, List, Loading, Logo, Problem, Search, Section, TextButton, Tick, toast } from "../../ui";
import { signOut } from "../sign-in";
import { openTrip, useArrival } from "./door";
import { Email } from "./email";
import { type Role, useOptions } from "./parts";

type Rule = Schemas["SignInRule"];
type Directory = { id: string; name: string; domains: string[] };
const useRule = () => useQuery({
  queryKey: ["sign-in-rule"], refetchOnMount: "always",
  queryFn: async (): Promise<Rule & { etag: string }> => { const r = await api.GET("/v1/sign-in/rule"); return { ...(await ask(Promise.resolve(r))), etag: r.response.headers.get("etag") ?? "" }; },
});
export const touched = ["sign-in-rule", "sign-in", "staff", "roles", "audit", "session"];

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
            <p className="quiet">If the directory cannot be repaired, let everyone use a password again. Then sign in again to get your own role back.</p>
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
          <Choose label="Emergency administrator" value={now.emergency} error={wrong} hint="If the directory is not working, this person can still sign in with a password for one hour, only to fix how staff sign in. Every administrator is told each time." onChange={(e) => change({ emergency: e.target.value })}>
            <option value="">{needed ? "Choose an administrator" : "Nobody"}</option>
            {choices.map((p) => <option key={p.id} value={p.id}>{p.name}, {p.email}</option>)}
          </Choose>
        ) : <Problem>The emergency administrator needs a password. Have an administrator sign in with one first.</Problem>)}
        {now.only && r.left_out > 0 && (
          <p>{r.left_out === 1 ? "One person has only a password and cannot sign in" : `${many(r.left_out, "person", "people")} have only a password and cannot sign in`}{r.directory_only ? "." : " after this."}{session.permissions["staff.manage"] === null && <> <TextButton onClick={() => setSeeing(true)}>See who</TextButton></>}</p>
        )}
        {now.only && !r.directory_only && <p className="quiet">Everyone who signed in another way is signed out when you save.</p>}
        {save.error && !wrong && <Failed error={save.error} />}
        {form && <div className="actions end"><Button onClick={() => { setForm(undefined); save.reset(); }}>Undo changes</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></div>}
      </form>
      {seeing && <LeftOut rule={r} directories={directories} onClose={() => setSeeing(false)} />}
    </Section>
  );
}

const ROWS = 25;
/** Those who have only a password, or only those of them whose address this directory takes. */
const staffWhere = (where: string, limit: number, search?: string, after?: string) => ask(api.GET("/v1/staff/page", { params: { query: { where: [where], limit, search: search || undefined, after } } }));

function LeftOut({ rule: r, directories, onClose }: { rule: Rule; directories: Directory[]; onClose: () => void }) {
  const client = useQueryClient();
  const [way, setWay] = useState(directories[0]?.id ?? "");
  const [typed, setTyped] = useState("");
  const [asking, setAsking] = useState(false);
  const search = useDeferredValue(typed.trim());
  const directory = directories.find((d) => d.id === way);
  const name = directory?.name ?? "the directory";
  const list = useInfiniteQuery({
    queryKey: ["staff", "only-password", search], queryFn: ({ pageParam }) => staffWhere("only_password:is:yes", ROWS, search, pageParam),
    initialPageParam: undefined as string | undefined, getNextPageParam: (last) => last.next ?? undefined, placeholderData: keepPreviousData,
  });
  const can = useQuery({ queryKey: ["staff", "invitable", way], queryFn: () => staffWhere(`invitable_to:any:${way}`, 1), enabled: Boolean(way) }).data?.total?.count ?? 0;
  const takes = (email: string) => Boolean(directory?.domains.includes(email.split("@").at(-1)!.toLowerCase()));
  const invite = useKept(
    async (staff: string[] | null, key) => {
      let [invited, more] = [0, true];
      // The server takes so many at once, each part with a key of its own. Pressed again after a failure, the parts that
      // were done answer as before, and it goes on from there.
      for (let part = 0; more; part++) {
        const said = await sure(() => api.POST("/v1/sign-in/providers/{id}/invitations", { params: { path: { id: way } }, headers: { "idempotency-key": `${key["idempotency-key"]}-${part}` }, body: { staff } }));
        [invited, more] = [invited + said.invited, said.more];
      }
      return invited;
    },
    async (invited, staff) => {
      for (const kind of ["sign-in-rule", "staff", "audit"]) await client.invalidateQueries({ queryKey: [kind] });
      setAsking(false);
      toast(staff ? "Invited." : `${many(invited, "person is", "people are")} invited.`);
    },
    () => { for (const kind of ["sign-in-rule", "staff"]) client.invalidateQueries({ queryKey: [kind] }); },
  );
  const rows = list.data?.pages.flatMap((p) => p.rows) ?? [];
  const found = list.data?.pages[0]?.total?.count;
  if (asking) {
    return (
      <Dialog title={`Invite ${count(can)} people to ${name}?`} onClose={() => setAsking(false)}>
        <div className="stack">
          <p>They can then sign in with {name}. Harbor doesn't email them, so let them know yourself.</p>
          {invite.error && <Failed error={invite.error} />}
          <footer><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="main" busy={invite.isPending} onClick={() => invite.mutate(null)}>Invite all {count(can)}</Button></footer>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog wide title="People with only a password" onClose={onClose}>
      <div className="stack">
        {r.left_out ? (
          <>
            <p>Invite them to the directory, and they keep their account and role. Harbor finds them by their work email the first time they sign in with it.</p>
            {directories.length > 1 && <Choose label="Directory" value={way} onChange={(e) => setWay(e.target.value)}>{directories.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}</Choose>}
            <Search label="Search people with only a password" hint="Name, email or number" value={typed} onChange={setTyped} results={found !== undefined && many(found, "person", "people")} />
            {list.error ? <Failed error={list.error} again={() => list.refetch()} /> : !list.data ? <Loading rows={6} /> : !rows.length ? <p>Nobody matches.</p> : (
              <div className="left-out">
                <List label="People with only a password" rows={rows} id={(p) => p.id} name={(p) => p.name} sub={(p) => <Email at={p.email} />} old={list.isPlaceholderData}
                  more={list.hasNextPage ? { busy: list.isFetchingNextPage, load: () => { list.fetchNextPage(); } } : undefined}
                  columns={[{ name: "Invite", quiet: true, right: true, phone: true, cell: (p) => (takes(p.email) ? <TextButton disabled={invite.isPending} aria-label={`Invite ${p.name} to ${name}`} onClick={() => invite.mutate([p.id])}>Invite</TextButton> : <span className="quiet">Not an address at {name}</span>) }]} />
              </div>
            )}
          </>
        ) : <p>Everyone can sign in with the directory.</p>}
        {invite.error && <Failed error={invite.error} />}
        <footer><Button onClick={onClose}>Close</Button>{can > 1 && <Button kind="main" busy={invite.isPending} onClick={() => (can > ROWS ? setAsking(true) : invite.mutate(null))}>Invite all {count(can)} to {name}</Button>}</footer>
      </div>
    </Dialog>
  );
}

export const saveDirectory = (id: string, version: number, needs_directory: boolean, key: Key) =>
  sure(() => api.PUT("/v1/roles/{id}/directory", { params: { path: { id }, header: { "If-Match": `"${version}"` } }, headers: key, body: { needs_directory } }));

/** Whether a role counts only with the directory. */
export function DirectoryTick({ role, on, onChange }: { role?: Role; on: boolean; onChange: (on: boolean) => void }) {
  const without = role?.without_directory ?? 0;
  return (
    <div className="ticks">
      <Tick checked={on} onChange={(e) => onChange(e.target.checked)} label={(
        <span>Needs the company directory<small>This role only works for someone who signed in with the directory. Their other roles still work.</small>
          {on && without > 0 && <small>{without === 1 ? "One person who has this role signs in another way" : `${many(without, "person", "people")} who have this role sign in another way`}. The role won't work for them until they use the directory.</small>}</span>
      )} />
    </div>
  );
}

/** The same with a button of its own, for a role of which nothing else can be changed. */
export function NeedsDirectory({ role, may }: { role: Role; may: boolean }) {
  const client = useQueryClient();
  const [on, setOn] = useState(role.needs_directory);
  const save = useKept(
    (needs: boolean, key) => saveDirectory(role.id, role.version, needs, key),
    () => { for (const kind of touched) client.invalidateQueries({ queryKey: [kind] }); toast("Role saved."); },
  );
  if (!may) return role.needs_directory ? <p className="quiet">This role only works after signing in with the company directory.</p> : null;
  return (
    <Section title="Signing in">
      <DirectoryTick role={role} on={on} onChange={(now) => { save.reset(); setOn(now); }} />
      {save.error && <Failed error={save.error} />}
      {on !== role.needs_directory && <div className="actions end"><Button onClick={() => { save.reset(); setOn(role.needs_directory); }}>Undo changes</Button><Button kind="main" busy={save.isPending} onClick={() => save.mutate(on)}>Save</Button></div>}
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
  // Something of another kind that nobody has read must not hide behind the newest.
  const others = session.notices.filter((n, at, all) => n.what !== latest.what && !n.own && all.findIndex((o) => o.what === n.what) === at);
  const before = latest.what === "signed_in" && latest.used_before > 0 && ` Used ${latest.used_before === 1 ? "once" : `${latest.used_before} times`} before.`;
  return (
    <div className="told-bar" role="region" aria-label="About the emergency administrator">
      <div className="wide">
        <p role="alert"><b>{happened(latest)}</b>, {moment(latest.at)}.{before}{others.map((n) => ` ${happened(n)}, ${moment(n.at)}.`)}{!latest.own && ` If you did not expect this, sign ${others.length ? latest.name : "them"} out under Settings, Staff.`}</p>
        <span className="actions"><LinkButton to="/activity">See Activity</LinkButton><Button busy={read.isPending} onClick={() => read.mutate(latest.id)}>I have read this</Button></span>
      </div>
    </div>
  );
}

/** Above every page of the emergency administrator. */
export const EmergencyBar = ({ session }: { session: Session }) => (
  <div className="told-bar" role="region" aria-label="Emergency sign in">
    <div className="wide"><p><b>You are the emergency administrator until {moment(session.expires_at!)}.</b> You can fix how staff sign in, sign people out and see what was done. Every administrator was told.</p></div>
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
        <p>Your {several ? "roles" : "role"} {session.waiting_roles.join(" and ")} {several ? "count" : "counts"} only when you sign in that way. You are signed in as {session.email || session.name}.</p>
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
