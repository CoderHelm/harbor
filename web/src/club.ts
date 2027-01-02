import { useQuery } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useRef, useSyncExternalStore } from "react";
import api, { ask, type Schemas, unknown } from "./api";
import { clockIn, date, dayIn, momentIn, todayIn } from "./format";
import { know, wall } from "./zone";

const KEY = "harbor-club";
const LAST = "harbor-club-last";
const hearing = new Set<() => void>();
const listen = (f: () => void) => { hearing.add(f); return () => { hearing.delete(f); }; };
const tell = () => { for (const f of hearing) f(); };
/** The club of an open page that can only show one, while all clubs are chosen. */
let only = "", leave: ((id: string) => void) | undefined;
/** On a page that lists every club whichever is chosen: what choosing one in the bar does there. */
let every: ((id: string) => void) | undefined;

export function choose(id: string) {
  const last = id || localStorage.getItem(KEY);
  if (last) localStorage.setItem(LAST, last);
  if (id) localStorage.setItem(KEY, id); else localStorage.removeItem(KEY);
  tell();
}
/** The club that pages for one club open at while all are chosen. */
export const remember = (id: string) => { localStorage.setItem(LAST, id); tell(); };
/** On a page that shows one club, another one is only for such pages. The rest go on with all clubs. */
const turnTo = (id: string) => { const go = id === only ? undefined : leave; if (localStorage.getItem(KEY)) choose(id); else remember(id); go?.(id); };

/** For a page that can only show one club: the bar says its name for as long as the page is open. A page about one thing of that club says with `other` where another club leads. */
export function useOnly(id: string, other?: (id: string) => void) {
  const go = useRef(other);
  go.current = other;
  useEffect(() => { only = id; leave = (to) => go.current?.(to); tell(); return () => { only = ""; leave = undefined; tell(); }; }, [id]);
}
/** For a page that lists every club, or those of the region, also while one is chosen. The bar says so for as long as it does, and the chosen club stays as it is for the other pages. */
export function useEvery(on: boolean, open: (id: string) => void) {
  const go = useRef(open);
  go.current = open;
  useEffect(() => { if (!on) return; every = (id) => go.current(id); tell(); return () => { every = undefined; tell(); }; }, [on]);
}
/** The club the bar names, and what choosing another one there does. */
export function useShown() {
  const { clubs, club, id, choose: all } = useClub();
  const one = useSyncExternalStore(listen, () => only), wide = useSyncExternalStore(listen, () => every);
  if (wide) return { clubs, one: false, club, id, choose: all, every: wide };
  return { clubs, one: one !== "", club: clubs.find((c) => c.id === one) ?? club, id: one || id, choose: one ? turnTo : all };
}

async function readClocks() {
  // During an update the server can still be the one that does not say them.
  const all = await ask(api.GET("/v1/clubs/clocks")).catch((e: unknown) => { if (unknown(e)) return []; throw e; });
  know(all);
}

/** The clubs, with the clocks they go by, so that no hour of one is written before its clock is known. */
export const useClubList = (asks = true) => useQuery({ queryKey: ["clubs"], queryFn: async () => (await Promise.all([ask(api.GET("/v1/clubs")), readClocks()]))[0], staleTime: 300_000, enabled: asks });

/** The clubs, for the pages inside. A page is not there before they are, since no day or hour of a club is known without its clock. */
export const KnownClubs = createContext<Schemas["Club"][] | undefined>(undefined);
function there(clubs?: Schemas["Club"][]) {
  if (!clubs) throw new Error("A day or an hour of a club is asked for outside of KnownClubs.");
  return clubs;
}

/** The club somebody works in, chosen at the top and kept on this device. `id` is empty for all clubs. Every page shows that club only. `last` is the one chosen before. With `asks` off nothing is fetched, for a page without a sign in. */
export function useClub(asks = true) {
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const clubs = useClubList(asks);
  const club = clubs.data?.find((c) => c.id === kept);
  // One that is gone, or was never this person's, counts as none.
  const before = useSyncExternalStore(listen, () => localStorage.getItem(LAST));
  const last = clubs.data?.find((c) => c.id === before);
  return { clubs: clubs.data ?? [], club, last, id: clubs.data && !club ? "" : kept, choose };
}

/** The zone a moment is told in: that of the club, and never that of this device. Without a club it is the zone where the day begins last, as the server has it, and in a Harbor that has no club yet UTC. */
const zoneAt = (moment: string, clubs: Schemas["Club"][], club?: Schemas["Club"]) =>
  club?.time_zone ?? [...new Set(clubs.map((c) => c.time_zone))].map((zone) => ({ zone, shows: wall(Date.parse(moment), zone).getTime() })).toSorted((a, b) => a.shows - b.shows)[0]?.zone ?? "UTC";
/** The day a moment falls on at a club, or the earliest day at any of them. */
export const dayAt = (moment: string, clubs: Schemas["Club"][], club?: Schemas["Club"]) => dayIn(moment, zoneAt(moment, clubs, club));
/** The day it is at a club, or the earliest at any of them. */
export const todayAt = (clubs: Schemas["Club"][], club?: Schemas["Club"]) => dayAt(new Date().toISOString(), clubs, club);

/** The day it is at the club chosen at the top, or at the one that is named. Empty is every club. A page that has the day already gives it as `known`, and then no club is asked for. */
export function useToday(id?: string, known?: string) {
  const { club } = useClub(known === undefined), clubs = useContext(KnownClubs);
  if (known !== undefined) return known;
  const all = there(clubs);
  return todayAt(all, id === undefined ? club : all.find((c) => c.id === id));
}

/** Tells moments by the clock of the club that is named with them, or of the one chosen at the top. Empty is every club. For what belongs to no club, such as a note about a person, name none. */
export function useClock() {
  const { club } = useClub(), all = there(useContext(KnownClubs));
  const zone = (moment: string, id?: string | null) => zoneAt(moment, all, id === undefined ? club : all.find((c) => c.id === id));
  const day = (moment: string, id?: string | null) => dayIn(moment, zone(moment, id));
  return {
    zone, day, moment: (moment: string, id?: string | null) => momentIn(moment, zone(moment, id)),
    /** The time for a moment of today and the day for an earlier one, so that a column of them can be compared. */
    dayOrTime: (moment: string, id?: string | null) => { const its = zone(moment, id); return dayIn(moment, its) === todayIn(its) ? clockIn(moment, its) : date(dayIn(moment, its)); },
  };
}
/** Gives the day a moment falls on at one club. */
export function useDay(id?: string) {
  const { day } = useClock();
  return (moment: string) => day(moment, id);
}

/** The time zone of a club. Nothing for one that is not in the list, and then its hours are left out. */
export const useZone = (id?: string) => there(useContext(KnownClubs)).find((c) => c.id === id)?.time_zone;
