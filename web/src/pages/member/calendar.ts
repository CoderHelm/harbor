import type { Booking } from "./data";

const stamp = (at: string | number) => new Date(at).toISOString().replace(/[-:]|\.\d{3}/g, "");
const words = (s: string) => s.replace(/[\\;,]/g, "\\$&").replace(/\r?\n/g, "\\n");
/** A line of such a file is at most 75 bytes long, and goes on after a space. */
function fold(line: string) {
  const all: string[] = [];
  let now = "";
  for (const c of line) {
    if (new TextEncoder().encode(now + c).length > 74) { all.push(now); now = ""; }
    now += c;
  }
  return [...all, now].join("\r\n ");
}

/** One class as a file that every calendar reads. */
export const asDate = (b: Pick<Booking, "id" | "name" | "starts_at" | "ends_at">, place: string, now = Date.now()) =>
  ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Harbor//Member//EN", "BEGIN:VEVENT", `UID:${b.id}@harbor`, `DTSTAMP:${stamp(now)}`, `DTSTART:${stamp(b.starts_at)}`, `DTEND:${stamp(b.ends_at)}`,
    `SUMMARY:${words(b.name)}`, ...(place ? [`LOCATION:${words(place)}`] : []), "END:VEVENT", "END:VCALENDAR", ""].map(fold).join("\r\n");

/** Hands the class to the calendar of the phone or the computer. */
export function keepDate(b: Pick<Booking, "id" | "name" | "starts_at" | "ends_at">, place: string) {
  const href = URL.createObjectURL(new Blob([asDate(b, place)], { type: "text/calendar;charset=utf-8" }));
  Object.assign(document.createElement("a"), { href, download: `${b.name.replace(/[^\p{L}\p{N}]+/gu, "-")}.ics` }).click();
  setTimeout(() => URL.revokeObjectURL(href), 60_000);
}
