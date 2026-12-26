import { useQuery } from "@tanstack/react-query";
import { useEffect, useSyncExternalStore } from "react";
import { useSearchParams } from "react-router";
import { read, type Schemas } from "./api";
import { useClub } from "./club";

export type Region = { id: string; name: string; clubs: string[] };
type Club = Schemas["Club"];
export type Scope = { kind: "all" | "region" | "club"; id: string; name: string; /** The clubs in it. */ clubs: Club[]; /** For a request: `region:<id>`, `club:<id>`, or nothing for all of them. */ param?: string };

const KEY = "harbor-region";
const hearing = new Set<() => void>();
const listen = (f: () => void) => { hearing.add(f); return () => { hearing.delete(f); }; };
const put = (id: string) => { if (id) localStorage.setItem(KEY, id); else localStorage.removeItem(KEY); for (const f of hearing) f(); };

/** Clubs in groups. The server has none yet, so nobody asks for them. */
export const regionsQuery = { queryKey: ["regions"], queryFn: () => read<Region[]>("/v1/regions"), staleTime: 300_000, enabled: false } as const;

/** What somebody works on, chosen at the top and kept on this device: every club, a region or one club. */
export function useScope(): Scope & { regions: Region[]; all: Club[]; choose: (kind: Scope["kind"], id?: string) => void } {
  const { clubs, club, choose } = useClub();
  const kept = useSyncExternalStore(listen, () => localStorage.getItem(KEY) ?? "");
  const regions = useQuery(regionsQuery).data ?? [];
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
