import { useQuery } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import api, { ask } from "./api";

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

/** The club somebody works in, chosen at the top and kept on this device. `id` is empty for all clubs. Every page shows that club only. `last` is the one chosen before. */
export function useClub() {
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
  const club = clubs.data?.find((c) => c.id === kept);
  // One that is gone, or was never this person's, counts as none.
  const last = clubs.data?.find((c) => c.id === localStorage.getItem(LAST));
  return { clubs: clubs.data ?? [], club, last, id: clubs.data && !club ? "" : kept, choose };
}
