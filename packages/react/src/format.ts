import type { Schemas } from "@harborforclubs/client";

const kept = new Map<string, Intl.DateTimeFormat>();

function format(locale: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = locale + JSON.stringify(options);
  let f = kept.get(key);
  if (!f) kept.set(key, (f = new Intl.DateTimeFormat(locale, options)));
  return f;
}

/** What the club's clock shows, as Harbor says it. A Harbor from before it did leaves that to the zones of the browser. */
const there = (at: string, zone: string, local?: string | null): [Date, string] => (local ? [new Date(`${local}:00Z`), "UTC"] : [new Date(at), zone]);

/** Writes days, times and money the way the member's language does. */
export function writer(locale: string, hour12?: boolean) {
  // A day has no zone. Reading and writing it in UTC keeps it the same day everywhere.
  const day = (date: string, options: Intl.DateTimeFormatOptions) => format(locale, { ...options, timeZone: "UTC" }).format(new Date(`${date}T00:00:00Z`));
  const moment = (options: Intl.DateTimeFormatOptions) => (at: string, zone: string, local?: string | null) => {
    const [shown, timeZone] = there(at, zone, local);
    return format(locale, { ...options, timeZone }).format(shown);
  };
  return {
    weekday: (date: string) => day(date, { weekday: "long" }),
    weekdayShort: (date: string) => day(date, { weekday: "short" }),
    dayNumber: (date: string) => day(date, { day: "numeric" }),
    monthName: (date: string) => day(date, { month: "long" }),
    longDay: (date: string) => day(date, { weekday: "long", month: "long", day: "numeric" }),
    day: (date: string) => day(date, { month: "short", day: "numeric", year: "numeric" }),
    month: (date: string) => day(date, { month: "2-digit", year: "2-digit" }),
    time: moment({ hour: "2-digit", minute: "2-digit", hour12 }),
    dayAndTime: moment({ weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", hour12 }),
    shortDay: moment({ month: "short", day: "numeric" }),
    list: (names: string[]) => new Intl.ListFormat(locale, { type: "conjunction" }).format(names),
    money: ({ amount_minor, currency }: Schemas["Money"]) => {
      const f = new Intl.NumberFormat(locale, { style: "currency", currency });
      return f.format(amount_minor / 10 ** (f.resolvedOptions().maximumFractionDigits ?? 2));
    },
  };
}
export type Writer = ReturnType<typeof writer>;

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
