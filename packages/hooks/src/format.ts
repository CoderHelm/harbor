import type { Schemas } from "@harborforclubs/client";

const kept = new Map<string, Intl.DateTimeFormat>();

function format(locale: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = locale + JSON.stringify(options);
  let f = kept.get(key);
  if (!f) kept.set(key, (f = new Intl.DateTimeFormat(locale, options)));
  return f;
}

function shortFits(locale: string): boolean {
  const f = format(locale, { weekday: "short", timeZone: "UTC" });
  return Array.from({ length: 7 }, (_, n) => f.format(n * 86_400_000).length).every((long) => long <= 4);
}

/** Writes days, times and money the way the member's language does. */
export function writer(locale: string, hour12?: boolean) {
  const hourCycle = hour12 === undefined ? undefined : hour12 ? "h12" : "h23";
  // A day has no zone. Reading and writing it in UTC keeps it the same day everywhere.
  const day = (date: string, options: Intl.DateTimeFormatOptions) => format(locale, { ...options, timeZone: "UTC" }).format(new Date(`${date}T00:00:00Z`));
  const halves = format(locale, { hour: "numeric", hourCycle }).resolvedOptions().hour12;
  return {
    weekday: (date: string) => day(date, { weekday: "long" }),
    /** Seven of them fit next to each other on a phone. Some languages have no short names, only a letter for each day. */
    weekdayShort: (date: string) => day(date, { weekday: shortFits(locale) ? "short" : "narrow" }),
    dayNumber: (date: string) => day(date, { day: "numeric" }),
    monthName: (date: string) => day(date, { month: "long" }),
    longDay: (date: string) => day(date, { weekday: "long", month: "long", day: "numeric" }),
    day: (date: string) => day(date, { month: "short", day: "numeric", year: "numeric" }),
    month: (date: string) => day(date, { month: "2-digit", year: "2-digit" }),
    time: (at: string, zone: string) => format(locale, { hour: halves ? "numeric" : "2-digit", minute: "2-digit", hourCycle, timeZone: zone }).format(new Date(at)),
    dayAndTime: (at: string, zone: string) => format(locale, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", hourCycle, timeZone: zone }).format(new Date(at)),
    shortDay: (at: string, zone: string) => format(locale, { month: "short", day: "numeric", timeZone: zone }).format(new Date(at)),
    /** A moment by the clock of whoever reads it, with the day when that was not today. */
    moment: (at: string | number, now = Date.now()) => {
      const then = new Date(at);
      const today = then.toDateString() === new Date(now).toDateString();
      return format(locale, { ...(today ? {} : { month: "short", day: "numeric" }), hour: "numeric", minute: "2-digit", hourCycle }).format(then);
    },
    // Not every phone can write lists.
    list: (names: string[]) => (Intl.ListFormat ? new Intl.ListFormat(locale, { type: "conjunction" }).format(names) : names.join(", ")),
    money: ({ amount_minor, currency }: Schemas["Money"]) => {
      const f = new Intl.NumberFormat(locale, { style: "currency", currency });
      return f.format(amount_minor / 10 ** (f.resolvedOptions().maximumFractionDigits ?? 2));
    },
  };
}
export type Writer = ReturnType<typeof writer>;

/** A language without a country, such as `en`, is written the way it is in the country of the club. */
export function localeFor(locale: string | undefined, country: string | undefined): string {
  if (!locale && !country) return "en-US";
  const language = locale || "en";
  return country && /^[a-z]{2,3}(-[a-z]{4})?$/i.test(language) ? `${language}-${country}` : language;
}

/** What day it is somewhere. */
export function dayIn(zone: string, now = Date.now()): string {
  const parts = format("en-US", { year: "numeric", month: "2-digit", day: "2-digit", timeZone: zone }).formatToParts(now);
  const part = (type: string) => parts.find((p) => p.type === type)?.value ?? "";
  return `${part("year")}-${part("month")}-${part("day")}`;
}

/** The day so many days after this one. */
export function addDays(date: string, days: number): string {
  const at = new Date(`${date}T00:00:00Z`);
  at.setUTCDate(at.getUTCDate() + days);
  return at.toISOString().slice(0, 10);
}

export function yearsSince(birth: string, now = new Date()): number {
  const born = new Date(`${birth}T00:00:00Z`);
  const before = now.getUTCMonth() < born.getUTCMonth() || (now.getUTCMonth() === born.getUTCMonth() && now.getUTCDate() < born.getUTCDate());
  return now.getUTCFullYear() - born.getUTCFullYear() - (before ? 1 : 0);
}

export function minutes(from: string, to: string): number {
  return Math.round((Date.parse(to) - Date.parse(from)) / 60_000);
}

const TO_THE_LEFT = new Set(["ar", "arc", "ckb", "dv", "fa", "he", "ks", "ku", "nqo", "ps", "sd", "syr", "ug", "ur", "yi"]);
/** Which way a language is read. */
export const directionOf = (locale: string): "ltr" | "rtl" => (TO_THE_LEFT.has(locale.split("-")[0]?.toLowerCase() ?? "") ? "rtl" : "ltr");
