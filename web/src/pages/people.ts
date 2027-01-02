import { useQuery } from "@tanstack/react-query";
import api, { ask } from "../api";
import { count } from "../format";

const problems: Record<string, (n: number) => string> = {
  owes: (n) => (n === 1 ? "payer owes money" : "payers owe money"),
  not_billed_yet: (n) => (n === 1 ? "person is not billed yet, because their last payment in the previous system is open" : "people are not billed yet, because their last payment in the previous system is open"),
  no_payment_method: (n) => (n === 1 ? "person has no payment method" : "people have no payment method"),
  nobody_covered: (n) => (n === 1 ? "person pays for a membership nobody is on" : "people pay for a membership nobody is on"),
  no_guardian: (n) => (n === 1 ? "child has nobody to sign for them" : "children have nobody to sign for them"),
  endless_freeze: (n) => (n === 1 ? "person has a freeze with no last day" : "people have a freeze with no last day"),
  not_up_to_date: (n) => (n === 1 ? "person has a membership Harbor couldn't update" : "people have a membership Harbor couldn't update"),
  ending_soon: (n) => (n === 1 ? "person leaves in the next 30 days" : "people leave in the next 30 days"),
};
/** A newer server may count something this page has no words for yet. */
export const known = (code: string) => code in problems;
export const problemOf = (standing: string, n: number) => ({ count: count(n), what: problems[standing]!(n) });

/** Lists of who owes and who has no way to pay are about the money of a club. */
export const aboutMoney = (standing: string) => ["owes", "no_payment_method", "not_billed_yet"].includes(standing);

/** How the clubs stand, and who needs someone at `club` or at all of them. With `scope` everything is only about those clubs. */
export const useOverview = (club = "", enabled = true, scope?: string) => useQuery({ queryKey: ["overview", club, scope], enabled, queryFn: () => ask(api.GET("/v1/overview", { params: { query: { club_id: club || undefined, scope } } })) });
