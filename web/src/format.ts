const plain = new Intl.NumberFormat();
/** An estimate, to three digits. */
export const rough = (n: number) => { const by = 10 ** Math.max(0, Math.floor(Math.log10(Math.max(1, n))) - 2); return Math.round(n / by) * by; };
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
const dayShort = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "UTC" });
const monthShort = new Intl.DateTimeFormat(undefined, { month: "short", timeZone: "UTC" });
const monthLong = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric", timeZone: "UTC" });
/** A day of the next months. The year is only said when it is another one. */
export const soon = (text: string) => (text.slice(0, 4) === today().slice(0, 4) ? dayShort : dayFormat).format(day(text));
/** Whether a day was within the last twelve months, where month and day alone say which one it was. */
const lately = (text: string, now = today()) => text <= now && text > `${Number(now.slice(0, 4)) - 1}${now.slice(4)}`;
/** A day that is over. The year is only said when it is more than twelve months ago. */
export const past = (text: string) => (lately(text) ? dayShort : dayFormat).format(day(text));
export const month = (text: string, long = false) => (long ? monthLong : monthShort).format(day(text));
const monthAlone = new Intl.DateTimeFormat(undefined, { month: "long", timeZone: "UTC" });
/** A month inside a sentence. The year is only said when it is another one. */
export const monthName = (text: string) => (text.slice(0, 4) === today().slice(0, 4) ? monthAlone : monthLong).format(day(text));

/** The year is left out when it is this one, and no line breaks inside the time. */
function sayMoment(text: string, timeZone?: string, soon = false) {
  const at = new Date(text), year = (d: Date) => d.toLocaleDateString("en", { year: "numeric", timeZone });
  const parts = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit", timeZone, ...(!soon && year(at) !== year(new Date()) && { year: "numeric" }) }).formatToParts(at);
  const time = parts.findIndex((p) => p.type === "hour");
  return parts.map((p, n) => (n > time ? p.value.replace(/\s/g, "\u00a0") : p.value)).join("");
}
/** A moment by the clock of this device: only for what belongs to no single club, such as a key, a sign in or the log of everything that was done. */
export const moment = (text: string) => sayMoment(text);
/** A moment by the clock of a club. */
export const momentIn = (text: string, timeZone: string) => sayMoment(text, timeZone);
/** A moment that is over, by the clock of a club. The year is only said when it is more than twelve months ago. */
export const pastIn = (text: string, timeZone: string) => sayMoment(text, timeZone, lately(dayIn(text, timeZone), todayIn(timeZone)));
/** A time zone in short, such as EST. */
export const zoneName = (text: string, timeZone: string) => new Intl.DateTimeFormat(undefined, { timeZone, timeZoneName: "short" }).formatToParts(new Date(text)).find((p) => p.type === "timeZoneName")?.value.replace(/^GMT\+0$/, "GMT") ?? "";
/** Whether a clock there and the clock of this device say the same. */
export const sameClock = (text: string, timeZone: string) => momentIn(text, timeZone) === moment(text);
/** The same within the next days, which needs no year. */
export const soonIn = (text: string, timeZone: string) => sayMoment(text, timeZone, true);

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
    .replace(/\b(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2})( UTC)?\b/g, at)
    .replace(/\b\d{4}-\d{2}-\d{2}\b/g, date)
    .replace(/(-?\d+(?:\.\d+)?) ([A-Z]{3})\b/g, (_, amount: string, currency: string) => new Intl.NumberFormat(undefined, { style: "currency", currency }).format(Number(amount)));

/** 12125550142 as +1 212 555 0142. Any other shape is shown as stored. */
export const phone = (text: string) => text.replace(/^(\+1)?(\d{3})(\d{3})(\d{4})$/, (_, country, ...parts) => [country, ...parts.slice(0, 3)].filter(Boolean).join(" "));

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
/** The time on this device, such as when a page was brought up to date. */
export const clock = (text: string) => time.format(new Date(text));

/** The day it is on this device. What a club writes or decides goes by `useToday` and `useClock`. */
export const today = () => dayOf(new Date().toISOString());
/** 06:00 as people write it here. */
export const hour = (text: string) => hourOf.format(new Date(`1970-01-01T${text}Z`));
const hourOf = new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone: "UTC" });

/** The day it is by the clock of a club, as 2030-01-31. */
export const todayIn = (timeZone: string) => dayIn(new Date().toISOString(), timeZone);
/** The day a moment falls on by the clock of a club. */
export const dayIn = (moment: string, timeZone: string) => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone }).format(new Date(moment));
/** The day a moment falls on, on this device. */
export const dayOf = (moment: string) => {
  const d = new Date(moment);
  return new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate())).toISOString().slice(0, 10);
};
/** The time at a club, without the day. */
export const clockIn = (text: string, timeZone: string) => new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone }).format(new Date(text));
