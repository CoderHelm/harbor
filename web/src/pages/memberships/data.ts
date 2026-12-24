import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import api, { ask, onceFor, type Schemas, sure } from "../../api";
import { date, every, money } from "../../format";
import { toast } from "../../ui";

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
/** What a club sells on a day, at the prices that are published for it. */
export const usePlansForSale = (club?: string, on?: string | null) =>
  useQuery({ queryKey: ["plans-for-sale", club, on], queryFn: () => ask(api.GET("/v1/plans-for-sale", { params: { query: { club_id: club!, on: on! } } })), enabled: !!club && !!on, placeholderData: (last, q) => (q?.queryKey[1] === club ? last : undefined) });
export const usePlans = () => useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")), staleTime: 60_000 }).data ?? [];

/** The address of one thing and the version of it that was looked at. */
export const seen = (id: string, version: number) => ({ path: { id }, header: { "If-Match": `"${version}"` } });

/** Everything that shows people or memberships is read again. */
export function useFresh() {
  const client = useQueryClient();
  return () => { for (const key of ["person", "people", "held", "family", "timeline", "coming", "audit", "overview", "increases", "companies", "preview", "plans-for-sale"]) void client.invalidateQueries({ queryKey: [key] }); };
}

export function useUndo() {
  const fresh = useFresh();
  return async (entry: { id: string; version: number }) => {
    await sure(() => api.POST("/v1/membership-changes/{id}/undo", { params: seen(entry.id, entry.version), headers: onceFor(entry.id, entry.version) }));
    fresh();
  };
}

/** Takes back a planned change from a list, and says so. */
export function useTakeBack() {
  const undo = useUndo();
  return async (e: Entry) => {
    try {
      await undo({ id: e.id, version: e.version! });
      toast(`${e.title} on ${date(e.on)} will not happen.`);
    } catch (error) {
      toast(error instanceof Error ? error.message : "That could not be undone.");
    }
  };
}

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
