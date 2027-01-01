import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { count, weekdayDate } from "../../format";
import { useMay } from "../../session";

export type Figure = Schemas["ReportFigure"];
export type Compared = Schemas["ReportCompared"];
export type NumberOf = Schemas["ReportNumber"];
export type Against = "week" | "year";
export const against: Record<Against, string> = { week: "vs last week", year: "vs last year" };

const short = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "UTC" });
export const shortDay = (day: string) => short.format(new Date(`${day}T00:00:00Z`));

const named = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", timeZone: "UTC" });
/** Tue, Dec 22. The year only where it is another one. */
export const dayOfWeek = (day: string, today: string) => (day.slice(0, 4) === today.slice(0, 4) ? named.format(new Date(`${day}T00:00:00Z`)) : weekdayDate(day));

const signed = (n: number, words: string) => `${n > 0 ? "+" : n < 0 ? "\u2212" : ""}${words}`;
const percent = new Intl.NumberFormat(undefined, { style: "percent", minimumFractionDigits: 1, maximumFractionDigits: 1 });
/** How much more or less. A percentage where there is enough to say one, else the difference itself. */
export function change(c: { now: number; before?: number | null; percent?: number | null }): string | undefined {
  if (c.before === null || c.before === undefined) return undefined;
  const by = c.now - c.before;
  return c.percent === null || c.percent === undefined ? signed(by, count(Math.abs(by))) : signed(c.percent, percent.format(Math.abs(c.percent) / 100));
}
/** Why there is nothing to compare. */
export function whyNot(c: Compared): string {
  switch (c.why) {
    case "day_not_over": return "Day not over yet";
    case "closed": return "Closed";
    case "closed_then": return `Closed on ${shortDay(c.on)}`;
    case "no_classes": return "No classes to compare";
    default: return `No data for ${shortDay(c.on)}`;
  }
}

/** The same in a word, beside a number in a table. */
export const whyNotShort = (c: Compared) => (c.why === "closed" || c.why === "closed_then" ? "Closed" : c.why === "day_not_over" ? "" : "No data");

/** How far a club is from what it was, so that 2 and 20 cancellations weigh more than 300 and 318 people in classes. */
export const moved = (figures: Figure[], by: Against) => Math.max(0, ...figures.map((f) => (f[by].before === null || f[by].before === undefined ? 0 : Math.abs(f[by].now - f[by].before) / Math.sqrt(Math.max(1, f[by].before)))));

const whole = new Intl.NumberFormat(undefined, { style: "percent", maximumFractionDigits: 0 });
/** Places that were booked, of all there were. */
export const fill = (f?: Figure) => { const { booked = 0, places = 0 } = f?.also ?? {}; return places ? booked / places : undefined; };
export const share = (n?: number) => (n === undefined ? undefined : whole.format(n));
/** The one in the middle, so that one very full club does not move it. */
export function median(all: (number | undefined)[]) {
  const its = all.filter((n) => n !== undefined).toSorted((a, b) => a - b), half = Math.floor(its.length / 2);
  return its.length ? (its.length % 2 ? its[half]! : (its[half - 1]! + its[half]!) / 2) : undefined;
}

/** The numbers there are for this person. Until the server has said what each one counts, their names already hold the place. */
export function useNumbers(): NumberOf[] {
  const members = useMay("memberships.read"), classes = useMay("schedule.read");
  const q = useQuery({ queryKey: ["reports", "numbers"], queryFn: () => ask(api.GET("/v1/reports")), staleTime: Infinity });
  const one = (code: string, name: string) => ({ code, name, about: "", needs: "", also: [] });
  const [early] = useState(() => [...(members ? [one("joined", "Joined"), one("cancelled", "Cancelled")] : []), ...(classes ? [one("attendance", "Class attendance")] : [])]);
  return q.data ?? early;
}
