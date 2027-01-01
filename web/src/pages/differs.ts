import type { Schemas } from "../api";
import { date, money } from "../format";

type Change = Schemas["ArrivalChange"];

export const cadences: Record<string, string> = { monthly: "a month", yearly: "a year", once: "once" };

const parts: Record<string, string> = { price: "price", cadence: "how often it is paid", later_prices: "later prices", plan: "plan", payer: "payer", people: "people", club: "club", starts_on: "first day", ends_on: "last day", billed_through: "last billed day" };
export const part = (c: Change) => parts[c.what] ?? c.what;
export const Part = (c: Change) => part(c).replace(/^./, (l) => l.toUpperCase());
export const said = (v: string) => cadences[v] ?? v.replace(/\b(\d+)\.(\d\d) ([A-Z]{3})\b/g, (_, whole, cents, currency) => money(Number(whole + cents), currency)).replace(/\b\d{4}-\d\d-\d\d\b/g, (d) => date(d));
/** What was different when somebody answered. */
export const since = (c: Change) => `${part(c)} was ${said(c.before)}`;
