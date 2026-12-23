const plain = new Intl.NumberFormat();
export const count = (n: number) => plain.format(n);
export const many = (n: number, one: string, more = `${one}s`) => `${count(n)} ${n === 1 ? one : more}`;

export function money(minor: number, currency: string, whole = false) {
  const digits = new Intl.NumberFormat(undefined, { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
  return new Intl.NumberFormat(undefined, { style: "currency", currency, ...(whole ? { maximumFractionDigits: 0 } : {}) }).format(minor / 10 ** digits);
}

/** A business date such as 2030-01-31 is a day and not a moment, so no time zone may move it. */
const day = (text: string) => new Date(`${text}T00:00:00Z`);
const dayFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });
export const date = (text: string) => dayFormat.format(day(text));
const monthShort = new Intl.DateTimeFormat(undefined, { month: "short", timeZone: "UTC" });
const monthLong = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric", timeZone: "UTC" });
export const month = (text: string, long = false) => (long ? monthLong : monthShort).format(day(text));

/** A moment by the clock of a club, or of this device without one. The year is left out when it is this one, and no line breaks inside the time. */
export function moment(text: string, timeZone?: string) {
  const at = new Date(text), year = (d: Date) => d.toLocaleDateString("en", { year: "numeric", timeZone });
  const parts = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit", timeZone, ...(year(at) !== year(new Date()) && { year: "numeric" }) }).formatToParts(at);
  const time = parts.findIndex((p) => p.type === "hour");
  return parts.map((p, n) => (n > time ? p.value.replace(/\s/g, "\u00a0") : p.value)).join("");
}

const formats = new Map<string, Intl.DateTimeFormat>();
function inZone(zone: string | undefined, options: Intl.DateTimeFormatOptions) {
  const key = `${zone} ${Object.keys(options)}`;
  if (!formats.has(key)) formats.set(key, new Intl.DateTimeFormat(undefined, { ...options, timeZone: zone }));
  return formats.get(key)!;
}
/** The day a moment is on where a club is, as 2030-01-31. */
export function dayIn(text: string, zone?: string | null) {
  const parts = Object.fromEntries(inZone(zone ?? undefined, { calendar: "gregory", numberingSystem: "latn", year: "numeric", month: "2-digit", day: "2-digit" }).formatToParts(new Date(text)).map((p) => [p.type, p.value]));
  return `${parts.year}-${parts.month}-${parts.day}`;
}
/** Today, Yesterday, or the day of the week and its date. */
export function dayWord(day: string, zone?: string | null) {
  const ago = (days: number) => dayIn(new Date(Date.now() - days * 86_400_000).toISOString(), zone);
  return day === ago(0) ? "Today" : day === ago(1) ? "Yesterday" : weekdayDate(day);
}
/** The date and the time of a moment by the clock of this zone. Today has no date, nor has `said`, a day that stands above it already. */
export function stamp(text: string, zone: string, said?: string) {
  const at = new Date(text), known = dayIn(text, zone) === (said ?? dayIn(new Date().toISOString(), zone));
  return { day: known ? undefined : inZone(zone, { year: "numeric", month: "short", day: "numeric" }).format(at), time: inZone(zone, { hour: "numeric", minute: "2-digit" }).format(at) };
}
/** What people call the clock of a zone in summer and winter, such as ET. One without such a name has its short one, such as UTC. */
export function zoneName(zone: string) {
  const name = (timeZoneName: "short" | "shortGeneric") => new Intl.DateTimeFormat(undefined, { timeZone: zone, timeZoneName }).formatToParts(new Date()).find((p) => p.type === "timeZoneName")?.value ?? zone;
  const all = name("shortGeneric");
  return all.startsWith("GMT") ? name("short") : all;
}

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
export function ago(text: string) {
  const seconds = (new Date(text).getTime() - Date.now()) / 1000;
  const size = Math.abs(seconds);
  if (size < 45) return "just now";
  if (size < 3600) return relative.format(Math.round(seconds / 60), "minute");
  if (size < 86_400) return relative.format(Math.round(seconds / 3600), "hour");
  if (size < 14 * 86_400) return relative.format(Math.round(seconds / 86_400), "day");
  return dayFormat.format(new Date(text));
}

export function age(born: string) {
  const [y = 0, m = 1, d = 1] = born.split("-").map(Number);
  const now = new Date();
  const had = now.getMonth() + 1 > m || (now.getMonth() + 1 === m && now.getDate() >= d);
  return now.getFullYear() - y - (had ? 0 : 1);
}

