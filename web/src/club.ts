import { useQuery } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import api, { ask, type Schemas } from "./api";
import { today } from "./format";

const KEY = "harbor-club";
const LAST = "harbor-club-last";
const hearing = new Set<() => void>();
const listen = (f: () => void) => { hearing.add(f); return () => { hearing.delete(f); }; };

function choose(id: string) {
  const last = id || localStorage.getItem(KEY);
  if (last) localStorage.setItem(LAST, last);
  if (id) localStorage.setItem(KEY, id); else localStorage.removeItem(KEY);
  for (const f of hearing) f();
}

/** The club somebody works in, chosen at the top and kept on this device. `id` is empty for all clubs. Every page shows that club only. `last` is the one chosen before. With `asks` off nothing is fetched, for a page without a sign-in. */
export function useClub(asks = true) {
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000, enabled: asks });
  const club = clubs.data?.find((c) => c.id === kept);
  // One that is gone, or was never this person's, counts as none.
  const last = clubs.data?.find((c) => c.id === localStorage.getItem(LAST));
  return { clubs: clubs.data ?? [], club, last, id: clubs.data && !club ? "" : kept, choose };
}

/** The day it is at a club, by its own clock and never by the clock of this device. Without one it is the earliest day at any of them, as the server has it. */
export const todayAt = (clubs: Schemas["Club"][], club?: Schemas["Club"]) => today(club ? club.time_zone : clubs.toSorted((a, b) => today(a.time_zone).localeCompare(today(b.time_zone)))[0]?.time_zone);

/** The day it is at the club chosen at the top, or at the one that is named. Empty is every club. */
export function useToday(id?: string, asks = true) {
  const { clubs, club } = useClub(asks);
  return todayAt(clubs, id === undefined ? club : clubs.find((c) => c.id === id));
}
