import { type Booking, dayAt, dayWord, hour, said } from "./data";

/** The time it was before the club moved it. */
export function moved(b: Booking) {
  if (!b.moved_from) return undefined;
  const was = dayAt(b.moved_from, b.time_zone);
  return `New time, it was ${said(was !== dayAt(b.starts_at, b.time_zone) && dayWord(was, b.time_zone), hour(b.moved_from, b.time_zone))}`;
}
