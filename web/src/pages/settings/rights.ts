import type { Schemas } from "../../api";
import type { Session } from "../../session";

/** What each permission lets someone do, in the order it is shown. */
export const rights: { group: string; items: [string, string][] }[] = [
  { group: "Members", items: [["people.read", "See members and contact details"], ["people.write", "Edit members"]] },
  { group: "Memberships", items: [["memberships.read", "See memberships"], ["memberships.sell", "Sell and freeze memberships"], ["memberships.write", "Change terms, prices and end memberships"], ["memberships.except", "Allow exceptions to the rules"]] },
  { group: "Money", items: [["accounts.read", "See one member's balance, bills and payments"], ["billing.read", "See billing for the whole club"], ["billing.books", "See the books"], ["billing.write", "Take payments, send bills and refund up to the club's limit"], ["billing.refund", "Give back more than the limit, and approve"]] },
  { group: "Schedule", items: [["schedule.own", "See their own classes and check people in"], ["schedule.away", "Say when they are away, and ask for cover"], ["schedule.read", "See the schedule"], ["schedule.write", "Change the schedule"], ["bookings.write", "Book and cancel for members"]] },
  { group: "Front desk", items: [["desk.use", "Check members in"], ["access.manage", "Manage doors, entry and what is sold"]] },
  { group: "Documents and messages", items: [["documents.read", "See signed documents"], ["documents.write", "Collect signatures"], ["health.read", "See answers about health and private files"], ["messages.send", "Send messages to members"]] },
  { group: "Products", items: [["content.read", "See drafts of plans and club hours"], ["content.write", "Write plans, prices and club hours"], ["content.publish", "Approve and publish"]] },
  { group: "Data", items: [["imports.run", "Move data in"], ["imports.deliver", "Hand over files for one import source"], ["export.read", "Export lists of their clubs"], ["reports.read", "See reports about whole clubs"], ["audit.read", "See activity"]] },
  { group: "Settings", items: [["staff.manage", "Invite people and change roles"], ["settings.manage", "Change sign-in, API keys, websites and updates"], ["webhooks.manage", "Send events to other systems"]] },
];
/** Only someone who may do everything can give these to a key. */
export const guarded = ["health.read"];
/** What some mean for a key, which can do less with them than a person. */
const forKeys: Record<string, string> = {
  "export.read": "Take a copy of everything",
  "billing.write": "Send bills, and record cash, checks and wires",
  "desk.use": "See the front desk, count the stock and make guest passes",
  "access.manage": "See doors and entry rules",
  "settings.manage": "See API keys and sign-in",
};
/** What a key with a right cannot see of what it changes. Some need no more, such as a form that only adds people. */
const unseen: Record<string, string> = {
  "people.write": "This key can add people but not see them.",
  "billing.write": "This key can record payments but not see what a member owes.",
  "schedule.write": "This key can change the schedule but not see it.",
  "bookings.write": "This key can book for members but not see the schedule.",
  "content.write": "This key can write drafts but not see them.",
  "content.publish": "This key can publish drafts but not see them.",
  "access.manage": "This key can add a door but not see the desks or what they sell.",
  "documents.write": "This key can collect signatures but not see signed documents.",
};
export const unseenBy = (permission: string) => unseen[permission] ?? "This key can change this but not see it.";

export type SeenWith = { permission: string; reads: string[] };
/** What has to be seen with a right. */
export const readsOf = (permission: string, seen: SeenWith[]) => seen.find((s) => s.permission === permission)?.reads ?? [];
/** The same rights with everything that has to be seen with them, as the server saves a role. */
export const withReads = (permissions: string[], seen: SeenWith[]) => [...new Set([...permissions, ...permissions.flatMap((p) => readsOf(p, seen))])];

/** What a new key starts with: the least there is. Whoever makes it adds what the program needs. */
export const toStart = ["schedule.read"];
/** The same in a word or two, for a table where the area stands at the left. */
const short: Record<string, string> = {
  "people.read": "See", "people.write": "Edit",
  "memberships.read": "See", "memberships.sell": "Sell and freeze", "memberships.write": "Change and end", "memberships.except": "Allow exceptions",
  "accounts.read": "One member's bills", "billing.read": "The club's billing", "billing.books": "The books", "billing.write": "Charge and refund", "billing.refund": "Refund over the limit",
  "schedule.own": "Their own classes", "schedule.away": "Say they are away", "schedule.read": "See", "schedule.write": "Change", "bookings.write": "Book for members",
  "desk.use": "Check members in", "access.manage": "Doors, entry and what is sold",
  "documents.read": "See signed documents", "documents.write": "Collect signatures", "health.read": "Health and private files", "messages.send": "Send messages",
  "content.read": "See drafts", "content.write": "Write", "content.publish": "Approve and publish",
  "imports.run": "Move data in", "export.read": "Export lists", "reports.read": "Reports", "audit.read": "Activity",
  "staff.manage": "Staff and roles", "settings.manage": "Sign in, keys, updates", "webhooks.manage": "Send events",
};
const shortForKeys: Record<string, string> = {
  "billing.write": "Bills, cash and checks", "desk.use": "Desk, stock and guests", "access.manage": "Doors and entry rules", "settings.manage": "Keys and sign in",
};
export const briefly = (permission: string, key?: boolean) => (key && shortForKeys[permission]) || (short[permission] ?? right(permission));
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
