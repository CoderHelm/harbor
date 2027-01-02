import { wall as shown } from "../../zone.ts";

/** Of what the clock shows, which is written as if it were UTC. */
const cut = (how: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(undefined, { ...how, timeZone: "UTC" });
/** 6:00 PM by the clock of the club, wherever the reader is. */
export const hour = (at: string, zone: string) => cut({ hour: "numeric", minute: "2-digit" }).format(shown(Date.parse(at), zone));
/** The same in two parts, so that the second can be written small. It is empty where nobody says AM and PM. */
export function clock(at: string, zone: string) {
  const parts = cut({ hour: "numeric", minute: "2-digit" }).formatToParts(shown(Date.parse(at), zone)), half = parts.find((p) => p.type === "dayPeriod")?.value ?? "";
  return { time: parts.filter((p) => p.type !== "dayPeriod").map((p) => p.value).join("").trim(), half };
}
/** 6:30 to 7:30 AM, or 11:30 AM to 12:30 PM. */
export function span(b: { starts_at: string; ends_at: string }, zone: string) {
  const [from, to] = [clock(b.starts_at, zone), clock(b.ends_at, zone)];
  return `${from.half === to.half ? from.time : hour(b.starts_at, zone)} to ${hour(b.ends_at, zone)}`;
}
/** 18:30, as the club writes its hours, the way the reader writes a time. */
export const wall = (time: string) => hour(`2000-01-01T${time.slice(0, 5)}:00Z`, "UTC");
/** The hour of the day there, 0 to 23. */
export const hourThere = (at: string | number, zone: string) => shown(new Date(at).getTime(), zone).getUTCHours();
/** The time there, as 18:30. */
export const wallNow = (now: number, zone: string) => shown(now, zone).toISOString().slice(11, 16);
/** The day it is there, as 2030-01-31. */
export const dayAt = (at: string | number | Date, zone: string) => shown(new Date(at).getTime(), zone).toISOString().slice(0, 10);
export const minutes = (b: { starts_at: string; ends_at: string }) => Math.round((Date.parse(b.ends_at) - Date.parse(b.starts_at)) / 60_000);
const utc = (day: string) => new Date(`${day}T00:00:00Z`);
export const next = (day: string, by: number) => new Date(utc(day).getTime() + by * 86_400_000).toISOString().slice(0, 10);
export const weekday = (day: string) => cut({ weekday: "short" }).format(utc(day));
const fullDay = (day: string) => cut({ weekday: "long" }).format(utc(day));
/** A day is never broken over two lines. */
export const whole = (text: string) => text.replaceAll(" ", "\u00a0");
export const longDay = (day: string) => whole(cut({ month: "long", day: "numeric" }).format(utc(day)));
/** Jan 18 */
export const dayMonth = (day: string) => whole(cut({ month: "short", day: "numeric" }).format(utc(day)));
/** Today, Tomorrow, or Friday, January 18. */
export function dayWord(day: string, zone: string) {
  const now = dayAt(new Date(), zone);
  return day === now ? "Today" : day === next(now, 1) ? "Tomorrow" : `${fullDay(day)}, ${longDay(day)}`;
}
/** The same without the date, for the week ahead. */
export function shortDay(day: string, zone: string) {
  const now = dayAt(new Date(), zone);
  return day > next(now, 1) && day < next(now, 7) ? fullDay(day) : dayWord(day, zone);
}
/** The end of something, as it follows the word "until". Midnight belongs to the day that ends with it, or it reads as if it were over. */
export function until(at: string, zone: string) {
  const day = dayAt(at, zone), now = dayAt(new Date(), zone), ends = wallNow(Date.parse(at), zone) === "00:00", last = ends ? next(day, -1) : day;
  const word = last === now ? "today" : last === next(now, 1) ? "tomorrow" : shortDay(last, zone);
  if (ends) return last === now ? "midnight tonight" : `the end of ${word}`;
  return last <= next(now, 1) ? `${hour(at, zone)} ${word}` : `${word}, ${hour(at, zone)}`;
}
