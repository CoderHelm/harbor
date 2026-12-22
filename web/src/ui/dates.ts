/** Days as text, 2030-01-31. No clock and no time zone comes near them. */
const iso = (d: Date) => d.toISOString().slice(0, 10);
const at = (text: string) => new Date(`${text}T00:00:00Z`);
const real = (y: number, m: number, d: number) => {
  const made = new Date(Date.UTC(y, m - 1, d));
  return y >= 1000 && y < 10_000 && made.getUTCMonth() === m - 1 && made.getUTCDate() === d ? iso(made) : undefined;
};

export const addDays = (text: string, n: number) => { const d = at(text); d.setUTCDate(d.getUTCDate() + n); return iso(d); };
export const weekdayOf = (text: string) => at(text).getUTCDay();
/** January 31 and a month is the last day of February. */
export function addMonths(text: string, n: number) {
  const [y = 0, m = 1, d = 1] = text.split("-").map(Number);
  const last = new Date(Date.UTC(y, m + n, 0));
  return iso(new Date(Date.UTC(last.getUTCFullYear(), last.getUTCMonth(), Math.min(d, last.getUTCDate()))));
}

const names = (language: string | undefined, part: "month" | "weekday") => {
  const format = new Intl.DateTimeFormat(language, { [part]: "long", timeZone: "UTC" });
  // January 4, 1970 was a Sunday.
  return Array.from({ length: part === "month" ? 12 : 7 }, (_, n) => format.format(part === "month" ? Date.UTC(1970, n, 1) : Date.UTC(1970, 0, 4 + n)).toLowerCase());
};
const find = (word: string, part: "month" | "weekday") => {
  if (word.length < 3) return -1;
  const own = names(undefined, part).findIndex((n) => n.startsWith(word));
  return own >= 0 ? own : names("en", part).findIndex((n) => n.startsWith(word));
};
const dayFirst = () => {
  const parts = new Intl.DateTimeFormat(undefined).formatToParts(0).map((p) => p.type);
  return parts.indexOf("day") < parts.indexOf("month");
};

/**
 * What somebody typed as a day: 3 jan, Jan 3 2030, 1/3, 2030-01-03, tomorrow, fri.
 * Without a year it is the next such day, or the last one when `past`.
 */
export function readDate(typed: string, from: string, past = false): string | undefined {
  const text = typed.trim().toLowerCase();
  const near = { today: 0, tomorrow: 1, yesterday: -1 }[text];
  if (near !== undefined) return addDays(from, near);
  const full = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(text);
  if (full) return real(Number(full[1]), Number(full[2]), Number(full[3]));
  const words = text.split(/[\s,./-]+/).filter(Boolean);
  if (words.length === 1) {
    const wanted = find(words[0]!, "weekday");
    if (wanted < 0) return undefined;
    const ahead = (wanted - weekdayOf(from) + 7) % 7;
    return addDays(from, past ? (ahead || 7) - 7 : ahead || 7);
  }
  if (words.length > 3) return undefined;
  const named = words.findIndex((w) => find(w, "month") >= 0);
  const numbers = words.filter((_, n) => n !== named).map((w) => Number(w.replace(/(?<=\d)(st|nd|rd|th)$/, "")));
  if (numbers.some((n) => !Number.isInteger(n))) return undefined;
  let month: number, day: number, year: number | undefined;
  if (named >= 0) [month, day, year] = [find(words[named]!, "month") + 1, numbers[0]!, numbers[1]];
  else {
    const [a, b] = numbers as [number, number];
    [day, month] = dayFirst() ? [a, b] : [b, a];
    // 13/2 can only be read one way.
    if (month > 12 && day <= 12) [day, month] = [month, day];
    year = numbers[2];
  }
  const now = Number(from.slice(0, 4));
  if (year !== undefined && year < 100) year += past && year > now % 100 ? Math.floor(now / 100) * 100 - 100 : Math.floor(now / 100) * 100;
  if (year !== undefined) return real(year, month, day);
  // February 29 may be up to eight years away.
  for (let n = 0; n <= 8; n++) {
    const found = real(now + (past ? -n : n), month, day);
    if (found && (past ? found <= from : found >= from)) return found;
  }
  return undefined;
}
