import type { Schemas } from "../../api";
import { right } from "./rights";

type Entry = Schemas["AuditEntry"];
type Given = { role: string; clubs: string[] | null };
const roles = (v: unknown) => (v as Given[] | undefined)?.map((g) => `${g.role}, ${g.clubs?.join(" and ") ?? "all clubs"}`).join("; ") || "no role";

/** What was done to staff, roles, keys and sign-in, in words. */
export function done(e: Entry): string | undefined {
  const [before, after] = [(e.before ?? {}) as Record<string, unknown>, (e.after ?? {}) as Record<string, unknown>];
  const name = e.subject_name ?? "someone";
  switch (e.action) {
    case "staff.invited": return `Invited ${name}`;
    case "staff.changed": return "roles" in after ? `Changed what ${name} can do` : `Changed the name of ${name}`;
    case "staff.off": return `Turned off access for ${name}`;
    case "staff.on": return `Turned access back on for ${name}`;
    case "staff.signed_out": return `Signed ${name} out everywhere`;
    case "staff.second_step_reset": return `Reset two step for ${name}`;
    case "staff.way_added": return `Started signing in as ${after.email}`;
    case "staff.invited_to_directory": return `Invited ${name} to sign in with ${after.directory}`;
    case "emergency.signed_in": return "Signed in as the emergency administrator";
    case "emergency.second_step_reset": return `Reset two step for ${name}, the emergency administrator`;
    case "emergency.rule_off": return "Let staff sign in without the company directory, as the emergency administrator";
    case "sign_in.rule_changed": return after.directory_only === before.directory_only ? "Changed the emergency administrator" : after.directory_only ? "Let staff sign in with the company directory only" : "Let staff sign in with a password again";
    case "role.directory_changed": return after.needs_directory ? `Made the role ${name} need the company directory` : `Let the role ${name} count without the company directory`;
    case "staff.first_administrator": return "Became the first administrator";
    case "session.ended": return "Signed out";
    case "session.proved_again": return "Signed in again to continue";
    case "session.ended_by_directory": return `Signed out ${name}: ${after.why ?? "the directory no longer knows this account"}`;
    case "sign_in.refused": return `Refused ${after.email || "a sign in"}: ${after.why}`;
    case "sign_in.settings_changed": return `Set screens to lock after ${after.idle_minutes} minutes and sign in to last ${after.session_hours} hours`;
    case "provider.added": return `Set up sign-in with ${name}`;
    case "provider.changed": return `Changed sign-in with ${name}`;
    case "provider.tried": return `Tried sign-in with ${name}`;
    case "provider.on": return `Turned on sign-in with ${name}`;
    case "provider.off": return `Turned off sign-in with ${name}`;
    case "provider.removed": return `Removed sign-in with ${name}`;
    case "group_rule.added": return `Gave a group in ${name} a role`;
    case "group_rule.removed": return `Took a role from a group in ${name}`;
    case "role.added": return `Added the role ${name}`;
    case "role.changed": return `Changed the role ${name}`;
    case "role.removed": return `Deleted the role ${name}`;
    case "connection.saved": return `Set the connection to the database of ${after.source}`;
    case "connection.started": return `Started reading ${after.source}`;
    case "connection.stopped": return `Stopped reading ${after.source}`;
    case "connection.forgotten": return `Removed the connection to ${(e.before as Record<string, unknown> | null)?.source}`;
    case "reader_address.on": return "Asked for one address to read from";
    case "reader_address.off": return "Gave back the address to read from";
    case "team.made": return "Made this organization";
    case "team.closed": return "Closed this organization";
    case "team.opened": return "Opened this organization again";
    case "team.invented": return "Asked for invented people";
    case "team.emptied": return "Took the invented people out";
    case "team.restored": return "Put this organization back to an earlier day";
    case "key.made": return `Added the API key ${name}`;
    case "app.secret_made": return "Made a secret for an app";
    case "app.own_sign_in_saved": return "Set up the club's own sign-in for an app";
    case "app.own_sign_in_removed": return "Removed the club's own sign-in from an app";
    case "member_sign_in.changed": return "Changed how members sign in";
    case "member_provider.added": return `Let members sign in with ${after.name}`;
    case "member_provider.removed": return "Removed an account members signed in with";
    case "key.revoked": return `Turned off the API key ${name}`;
  }
  return undefined;
}

/** The detail under the sentence. */
export function detail(e: Entry): string[] {
  const [before, after] = [(e.before ?? {}) as Record<string, unknown>, (e.after ?? {}) as Record<string, unknown>];
  if (e.action === "staff.invited") return [roles(after.roles)];
  if (e.action === "staff.changed" && "roles" in after) return [`${roles(before.roles)}, now ${roles(after.roles)}`];
  if (e.action === "sign_in.rule_changed") return [`Emergency administrator: ${after.emergency ?? "nobody"}`];
  if (e.action === "role.changed") {
    const [was, now] = [(before.permissions ?? []) as string[], (after.permissions ?? []) as string[]];
    const [more, less] = [now.filter((p) => !was.includes(p)), was.filter((p) => !now.includes(p))];
    return [...(more.length ? [`Can now: ${more.map(right).join(", ")}`] : []), ...(less.length ? [`Can no longer: ${less.map(right).join(", ")}`] : [])];
  }
  return [];
}
