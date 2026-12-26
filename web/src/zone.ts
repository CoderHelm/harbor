import api, { ask, type Schemas, unknown } from "./api";

type Clock = Pick<Schemas["ClubClock"], "moments" | "offsets">;
const clocks = new Map<string, Clock>();

/** Reads the clocks the clubs go by. A browser has rules of its own, and those of an old one may be out of date. */
export async function readClocks() {
  // During an update the server can still be the one that does not say them.
  const all = await ask(api.GET("/v1/clubs/clocks")).catch((e: unknown) => { if (unknown(e)) return []; throw e; });
  for (const c of all) clocks.set(c.time_zone, c);
}

const browsers = (at: number, zone: string) => Date.parse(`${new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "medium", timeZone: zone }).format(at).replace(" ", "T")}Z`) - Math.floor(at / 1000) * 1000;
function offsetAt(at: number, zone: string) {
  const c = clocks.get(zone);
  if (zone === "UTC") return 0;
  if (!c) return browsers(at, zone);
  let low = 0, high = c.moments.length;
  while (low < high) { const middle = (low + high) >> 1; if (c.moments[middle]! * 1000 <= at) low = middle + 1; else high = middle; }
  return c.offsets[low]! * 1000;
}

/** What the clock on the wall shows in a zone, as if it were a moment in UTC. */
export const wall = (at: number, zone: string) => new Date(at + offsetAt(at, zone));

/** The name a zone goes by at a moment, such as EST. Where the browser goes by other rules its name could be wrong, so then it is the hours to GMT. */
export function zoneName(at: number, zone: string) {
  const name = new Intl.DateTimeFormat(undefined, { timeZone: zone, timeZoneName: "short" }).formatToParts(at).find((p) => p.type === "timeZoneName")?.value.replace(/^GMT\+0$/, "GMT") ?? "";
  const minutes = offsetAt(at, zone) / 60_000, left = Math.abs(minutes) % 60;
  if (browsers(at, zone) === minutes * 60_000) return name;
  return minutes ? `GMT${minutes < 0 ? "-" : "+"}${Math.floor(Math.abs(minutes) / 60)}${left ? `:${String(left).padStart(2, "0")}` : ""}` : "GMT";
}

/** The moment that clock shows this, as the server works it out: a time it jumps over moves forward by the jump, and one it shows twice is the first. */
export function momentAt(shown: number, zone: string) {
  const sooner = offsetAt(shown - 86_400_000, zone), later = offsetAt(shown + 86_400_000, zone);
  return shown - (offsetAt(shown - later, zone) === later && offsetAt(shown - sooner, zone) !== sooner ? later : sooner);
}
