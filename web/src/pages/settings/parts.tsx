import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import api, { ask, type Schemas, unknown } from "../../api";
import { clock } from "../../format";
import { among } from "../../lists";
import type { Session } from "../../session";
import { Button, Choose, Effect, Labelled, PickerField, Section, TextButton, Tick } from "../../ui";
import { briefly, clubNames, full, grouped, guarded, readsOf, right, type Clubs, type SeenWith, unseenBy, why, withReads } from "./rights";

export type Staff = Schemas["StaffMember"];
export type Role = Schemas["Role"];
export type Grant = Schemas["Grant"];
export type Club = Schemas["Club"];

/** During an update the server can still be the one that only knows the whole list. */
const someone = (id: string) => ask(api.GET("/v1/staff/{id}", { params: { path: { id } } })).catch(async (e: unknown) => {
  const who = unknown(e) && (await ask(api.GET("/v1/staff"))).find((s) => s.id === id);
  if (who) return who;
  throw e;
});
export const useStaff = (id: string) => useQuery({ queryKey: ["staff", id], queryFn: () => someone(id), enabled: id !== "", refetchOnMount: "always", refetchInterval: (q) => (q.state.data?.invitation?.state === "sending" ? 2000 : false) });
export const useRoles = () => useQuery({ queryKey: ["roles"], queryFn: () => ask(api.GET("/v1/roles")), refetchOnMount: "always" });
/** What a key can be given, and which of it is sensitive. */
export const useKeyRights = () => useQuery({ queryKey: ["keys", "permissions"], queryFn: () => ask(api.GET("/v1/keys/permissions")), staleTime: 300_000 });
export const useClubs = () => useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
export const useOptions = () => useQuery({ queryKey: ["sign-in"], queryFn: () => ask(api.GET("/v1/session/options")), staleTime: 60_000 });

const near = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const far = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
/** Now, today with the time, yesterday, or the day. */
export function when(text: string | null | undefined, never = "Never") {
  if (!text) return never;
  const [at, now] = [new Date(text), new Date()];
  if (Math.abs(now.getTime() - at.getTime()) < 120_000) return "Now";
  const days = Math.round((new Date(now).setHours(0, 0, 0, 0) - new Date(at).setHours(0, 0, 0, 0)) / 86_400_000);
  if (days === 0) return `Today, ${clock(text)}`;
  if (days === 1) return "Yesterday";
  return (at.getFullYear() === now.getFullYear() ? near : far).format(at);
}

export const Yes = () => <svg className="yes" width="18" height="18" viewBox="0 0 18 18" role="img" aria-label="Yes"><path d="M3.500 9.500l3.600 3.600L14.500 5" fill="none" stroke="currentColor" strokeWidth="2.200" /></svg>;

/** Something to paste elsewhere, exactly as it is. */
export function Copy({ label, text, hint }: { label: string; text: string; hint?: string }) {
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return;
    const timer = setTimeout(() => setDone(false), 4_000);
    return () => clearTimeout(timer);
  }, [done]);
  return (
    <Labelled label={label} hint={hint}>
      {(its) => (
        <span className="copy">
          <input {...its} readOnly value={text} onFocus={(e) => e.target.select()} />
          <Button aria-label={`${done ? "Copied" : "Copy"} ${label.toLowerCase()}`} onClick={() => navigator.clipboard.writeText(text).then(() => setDone(true), () => undefined)}>{done ? "Copied" : "Copy"}</Button>
          <span className="hidden" role="status">{done && `${label} copied`}</span>
        </span>
      )}
    </Labelled>
  );
}

/** A value with what can be done about it, at the right. */
export const Beside = ({ children, action }: { children: ReactNode; action?: ReactNode }) => <div className="beside"><div>{children}</div>{action}</div>;

/** More clubs than this are searched and not all listed. */
const MANY = 12;

