import { useQuery } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useRef, useSyncExternalStore } from "react";
import api, { ask, type Schemas } from "./api";
import { todayIn } from "./format";

const KEY = "harbor-club";
const LAST = "harbor-club-last";
const hearing = new Set<() => void>();
const listen = (f: () => void) => { hearing.add(f); return () => { hearing.delete(f); }; };
const tell = () => { for (const f of hearing) f(); };
/** The club of an open page that can only show one, while all clubs are chosen. */
let only = "", leave: ((id: string) => void) | undefined;

export function choose(id: string) {
  const last = id || localStorage.getItem(KEY);
  if (last) localStorage.setItem(LAST, last);
  if (id) localStorage.setItem(KEY, id); else localStorage.removeItem(KEY);
  tell();
}
/** On a page that shows one club, another one is only for such pages. The rest go on with all clubs. */
const turnTo = (id: string) => { const go = id === only ? undefined : leave; if (localStorage.getItem(KEY)) choose(id); else { localStorage.setItem(LAST, id); tell(); } go?.(id); };

/** For a page that can only show one club: the bar says its name for as long as the page is open. A page about one thing of that club says with `other` where another club leads. */
export function useOnly(id: string, other?: (id: string) => void) {
  const go = useRef(other);
  go.current = other;
  useEffect(() => { only = id; leave = (to) => go.current?.(to); tell(); return () => { only = ""; leave = undefined; tell(); }; }, [id]);
}
/** The club the bar names, and what choosing another one there does. */
export function useShown() {
  const { clubs, club, id, choose: all } = useClub();
  const one = useSyncExternalStore(listen, () => only);
  return { clubs, one: one !== "", club: clubs.find((c) => c.id === one) ?? club, id: one || id, choose: one ? turnTo : all };
}

export const useClubList = (asks = true) => useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000, enabled: asks });

/** The clubs, for the pages inside. A page is not there before they are, since no day or hour of a club is known without its clock. */
export const KnownClubs = createContext<Schemas["Club"][] | undefined>(undefined);
const useKnown = () => inside(useContext(KnownClubs));
function inside(clubs?: Schemas["Club"][]) {
  if (!clubs) throw new Error("A day or an hour of a club is asked for outside of KnownClubs.");
  return clubs;
}

/** The club somebody works in, chosen at the top and kept on this device. `id` is empty for all clubs. Every page shows that club only. `last` is the one chosen before. With `asks` off nothing is fetched, for a page without a sign-in. */
export function useClub(asks = true) {
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const clubs = useClubList(asks);
  const club = clubs.data?.find((c) => c.id === kept);
  // One that is gone, or was never this person's, counts as none.
  const before = useSyncExternalStore(listen, () => localStorage.getItem(LAST));
  const last = clubs.data?.find((c) => c.id === before);
  return { clubs: clubs.data ?? [], club, last, id: clubs.data && !club ? "" : kept, choose };
}

/** The day it is at a club, by its own clock and never by the clock of this device. Without one it is the earliest day at any of them, as the server has it, and in a Harbor that has no club yet the day in UTC. */
export const todayAt = (clubs: Schemas["Club"][], club?: Schemas["Club"]) => (club ? todayIn(club.time_zone) : clubs.map((c) => todayIn(c.time_zone)).toSorted()[0] ?? todayIn("UTC"));

/** The day it is at the club chosen at the top, or at the one that is named. Empty is every club. With `asks` off nothing is fetched and no club is needed, for a page without a sign-in that was given its day. */
export function useToday(id?: string, asks = true) {
  const { club } = useClub(asks), known = useContext(KnownClubs), clubs = asks ? inside(known) : known ?? [];
  return todayAt(clubs, id === undefined ? club : clubs.find((c) => c.id === id));
}

/** The time zone of a club. Nothing for one that is not in the list, and then its hours are left out. */
export const useZone = (id?: string) => useKnown().find((c) => c.id === id)?.time_zone;
