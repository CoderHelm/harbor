import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useSyncExternalStore } from "react";
import api, { ask } from "./api";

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

/** The club somebody works in, chosen at the top and kept on this device. `id` is empty for all clubs. Every page shows that club only. `last` is the one chosen before. */
export function useClub() {
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")), staleTime: 300_000 });
  const club = clubs.data?.find((c) => c.id === kept);
  // One that is gone, or was never this person's, counts as none.
  const before = useSyncExternalStore(listen, () => localStorage.getItem(LAST));
  const last = clubs.data?.find((c) => c.id === before);
  return { clubs: clubs.data ?? [], club, last, id: clubs.data && !club ? "" : kept, choose };
}
