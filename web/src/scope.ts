import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useSyncExternalStore } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "./api";
import { useClub } from "./club";

type Known = Schemas["Region"];
export type Region = { id: string; name: string; /** The region it lies in. */ inside?: string; /** Its own clubs, and those of the regions inside it. */ clubs: string[]; own: string[] };
type Club = Schemas["Club"];
export type Scope = { kind: "all" | "region" | "club"; id: string; name: string; /** The clubs in it. */ clubs: Club[]; /** For a request: `region:<id>`, `club:<id>`, or nothing for all of them. */ param?: string };

const KEY = "harbor-region";
const hearing = new Set<() => void>();
const listen = (f: () => void) => { hearing.add(f); return () => { hearing.delete(f); }; };
const tell = () => { for (const f of hearing) f(); };
const put = (id: string) => { if (id) localStorage.setItem(KEY, id); else localStorage.removeItem(KEY); tell(); };

/** The server names the clubs of a region without those of the regions inside it. */
export function withInner(regions: Known[]): Region[] {
  const clubsOf = (r: Known): string[] => [...r.clubs, ...regions.filter((x) => x.inside === r.id).flatMap(clubsOf)];
  const names = new Map(regions.map((r) => [r.id, r.name]));
  return regions.map((r) => ({ id: r.id, name: r.name, inside: names.get(r.inside ?? ""), clubs: clubsOf(r), own: r.clubs })).filter((r) => r.clubs.length);
}
/** Somebody with one club has nothing to choose, so nobody asks for the regions then. */
function useRegions(clubs: number) {
  const q = useQuery({ queryKey: ["regions"], queryFn: () => ask(api.GET("/v1/regions")), staleTime: 300_000, enabled: clubs > 1 });
  return { regions: useMemo(() => withInner(q.data ?? []), [q.data]), waits: q.isLoading };
}
/** True while a region is chosen and nobody knows yet what is in it. A page would ask about every club until then. */
export function useRegionWaits(clubs: number) {
  const { waits } = useRegions(clubs);
  return waits && Boolean(localStorage.getItem(KEY)) && !localStorage.getItem("harbor-club");
}

/** How many open pages can show a region. On the others the bar offers none, since choosing one would change nothing there. */
let able = 0;
export function useByRegion(on = true) {
  useEffect(() => { if (!on) return; able += 1; tell(); return () => { able -= 1; tell(); }; }, [on]);
}
export const useShowsRegions = () => useSyncExternalStore(listen, () => able > 0);

/** What somebody works on, chosen at the top and kept on this device: every club, a region or one club. */
export function useScope(): Scope & { regions: Region[]; all: Club[]; choose: (kind: Scope["kind"], id?: string) => void } {
  const { clubs, club, choose } = useClub();
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const { regions } = useRegions(clubs.length);
  const region = club ? undefined : regions.find((r) => r.id === kept);
  const its = {
    regions, all: clubs,
    choose: (kind: Scope["kind"], id = "") => { put(kind === "region" ? id : ""); choose(kind === "club" ? id : ""); },
  };
  if (club) return { kind: "club", id: club.id, name: club.name, clubs: [club], param: `club:${club.id}`, ...its };
  if (region) return { kind: "region", id: region.id, name: region.name, clubs: clubs.filter((c) => region.clubs.includes(c.id)), param: `region:${region.id}`, ...its };
  return { kind: "all", id: "", name: clubs.length === 1 ? clubs[0]!.name : clubs.length ? `All ${clubs.length} clubs` : "All clubs", clubs, ...its };
}

/** A link with "?club=" chooses that club. True until the address is plain again. */
export function useClubAsked() {
  const at = useSearchParams()[0].get("club"), { choose } = useScope();
  useEffect(() => { if (at) choose("club", at); }, [at]);
  return Boolean(at);
}