/** Which clubs: all of them, or some by name. */
export function ClubPicker({ clubs, at, onChange, all = true, error }: { clubs: Club[]; at: Clubs; onChange: (at: string[] | null) => void; all?: boolean; error?: string }) {
  const find = useMemo(() => among("clubs", clubs.map((c) => ({ id: c.id, name: c.name }))), [clubs]);
  return (
    <fieldset className="right-group">
      <legend>Clubs</legend>
      {all && <Tick label="All clubs" checked={!at} onChange={(e) => onChange(e.target.checked ? null : [])} />}
      {at && clubs.length > MANY && <PickerField label="At these clubs" many find={find} value={at} onChange={onChange} />}
      {at && clubs.length <= MANY && clubs.map((c) => <Tick key={c.id} label={c.name} checked={at.includes(c.id)} onChange={(e) => onChange(e.target.checked ? [...at, c.id] : at.filter((x) => x !== c.id))} />)}
      {error && <p className="wrong">{error}</p>}
    </fieldset>
  );
}

/** Whether a session holds everything a role gives, so it may hand it out. */
export const canGive = (session: Session | undefined, role: Role, every: string[]) =>
  Boolean(session) && (role.everything ? every : role.permissions).every((p) => p in session!.permissions && (!role.everything || !session!.permissions[p]));

export const complete = (grants: Grant[]) => grants.every((g) => !g.clubs || g.clubs.length || g.regions?.length);

