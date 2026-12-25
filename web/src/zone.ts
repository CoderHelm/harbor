import api, { ask, type Schemas, unknown } from "./api";

type Clock = Pick<Schemas["ClubClock"], "moments" | "offsets">;
const clocks = new Map<string, Clock>();

/** Reads the clocks the clubs go by. A browser has rules of its own, and those of an old one may be out of date. */
export async function readClocks() {
  // During an update the server can still be the one that does not say them.
  const all = await ask(api.GET("/v1/clubs/clocks")).catch((e: unknown) => { if (unknown(e)) return []; throw e; });
  for (const c of all) clocks.set(c.time_zone, c);
}

function offsetAt(at: number, zone: string) {
  const c = clocks.get(zone);
  if (zone === "UTC") return 0;
  if (!c) return Date.parse(`${new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "medium", timeZone: zone }).format(at).replace(" ", "T")}Z`) - Math.floor(at / 1000) * 1000;
  let low = 0, high = c.moments.length;
  while (low < high) { const middle = (low + high) >> 1; if (c.moments[middle]! * 1000 <= at) low = middle + 1; else high = middle; }
  return c.offsets[low]! * 1000;
}

/** What the clock on the wall shows in a zone, as if it were a moment in UTC. */
export const wall = (at: number, zone: string) => new Date(at + offsetAt(at, zone));

/** The moment that clock shows this, as the server works it out: a time it jumps over moves forward by the jump, and one it shows twice is the first. */
export function momentAt(shown: number, zone: string) {
  const sooner = offsetAt(shown - 86_400_000, zone), later = offsetAt(shown + 86_400_000, zone);
  return shown - (offsetAt(shown - later, zone) === later && offsetAt(shown - sooner, zone) !== sooner ? later : sooner);
}
