import { useMemo } from "react";
import type { Schemas } from "../../api";
import { type Col, type FilterField, LinkButton, ListPage, Panel, type View } from "../../ui";
import { among } from "../../lists";
import { useSession } from "../../session";
import { useOptions, useRoles, when } from "../settings/parts";
import { rights } from "../settings/rights";
import { club, options, useColumns } from "./shared";

type Staff = Schemas["StaffRow"];
const states: Record<string, string> = { active: "Active", waiting: "No role yet", invited: "Invited", off: "Turned off" };
const at = (r: Schemas["RoleHeld"]) => (r.club_count == null ? "All clubs" : r.club_count === 1 ? r.clubs[0]?.name : `${r.club_count} clubs`);
/** What waits stands first, so that it is seen in a narrow column. */
const Roles = ({ of: s }: { of: Staff }) => {
  const names = (waits: boolean) => [...new Set(s.roles.filter((r) => Boolean(r.waits) === waits).map((r) => r.name))].join(", "), waiting = names(true), others = names(false);
  return waiting ? <>{waiting} <span className="stands">waits for directory</span>{others && `, ${others}`}</> : <>{others}</>;
};
/** Nothing where the server does not say it yet, as during an update. */
const ways = (s: Partial<Staff>) => s.ways && ([...new Set(s.ways.map((w) => w.name))].join(", ") || <span className="quiet">Not yet</span>);
function where(s: Staff) {
  if (s.roles.some((r) => r.club_count == null)) return "All clubs";
  const all = new Map(s.roles.flatMap((r) => r.clubs.map((c) => [c.id, c.name] as const))), most = Math.max(all.size, ...s.roles.map((r) => r.club_count ?? 0));
  return most > 1 ? `${most} clubs` : [...all.values()][0];
}
const Standing = ({ of: s }: { of: Staff }) => (s.problem ? <span className="late">Needs a look</span> : <span className={s.status === "active" ? "quiet" : "stands"}>{states[s.status]}</span>);

const all: Col<Staff>[] = [
  { key: "status", name: "Status", width: 125, cell: (s) => <Standing of={s} />, phone: "right" },
  { key: "role", name: "Role", width: 240, cell: (s) => <Roles of={s} />, phone: "below" },
  { key: "club", name: "Club", width: 200, cell: where, phone: "below" },
  { key: "signs_in", name: "Signs in with", width: 170, cell: ways },
  { key: "last_seen", name: "Last seen", width: 130, sort: "last_seen", cell: (s) => when(s.last_seen_at) },
  { key: "email", name: "Email", width: 290, cell: (s) => s.email },
  { key: "number", name: "Number", width: 110, sort: "number", off: true, cell: (s) => s.number },
  { key: "two_step", name: "Two step", width: 110, off: true, cell: (s) => (s.two_step == null ? "" : s.two_step ? "On" : "Off") },
];
/** The day that lies 90 days back. */
const longAgo = () => new Date(Date.now() - 90 * 864e5).toISOString().slice(0, 10);
const viewsOf = (directory: boolean): View[] => [
  { id: "all", name: "All" }, { id: "invited", name: "Invited", empty: "No open invitations", where: ["status:any:invited"], order: ["status", "email", "last_seen"] }, { id: "waiting", name: "No role yet", empty: "No one is waiting for a role", where: ["status:any:waiting"], order: ["status", "email", "last_seen"] }, { id: "off", name: "Turned off", where: ["status:any:off"] },
  { id: "every", name: "All clubs", where: ["every_club:is:yes", "status:any:active"], later: true }, { id: "step", name: "Without two step", where: ["two_step:is:no", "status:any:active"], later: true }, { id: "unseen", name: "Not seen for 90 days", where: ["status:any:active", `last_seen:to:${longAgo()}`], sort: "last_seen", order: ["last_seen", "role", "club", "signs_in", "email"], later: true },
  ...(directory ? [{ id: "directory", name: "Waiting for the directory", where: ["waits_for_directory:is:yes"], order: ["role", "signs_in", "email", "last_seen"], later: true }] : []),
];
const fieldsOf = (held: { id: string; name: string }[], signIn: { value: string; name: string }[], directory: boolean): FilterField[] => [
  club, { key: "role_id", name: "Role", kind: "pick", find: among("roles", held) }, { key: "signs_in", name: "Signs in with", kind: "choice", options: signIn },
  ...(directory ? [{ key: "waits_for_directory", name: "Waits for the directory", kind: "yes" } as const] : []),
  { key: "status", name: "Status", kind: "choice", options: options(states) }, { key: "can", name: "May", kind: "choice", options: rights.flatMap((g) => g.items.map(([value, name]) => ({ value, name }))) },
  { key: "every_club", name: "All clubs", kind: "yes" }, { key: "two_step", name: "Two step", kind: "yes" }, { key: "last_seen", name: "Last seen", kind: "day" },
];

/** Everyone who works here and signs in to Harbor. */
export function StaffList() {
  const columns = useColumns(all);
  const [held, options, session] = [useRoles().data?.roles, useOptions().data?.ways, useSession().data];
  const [views, fields] = useMemo(() => {
    const on = (options ?? []).filter((w) => w.kind !== "password"), directory = on.length > 0;
    return [viewsOf(directory), fieldsOf((held ?? []).map(({ id, name }) => ({ id, name })), [...on.map((w) => ({ value: w.id, name: w.name })), { value: "password", name: "Email and password" }], directory)];
  }, [held, options]);
  const invite = !session?.emergency && <LinkButton to="/settings/staff/invite" kind="main">Invite someone</LinkButton>;
  return (
    <ListPage<Staff>
      jump list="staff" title="Staff" noun={["person", "people"]} hint="Name, email or number" sort="name" first={{ name: "Name", width: 250, sort: "name", cell: (s) => s.name }} columns={columns} views={views} fields={fields}
      to={(s) => `/settings/staff/${s.id}`} actions={invite}
      empty={{ title: "Nobody here yet", action: invite }}
      panel={(s, close) => (
        <Panel key={s.id} title={s.name} about={s.number ?? undefined} to={`/settings/staff/${s.id}`} follows onClose={close} foot={<LinkButton to={`/settings/staff/${s.id}`}>Change role or access</LinkButton>}>
          {s.problem && <p className="problem">{s.problem}</p>}
          <dl className="sheet-facts">
            {([["Status", states[s.status]], ["Email", <a key="email" className="link" href={`mailto:${s.email}`}>{s.email}</a>], ["Signs in with", ways(s) ?? "Not known"], ["Last seen", when(s.last_seen_at)], ["Two step", s.two_step == null ? "Not known" : s.two_step ? "On" : "Off"]] as const).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}
          </dl>
          <h3>Roles</h3>
          {s.roles.length ? <dl className="sheet-facts">{s.roles.map((r) => <div key={`${r.id}-${r.by_group}`}><dt>{r.name}{r.by_group && <small>From a directory group</small>}</dt><dd>{at(r)}{r.waits && <><br /><span className="stands">Waits until they sign in with the directory</span></>}</dd></div>)}</dl> : <p className="quiet">No role yet, so they see nothing.</p>}
        </Panel>
      )}
    />
  );
}
