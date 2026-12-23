import type { Schemas } from "../../api";
import type { Session } from "../../session";

/** What each permission lets someone do, in the order it is shown. */
export const rights: { group: string; items: [string, string][] }[] = [
  { group: "Members", items: [["people.read", "See members and contact details"], ["people.write", "Edit members"]] },
  { group: "Memberships", items: [["memberships.read", "See memberships"], ["memberships.write", "Start, freeze, change and end memberships"]] },
  { group: "Money", items: [["billing.read", "See bills and balances"], ["billing.write", "Take payments and send bills"], ["billing.refund", "Give back more than the limit, and approve"]] },
  { group: "Schedule", items: [["schedule.own", "See their own classes and check people in"], ["schedule.read", "See the schedule"], ["schedule.write", "Change the schedule"], ["bookings.write", "Book and cancel for members"]] },
  { group: "Front desk", items: [["desk.use", "Check members in"], ["access.manage", "Manage doors and entry"]] },
  { group: "Documents and messages", items: [["documents.read", "See signed documents"], ["documents.write", "Collect signatures"], ["health.read", "See answers about health and private files"], ["messages.send", "Send messages to members"]] },
  { group: "Website and plans", items: [["content.read", "See drafts of plans and pages"], ["content.write", "Write plans, prices and pages"], ["content.publish", "Approve and publish"]] },
  { group: "Data", items: [["imports.run", "Move data in"], ["export.read", "Take a copy of everything"], ["audit.read", "See activity"]] },
  { group: "Settings", items: [["staff.manage", "Invite people and change roles"], ["settings.manage", "Change sign-in, API keys and updates"], ["webhooks.manage", "Send events to other systems"]] },
];
/** Off unless somebody chooses them for a key, and marked wherever they show. */
export const sensitive = ["health.read", "billing.write", "billing.refund"];
/** Only someone who may do everything can give these to a key. */
export const guarded = ["health.read"];
/** What some mean for a key, which can do less with them than a person. */
const forKeys: Record<string, string> = {
  "billing.write": "Send bills, and record cash, checks and wires",
};
/** Only what a person has to answer for, so it is worth nothing to a key and the server gives it to none. */
export const forPeople = ["memberships.write", "billing.refund", "schedule.own"];
/** What a new key starts with: looking, and nothing about health, papers, activity or a copy of everything. */
export const toStart = ["people.read", "memberships.read", "billing.read", "schedule.read", "content.read"];
export const changesSomething = (permissions: string[]) => permissions.some((p) => !p.endsWith(".read"));
const words = new Map(rights.flatMap((g) => g.items));
export const right = (permission: string) => words.get(permission) ?? permission;
export const rightOfKey = (permission: string) => forKeys[permission] ?? right(permission);
/** Only what this Harbor knows. A newer server's permission still shows, by its own name. */
export const grouped = (known: string[], key?: boolean) => {
  const all = rights.map((g) => ({ group: g.group, items: g.items.filter(([p]) => known.includes(p)).map(([p, said]): [string, string] => [p, (key && forKeys[p]) || said]) })).filter((g) => g.items.length);
  const other = known.filter((p) => !words.has(p)).map((p): [string, string] => [p, p]);
  return other.length ? [...all, { group: "Other", items: other }] : all;
};

/** Whether a session may do everything, at every club. */
export const full = (session: Session | undefined) => session !== undefined && [...words.keys()].every((p) => session.permissions[p] === null);

export type Clubs = string[] | null | undefined;
type Club = Schemas["Club"];
export const clubNames = (at: Clubs, clubs: Club[]) => (at ? at.map((id) => clubs.find((c) => c.id === id)?.name ?? "A club you do not see").join(", ") : "All clubs");
/** "Harbour, Foundry and 3 more" for a narrow column. */
export const shortClubs = (at: Clubs, clubs: Club[]) => (at && at.length > 2 ? `${clubNames(at.slice(0, 2), clubs)} and ${at.length - 2} more` : clubNames(at, clubs));

export type Reason = { role: string; at: Clubs; group: boolean };
/** Every role that lets this person do this, at this club or at any. */
export function why(who: Schemas["StaffMember"], roles: Schemas["Role"][], permission: string, club?: string): Reason[] {
  const held = [...who.roles.map((g) => ({ ...g, group: false })), ...who.group_roles.map((g) => ({ ...g, group: true }))];
  return held.flatMap((g) => {
    const role = roles.find((r) => r.id === g.role_id);
    const does = role && (role.everything || role.permissions.includes(permission));
    return does && (!club || !g.clubs || g.clubs.includes(club)) ? [{ role: role.name, at: g.clubs, group: g.group }] : [];
  });
}
