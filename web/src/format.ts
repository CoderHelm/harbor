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

const momentFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
export const moment = (text: string) => momentFormat.format(new Date(text));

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

/** Harbor writes days as 2030-01-31 and money as 129.00 USD. People read both the way their own device does. */
export const local = (text: string) =>
  text
    .replace(/\b\d{4}-\d{2}-\d{2}\b/g, date)
    .replace(/(-?\d+(?:\.\d+)?) ([A-Z]{3})\b/g, (_, amount: string, currency: string) => new Intl.NumberFormat(undefined, { style: "currency", currency }).format(Number(amount)));

/** 12125550142 as +1 212 555 0142. Any other shape is shown as stored. */
export const phone = (text: string) => text.replace(/^\+1(\d{3})(\d{3})(\d{4})$/, "+1 $1 $2 $3");

export const every: Record<string, string> = { monthly: "a month", yearly: "a year", once: "once" };
export const size = (bytes: number) => (bytes < 1_000_000 ? `${Math.max(1, Math.round(bytes / 1000))} KB` : `${(bytes / 1_000_000).toFixed(1)} MB`);