export function GrantEditor({ grants, onChange, roles, clubs, session, every, checked }: { grants: Grant[]; onChange: (g: Grant[]) => void; roles: Role[]; clubs: Club[]; session?: Session; every: string[]; /** Says what is missing. */ checked?: boolean }) {
  const everywhere = !session?.permissions["staff.manage"];
  const mine = everywhere ? clubs : clubs.filter((c) => session?.permissions["staff.manage"]?.includes(c.id));
  const free = roles.filter((r) => canGive(session, r, every) && !grants.some((g) => g.role_id === r.id));
  const set = (n: number, g: Grant) => onChange(grants.map((old, i) => (i === n ? g : old)));
  const add = () => { const next = free.find((r) => !r.everything) ?? free[0]!; onChange([...grants, { role_id: next.id, clubs: everywhere ? null : mine.slice(0, 1).map((c) => c.id), regions: [] }]); };
  return (
    <div className="grants">
      {grants.map((g, n) => {
        const role = roles.find((r) => r.id === g.role_id);
        return (
          <div key={g.role_id} className="grant">
            <Choose label="Role" value={g.role_id} hint={role?.about} onChange={(e) => { const next = roles.find((r) => r.id === e.target.value); set(n, { role_id: e.target.value, clubs: next?.everything ? null : g.clubs, regions: next?.everything ? [] : g.regions }); }}>
              {roles.filter((r) => r.id === g.role_id || free.includes(r)).map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
            </Choose>
            {role?.everything ? <p className="quiet">This role is always for all clubs.</p> : <ClubPicker clubs={mine} at={g.clubs} all={everywhere} error={checked && g.clubs && !g.clubs.length ? "Choose at least one club." : undefined} onChange={(at) => set(n, { ...g, clubs: at })} />}
            <TextButton onClick={() => onChange(grants.filter((_, i) => i !== n))}>Remove {role?.name ?? "role"}</TextButton>
          </div>
        );
      })}
      {free.length > 0 && <Button onClick={add}>{grants.length ? "Add another role" : "Add a role"}</Button>}
    </div>
  );
}

/** What someone can do after a change that they could not before, and the other way round. */
export function changes(before: Staff, after: Staff, roles: Role[], every: string[], clubs: Club[]) {
  const reach = (who: Staff, p: string) => {
    const reasons = why(who, roles, p);
    return reasons.some((r) => !r.at) ? clubs.map((c) => c.id) : [...new Set(reasons.flatMap((r) => r.at ?? []))];
  };
  const list = (from: Staff, to: Staff) => every.flatMap((p) => {
    const had = reach(from, p);
    const more = reach(to, p).filter((c) => !had.includes(c));
    return more.length ? [{ permission: p, at: more.length === clubs.length ? null : more }] : [];
  });
  return { gains: list(before, after), loses: list(after, before) };
}

type Change = { permission: string; at: string[] | null };
export function Changes({ name, gains, loses, clubs }: { name: string; gains: Change[]; loses: Change[]; clubs: Club[] }) {
  const said = (title: string, list: Change[]) => list.length > 0 && <Effect title={title}><ul>{list.map((c) => <li key={c.permission}>{right(c.permission)}{c.at && <span className="quiet">, {clubNames(c.at, clubs)}</span>}</li>)}</ul></Effect>;
  return <>{said(`${name} will be able to`, gains)}{said(`${name} will no longer be able to`, loses)}</>;
}

type Rights = { every: string[]; chosen: string[]; onChange?: (p: string[]) => void; session?: Session; /** What the server says of each right a key can have. */ forKey?: Schemas["KeyPermission"][]; /** What a role cannot do without, which stays ticked. */ seenWith?: SeenWith[]; error?: string };

/** What a role or a key can do: an area in each row, its rights side by side. For a key a sensitive one says under its name what it opens. Without onChange it only shows them. */
export function RightsTable({ every, chosen, onChange, session, forKey, seenWith = [], error }: Rights) {
  const key = Boolean(forKey), all = full(session);
  const has = (p: string) => Boolean(session && p in session.permissions);
  // The server refuses a role that would see what the one who saves it does not.
  const free = (p: string) => [p, ...readsOf(p, seenWith)].every(has) && !(key && guarded.includes(p) && !all);
  const needing = (p: string) => (onChange ? chosen.filter((w) => readsOf(w, seenWith).includes(p)) : []);
  const lacks = onChange && every.some((p) => !has(p)), kept = onChange && key && !all && every.some((p) => guarded.includes(p));
  const said = (p: string, words: string) => {
    const its = forKey?.find((r) => r.name === p), by = needing(p);
    return (
      <span>
        {briefly(p, key)}
        {its?.sensitive && <small>Sensitive. {words}</small>}
        {chosen.includes(p) && its?.seen_with?.some((r) => !chosen.includes(r)) && <small>{unseenBy(p)}</small>}
        {by.length > 0 && <small>Needed for: {by.map(right).join("; ")}</small>}
      </span>
    );
  };
  return (
    <Section title={`Can do ${every.filter((p) => chosen.includes(p)).length} of ${every.length}`}>
      {key && <p className="quiet">A key cannot sell or change a membership, charge a card or give money back. Only a person who signed in can.</p>}
      {(lacks || kept) && <p className="quiet">{lacks && "What is grey and not ticked you cannot give, because you do not have it yourself. "}{kept && "Only someone who may do everything can let a key see health and private files."}</p>}
      {error && <p className="wrong" role="alert">{error}</p>}
      <div className="areas">
        {grouped(every, key).map((g) => (
          <div key={g.group} role="group" aria-label={g.group}>
            <b aria-hidden="true">{g.group}</b>
            {onChange ? <div>{g.items.map(([p, words]) => <label key={p} className="tick" title={words}><input type="checkbox" disabled={needing(p).length > 0 || (!free(p) && !chosen.includes(p))} checked={chosen.includes(p)} onChange={(e) => onChange(e.target.checked ? withReads([...chosen, p], seenWith) : chosen.filter((x) => x !== p))} />{said(p, words)}</label>)}</div>
              : <ul>{g.items.map(([p, words]) => <li key={p} title={words} className={chosen.includes(p) ? "tick" : "tick not"}>{chosen.includes(p) ? <Yes /> : <i aria-hidden="true" />}<span>{briefly(p)}{!chosen.includes(p) && <span className="hidden">, no</span>}</span></li>)}</ul>}
          </div>
        ))}
      </div>
    </Section>
  );
}
