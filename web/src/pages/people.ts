import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../api";
import { count } from "../format";

/** Counted by the server up to this many. */
const MOST = 1000;
export const howMany = (n: number) => (n >= MOST ? `${count(MOST)}+` : count(n));

const problems: Record<string, (n: number) => string> = {
  owes: (n) => (n === 1 ? "person owes money" : "people owe money"),
  not_billed_yet: (n) => (n === 1 ? "person is not billed yet, because their last payment in the previous system is open" : "people are not billed yet, because their last payment in the previous system is open"),
  no_payment_method: (n) => (n === 1 ? "person has no way to pay chosen" : "people have no way to pay chosen"),
  nobody_covered: (n) => (n === 1 ? "person pays for a membership without anyone on it" : "people pay for a membership without anyone on it"),
  no_guardian: (n) => (n === 1 ? "child has nobody who can sign for them" : "children have nobody who can sign for them"),
  endless_freeze: (n) => (n === 1 ? "person has a freeze with no last day" : "people have a freeze with no last day"),
  ending_soon: (n) => (n === 1 ? "person has a membership ending in the next 30 days" : "people have a membership ending in the next 30 days"),
};
/** A newer server may count something this page has no words for yet. */
export const known = (code: string) => code in problems;
export const problemOf = (standing: string, n: number) => `${howMany(n)} ${problems[standing]!(n)}`;

/** How many people match a status, in one club or in all. */
export const counting = (standing: string, club: string) => ({
  queryKey: ["people", "count", standing, club], staleTime: 60_000,
  queryFn: async () => (await ask(api.GET("/v1/people", { params: { query: { standing: standing || undefined, club_id: club || undefined, limit: 1 } } }))).count,
});
export const useCount = (standing: string, club: string) => { const n = useQuery(counting(standing, club)).data; return n === undefined ? undefined : howMany(n); };
/** How the clubs stand, and who needs someone at `club` or at all of them. */
export const useOverview = (club = "") => useQuery({ queryKey: ["overview", club], queryFn: () => ask(api.GET("/v1/overview", { params: { query: { club_id: club || undefined } } })) });