const utcTime = new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone: "UTC" });
const yearOf = (text: string) => text.slice(0, 4);
const dayAndMonth = (year: boolean) => new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: year ? "numeric" : undefined, timeZone: "UTC" });
/** Two days as Dec 29 to 31. The year is there when the first of them is not in `year`. */
export function span(from: string, to: string, year: string) {
  const say = dayAndMonth(yearOf(from) !== year);
  if (from === to) return say.format(day(from));
  if (yearOf(from) !== yearOf(to)) return `${say.format(day(from))} to ${say.format(day(to))}`;
  return say.formatRange(day(from), day(to)).replace(/\s*[\u2012-\u2015]\s*/, " to ");
}

/** A difference with its sign, also when it is more. */
export const difference = (minor: number, currency: string) => `${minor > 0 ? "+" : minor < 0 ? "\u2212" : ""}${money(Math.abs(minor), currency)}`;

/** 2030-01-31 14:59 is by the clock of the club, and with UTC behind it a moment for the clock of this device. */
function at(_: string, on: string, time: string, utc?: string) {
  const year = yearOf(on) === today().slice(0, 4) ? undefined : "numeric";
  return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year, hour: "numeric", minute: "2-digit", timeZone: utc ? undefined : "UTC" }).format(new Date(`${on}T${time}:00Z`));
}

/** Harbor writes days as 2030-01-31, times as 2030-01-31 14:59 and money as 129.00 USD. People read them the way their own device does. */
export const local = (text: string) =>
  text
    .replace(/\b(\d{4}-\d{2}-\d{2}) at (\d{2}:\d{2})\b/g, (_, on: string, at: string) => `${date(on)} at ${utcTime.format(new Date(`${on}T${at}:00Z`))}`)
    .replace(/\b(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2})( UTC)?\b/g, at)
    .replace(/\b\d{4}-\d{2}-\d{2}\b/g, date)
    .replace(/(-?\d+(?:\.\d+)?) ([A-Z]{3})\b/g, (_, amount: string, currency: string) => new Intl.NumberFormat(undefined, { style: "currency", currency }).format(Number(amount)));

/** 12125550142 as +1 212 555 0142. Any other shape is shown as stored. */
export const phone = (text: string) => text.replace(/^\+1(\d{3})(\d{3})(\d{4})$/, "+1 $1 $2 $3");

export const every: Record<string, string> = { monthly: "a month", yearly: "a year", once: "once" };
export const size = (bytes: number) => (bytes < 1_000_000 ? `${Math.max(1, Math.round(bytes / 1000))} KB` : `${(bytes / 1_000_000).toFixed(1)} MB`);

export const decimals = (currency: string) => new Intl.NumberFormat(undefined, { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
/** A sum as it is typed: no sign, always all its decimals. */
export const plainMoney = (minor: number, currency: string) => new Intl.NumberFormat(undefined, { minimumFractionDigits: decimals(currency), maximumFractionDigits: decimals(currency) }).format(minor / 10 ** decimals(currency));

/** 1,234.5 or 1.234,50 or 1234 in minor units. The last mark is the decimal one when no more digits follow it than the currency has. */
export function readMoney(text: string, currency: string): number | null {
  const digits = decimals(currency), t = text.replace(/\s/g, "");
  if (!/\d/.test(t)) return null;
  const mark = Math.max(t.lastIndexOf("."), t.lastIndexOf(","));
  const after = mark < 0 ? "" : t.slice(mark + 1);
  const split = mark >= 0 && digits > 0 && after.length <= digits;
  const whole = (split ? t.slice(0, mark) : t).replace(/\D/g, "") || "0";
  const minor = Number(whole + (split ? after : "").padEnd(digits, "0"));
  return Number.isSafeInteger(minor) ? minor : null;
}

/** How long something takes: 45 min, and 6 h 30 min for a whole day. */
export const length = (minutes: number) => (minutes < 120 ? `${minutes} min` : [`${Math.floor(minutes / 60)} h`, minutes % 60 && `${minutes % 60} min`].filter(Boolean).join(" "));

const weekday = new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" });
export const weekdayDate = (text: string) => `${weekday.format(day(text))}, ${date(text)}`;
const time = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
export const clock = (text: string) => time.format(new Date(text));

/** Today as 2030-01-31, in a club's time zone, or without one where this device is. */
/** The day it is in a time zone, or on this device. What a club writes or decides goes by `useToday`. */
export const today = (timeZone?: string) => (timeZone ? new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone }).format(new Date()) : dayOf(new Date().toISOString()));
/** The day a moment falls on, on this device. */
export const dayOf = (moment: string) => {
  const d = new Date(moment);
  return new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate())).toISOString().slice(0, 10);
};
