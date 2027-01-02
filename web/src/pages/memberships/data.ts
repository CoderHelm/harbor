import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import api, { ask, onceFor, type Schemas, sure } from "../../api";
import { date, every, many, money } from "../../format";

export type Held = Schemas["HeldMembership"];
export type Entry = Schemas["MembershipEntry"];
export type Wanted = Schemas["Wanted"];
export type Outlook = Schemas["Outlook"];
export type PlanForSale = Schemas["PlanForSale"];
export type PlanPrice = Schemas["PlanPrice"];

const path = (id: string) => ({ params: { path: { id } } });
export const useHeld = (id: string) => useQuery({ queryKey: ["held", id], queryFn: () => ask(api.GET("/v1/people/{id}/memberships", path(id))) });
export const useFamily = (id: string) => useQuery({ queryKey: ["family", id], queryFn: () => ask(api.GET("/v1/people/{id}/family", path(id))), enabled: id !== "" });
export const useTimeline = (id: string) => useQuery({ queryKey: ["timeline", id], queryFn: () => ask(api.GET("/v1/people/{id}/timeline", path(id))) });
export const useChoices = () => useQuery({ queryKey: ["choices"], queryFn: () => ask(api.GET("/v1/membership-choices")), staleTime: 300_000 }).data;
type Terms = { commitment_months?: number | null; at_clubs?: { clubs: string[]; commitment_months?: number | null }[] };
/** The shortest stay of a plan, at a club where that is another one. */
export const committed = (p: Terms, club?: string) => {
  const months = p.at_clubs?.find((t) => club && t.clubs.includes(club))?.commitment_months ?? p.commitment_months;
  return months ? `${many(months, "month")} commitment` : "no commitment";
};
/** What a club sells on a day, at the prices that are published for it. */
export const usePlansForSale = (club?: string, on?: string | null) =>
  useQuery({ queryKey: ["plans-for-sale", club, on], queryFn: () => ask(api.GET("/v1/plans-for-sale", { params: { query: { club_id: club!, on: on! } } })), enabled: !!club && !!on, placeholderData: (last, q) => (q?.queryKey[1] === club ? last : undefined) });
const usePlanList = () => useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")), staleTime: 60_000 });
export const usePlans = () => usePlanList().data ?? [];
/** They are still on their way, so nobody knows yet how many there are. */
export const usePlansWait = () => usePlanList().isPending;

/** The address of one thing and the version of it that was looked at. */
export const seen = (id: string, version: number) => ({ path: { id }, header: { "If-Match": `"${version}"` } });

/** Everything that shows people or memberships is read again. */
export function useFresh() {
  const client = useQueryClient();
  return () => { for (const key of ["person", "people", "held", "family", "timeline", "coming", "audit", "overview", "increases", "companies", "preview", "list", "exceptions", "plans-for-sale"]) void client.invalidateQueries({ queryKey: [key] }); };
}

export function useUndo() {
  const fresh = useFresh();
  return async (entry: { id: string; version: number }) => {
    await sure(() => api.POST("/v1/membership-changes/{id}/undo", { params: seen(entry.id, entry.version), headers: onceFor(entry.id, entry.version) }));
    fresh();
  };
}

/** What a change is called, everywhere it is said that it happens. */
export const changeNames: Record<string, string> = {
  freeze: "Freeze", unfreeze: "End of freeze", free_days: "Free days", change_plan: "Plan change", price: "Price change", transfer_club: "Club move", cancel: "Leaving", buy_out: "Leaving early", extend: "New last day",
  transfer_person: "New holder", change_payer: "New payer", add_person: "Person joins", remove_person: "Person leaves", add_addon: "Extra starts", end_addon: "Extra ends", start_share: "Company pays", end_share: "Company stops paying",
};
export const nameOf = (e: { kind: string; title: string }) => changeNames[e.kind] ?? e.title;

/** What was typed last, once it has been still for a moment. */
export function useSettled<T>(value: T, wait = 250): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => { const t = setTimeout(() => setSettled(value), wait); return () => clearTimeout(t); }, [value, wait]);
  return settled;
}

export const price = (minor: number, currency: string, cadence: string) => (minor === 0 ? "Nothing to pay" : `${money(minor, currency)} ${every[cadence] ?? ""}`.trim());
/** What is paid at first, and until when, before the price that stays. */
export const atFirst = (p: PlanPrice, cadence: string) => p.at_first.map((f) => `${price(f.price_minor, p.currency, cadence)} until ${date(f.until)}`);
export const holds = (r: { from: string; to?: string | null }, day: string) => r.from <= day && (!r.to || r.to >= day);
export const covered = (m: Held) => m.people.filter((p) => holds(p, m.today < m.starts_on ? m.starts_on : m.today));
export const list = new Intl.ListFormat(undefined, { type: "conjunction" });

/** What it takes to take a planned change back: the same as to make it. */
export const rightToUndo = (kind: string) => (["freeze", "unfreeze"].includes(kind) ? "memberships.sell" : "memberships.write");
