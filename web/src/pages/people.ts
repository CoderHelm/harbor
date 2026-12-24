import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../api";
import { count } from "../format";

const problems: Record<string, (n: number) => string> = {
  owes: (n) => (n === 1 ? "person owes money" : "people owe money"),
  no_payment_method: (n) => (n === 1 ? "person has no way to pay chosen" : "people have no way to pay chosen"),
  nobody_covered: (n) => (n === 1 ? "person pays for a membership nobody is on" : "people pay for a membership nobody is on"),
  no_guardian: (n) => (n === 1 ? "child has nobody to sign for them" : "children have nobody to sign for them"),
  endless_freeze: (n) => (n === 1 ? "person has a freeze with no last day" : "people have a freeze with no last day"),
  ending_soon: (n) => (n === 1 ? "person leaves in the next 30 days" : "people leave in the next 30 days"),
};
/** A newer server may count something this page has no words for yet. */
export const known = (code: string) => code in problems;
export const problemOf = (standing: string, n: number) => ({ count: count(n), what: problems[standing]!(n) });

/** How the clubs stand, and who needs someone at `club` or at all of them. */
export const useOverview = (club = "") => useQuery({ queryKey: ["overview", club], queryFn: () => ask(api.GET("/v1/overview", { params: { query: { club_id: club || undefined } } })) });
