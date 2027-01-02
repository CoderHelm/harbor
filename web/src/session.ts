import { useQuery } from "@tanstack/react-query";
import api, { ask, type Schemas } from "./api";

/** `has` names what only a newer server can do: `bulk` for things done to many rows, `views` for views that are kept. `members` is there where members have pages to open. An older one, or an answer that was kept, says nothing about it. */
export type Session = Omit<Schemas["Session"], "has"> & { has?: string[] };

const KEPT = "harbor-session";
/** The last answer, so that the menu and the page are there before the server has said who this is. It is asked every time, and lets nobody in: without a sign-in every request is refused. */
export function keepSession(session?: Session) {
  if (session) return localStorage.setItem(KEPT, JSON.stringify({ ...session, email: "", proved_until: null }));
  localStorage.removeItem(KEPT);
  // The names somebody chose last go with them.
  for (const key of Object.keys(localStorage)) if (key.startsWith("harbor-recent:")) localStorage.removeItem(key);
}
const kept = (): Session | undefined => { try { return JSON.parse(localStorage.getItem(KEPT) ?? "") as Session; } catch { return undefined; } };

/** Who is signed in, and what they may do where. */
export const useSession = () => useQuery({ queryKey: ["session"], queryFn: (): Promise<Session> => ask(api.GET("/v1/session")), staleTime: 60_000, initialData: kept, initialDataUpdatedAt: 0 });

/** Whether a session may do any of these at any club. It only decides what is shown: the server checks everything again. */
export const may = (session: Session | undefined, any?: string[]) => !any || any.some((p) => session && p in session.permissions);
/** Whether they may do this at every club, for what has no club of its own. */
export const everywhere = (session: Session | undefined, permission: string) => session !== undefined && session.permissions[permission] === null;
/** Whether members have pages here. Where they have none, nothing is shown that would only change those. */
export const toMembers = (session: Session | undefined) => session?.has?.includes("members") ?? false;
/** What they may do, for whoever is signed in. */
export const useEverywhere = (permission: string) => everywhere(useSession().data, permission);
export const useMay = (...any: string[]) => may(useSession().data, any);
/** The same, for whoever is signed in. */
export const useToMembers = () => toMembers(useSession().data);
/** Whether they may take everything out, and not only the lists of the clubs they work at. */
export const takesAll = (session: Session | undefined) => everywhere(session, "export.read") && everywhere(session, "settings.manage");
