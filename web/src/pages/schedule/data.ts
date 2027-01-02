import { type QueryClient, queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import { useMemo, useSyncExternalStore } from "react";
import api, { ask as plainAsk, Failure, type Schemas } from "../../api";
import { useKept } from "../../kept";
import { useClub, useOnly } from "../../club";
import { local } from "../../format";
import { toast } from "../../ui";
import { type Around, RoomNames, sayTime, type Session, type Timetable } from "./plan";

/** What the server says about a day and a time, written the way this device writes them. */
export const inWords = (text: string) => local(text).replace(/\b([01]\d|2[0-3]):[0-5]\d\b/g, sayTime);
export const ask: typeof plainAsk = (request) => plainAsk(request).catch((e: unknown) => {
  if (e instanceof Failure) e.message = inWords(e.message);
  throw e;
});

export type Key = { "idempotency-key": string };
export type Setup = Schemas["ScheduleSetup"];
export type Place = Schemas["Place"];
export type Instructor = Schemas["Instructor"];

/** A schedule is always of one club. With none chosen at the top it is the last one used, or else the one with the most classes today. */
export function useOneClub(/** Opened at this one when none is chosen. */ first?: string, other?: (id: string) => void) {
  const its = useFirstClub(first);
  useOnly(its.id, other);
  return its;
}

/** The same for a form that has its own choice of club, on a page about all of them. */
export function useFirstClub(first?: string) {
  const client = useQueryClient();
  const { clubs, club, last: before } = useClub(), last = clubs.find((c) => c.id === first) ?? before;
  const asks = !club && !last && clubs.length > 1;
  // Asked once, so that nobody is moved to another club while they work.
  const busiest = useQuery({ queryKey: ["busiest-club"], enabled: asks, staleTime: Infinity, queryFn: async () => (await client.fetchQuery(setupQuery)).busiest_club_id ?? null });
  const one = club ?? last ?? (asks && busiest.isPending ? undefined : (clubs.find((c) => c.id === busiest.data) ?? clubs[0]));
  return { clubs, club: one, id: one?.id ?? "" };
}

const narrow = window.matchMedia("(max-width: 820px)");
const watch = (changed: () => void) => { narrow.addEventListener("change", changed); return () => narrow.removeEventListener("change", changed); };
/** A phone shows a week as a list, since seven columns do not fit. */
export const useNarrow = () => useSyncExternalStore(watch, () => narrow.matches);

const slow = 60_000;
/** During an update the server of before does not say how long a room is kept free around something. Without a number nothing would be in the way of anything. */
export const kept = <T extends Around>(x: T): T => ({ ...x, setup_minutes: (x as Partial<T>).setup_minutes ?? 0, turnover_minutes: (x as Partial<T>).turnover_minutes ?? 0 });
export const askSpan = async (club: string, from: string, to: string): Promise<Timetable> => {
  const t = await ask(api.GET("/v1/schedule", { params: { query: { club_id: club, from, to } } }));
  return { ...t, sessions: t.sessions.map(kept), holds: t.holds.map(kept) };
};
const askSetup = async () => {
  const s = await ask(api.GET("/v1/schedule/setup"));
  return { ...s, spaces: s.spaces.map((r) => ({ ...r, setup_minutes: (r as Partial<typeof r>).setup_minutes ?? 0, clearing_minutes: (r as Partial<typeof r>).clearing_minutes ?? 0 })) };
};
const setupQuery = queryOptions({ queryKey: ["schedule", "setup"], queryFn: askSetup, staleTime: slow });
export const useSetup = () => useQuery(setupQuery);
export const useInstructors = () => useQuery({ queryKey: ["schedule", "instructors"], queryFn: () => ask(api.GET("/v1/instructors")), staleTime: slow });
export const spanKey = (club: string, from: string, to: string) => ["schedule", "span", club, from, to];
export const useSpan = (club: string, from: string, to: string) =>
  useQuery({ queryKey: spanKey(club, from, to), queryFn: () => askSpan(club, from, to), enabled: club !== "", placeholderData: (before) => (before?.club_id === club ? before : undefined) });

/** An address that the server of before does not know. It says so in the words of a record that is gone. */
export const notYet = (e: unknown) => e instanceof Failure && (e.status === 404 || e.status === 405);
/** The closures of a club that are not over. The server of before, which answers during an update, has none. */
export const useClosures = (club: string) =>
  useQuery({ queryKey: ["schedule", "closures", club], enabled: club !== "", queryFn: () => ask(api.GET("/v1/schedule/closures", { params: { query: { club_id: club } } })).catch((e: unknown) => { if (notYet(e)) return []; throw e; }) });

/** The rooms, coaches and activities of one club, and the names of all of them. */
export function useLists(club: string) {
  const setup = useSetup(), all = useInstructors();
  return useMemo(() => {
    const spaces = (setup.data?.spaces ?? []).filter((s) => s.club_id === club);
    return {
      ready: Boolean(setup.data && all.data), error: setup.error ?? all.error, setup: setup.data,
      again: () => { void setup.refetch(); void all.refetch(); },
      spaces: spaces.filter((s) => s.state === "open"),
      rooms: new RoomNames(spaces, new Map((setup.data?.activities ?? []).map((a) => [a.id, a.clubs.find((c) => c.club_id === club)?.turnover_minutes ?? a.turnover_minutes]))),
      groups: new Map((setup.data?.groups ?? []).map((g) => [g.id, g.name])),
      coaches: (all.data ?? []).filter((i) => i.state === "active" && i.club_ids.includes(club)),
      activities: (setup.data?.activities ?? []).filter((a) => a.state === "offered" && (!a.club_id || a.club_id === club) && !a.clubs.some((c) => c.club_id === club && !c.offered)),
    };
  }, [setup.data, setup.error, all.data, all.error, club]);
}

export const fresh = (client: QueryClient) => { for (const key of ["schedule", "person", "list", "audit"]) void client.invalidateQueries({ queryKey: [key] }); };

/** One change: sent once however often it is pressed, then said, and everything it touched is asked for again. */
export function useChange<A, T>(send: (its: A, key: Key) => Promise<T>, done?: (made: T, its: A) => string | { says: string; undo?: () => unknown } | void) {
  const client = useQueryClient();
  return useKept(send, (made: T, its: A) => {
    fresh(client);
    const said = done?.(made, its);
    if (typeof said === "string") toast(said);
    else if (said) toast(said.says, said.undo && (async () => { await said.undo!(); fresh(client); }));
  });
}

export const match = (version: number) => ({ "If-Match": `"${version}"` });
export const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
/** An error that belongs to none of these fields, so it stands above the form. */
export const loose = (error: unknown, ...fields: string[]) => (error && !(error instanceof Failure && error.field && fields.includes(error.field)) ? error : undefined);

export const changeSession = (s: { id: string; version: number }, body: Schemas["SessionChange"], key?: Key) =>
  ask(api.PATCH("/v1/schedule/sessions/{id}", { params: { path: { id: s.id }, header: match(s.version) }, headers: key, body }));

/** Shows a moved session where it was put, before the server has answered. */
export function putAhead(client: QueryClient, key: unknown[], s: Session) {
  client.setQueryData<Timetable>(key, (t) => t && { ...t, sessions: t.sessions.map((x) => (x.id === s.id ? s : x)).toSorted((a, b) => a.starts_local.localeCompare(b.starts_local)) });
}

const long = new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric", timeZone: "UTC" });
const weekdayLong = new Intl.DateTimeFormat(undefined, { weekday: "long", timeZone: "UTC" });
const weekdayShort = new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" });
const dayMonth = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "UTC" });
const at = (day: string) => new Date(`${day}T00:00:00Z`);
export const longDay = (day: string) => long.format(at(day));
export const dayName = (day: string, short = false) => (short ? weekdayShort : weekdayLong).format(at(day));
export const shortDay = (day: string) => dayMonth.format(at(day));
export const daySpan = (from: string, to: string) => `${shortDay(from)} to ${shortDay(to)}`;
/** A moment on the clock of the club, which is not always the clock of this device. */
export function clubMoment(text: string, zone: string) {
  const [day = "", time] = new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "short", timeZone: zone }).format(new Date(text)).split(" ");
  return `${shortDay(day)}, ${sayTime(time!)}`;
}
const wall = (at: number, zone: string) => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "short", timeZone: zone }).format(at).replace(" ", "T");
/** A moment as 2030-01-31T09:00 on the clock of the club, and back. */
export const clubLocal = (text: string, zone: string) => wall(Date.parse(text), zone);
export function momentOf(local: string, zone: string) {
  const meant = Date.parse(`${local}Z`), off = (at: number) => Date.parse(`${wall(at, zone)}Z`) - at;
  // Twice, since the clock may have changed between the two.
  return new Date(meant - off(meant - off(meant))).toISOString();
}
/** Monday is 1. January 4, 1971 was a Monday. */
export const weekdayName = (n: number, short = false) => dayName(new Date(Date.UTC(1971, 0, 3 + n)).toISOString().slice(0, 10), short);
/** Weekdays as people say them: Monday to Friday, or Tuesday and Thursday. */
export function weekdays(days: number[]) {
  const d = [...days].sort();
  if (d.length === 7) return "Every day";
  if (d.length > 2 && d.at(-1)! - d[0]! === d.length - 1) return `${weekdayName(d[0]!)} to ${weekdayName(d.at(-1)!)}`;
  return new Intl.ListFormat(undefined, { type: "conjunction" }).format(d.map((n) => weekdayName(n)));
}
