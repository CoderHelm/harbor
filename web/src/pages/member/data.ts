import { type QueryClient, useQuery } from "@tanstack/react-query";
import { ask, Failure, type Key, type Schemas } from "../../api";
import { fetch } from "../../release";
import { toast } from "../../ui/toast";

/** These routes are not in the published API, because only the demo has them. Most answer with its types. */
export type Class = Schemas["Class"] & { min_age: number | null; max_age: number | null; free_until: string | null; late_cost: string | null; missed_cost: string | null };
export type Club = { id: string; name: string; time_zone: string };
export type Booking = Schemas["MemberBooking"];
export type Membership = Schemas["MyMembership"];
export type Signed = { id: string; title: string; person_id: string; signed_on: string; signed_by: string; good_until: string | null; counts: boolean; has_file: boolean };
export type Message = { id: string; channel: string; subject: string; body: string | null; sent_at: string; club: string | null };

/** The invented member somebody looks as, and what the club shows of itself. */
type Visit = {
  access_token: string;
  club: Club & { phone: string | null };
  /** Photos by the name of the class, and one of the club under an empty name. */
  pictures: Record<string, string>;
};

let coming: Promise<Visit> | undefined;
/** The token stays in memory, so nothing of it is left in the browser when the page closes. */
const enter = (again = false) => {
  if (!coming || again) {
    const headers = { "x-harbor-request": "1", "content-type": "application/json" };
    coming = send<Visit>("/v1/demo/member", { method: "POST", headers, body: "{}" });
    coming.catch(() => { coming = undefined; });
  }
  return coming;
};

const send = <T>(path: string, init: RequestInit) =>
  ask(fetch(path, init).then(async (response) => {
    const said = (await response.json().catch(() => undefined)) as T;
    return response.ok ? { data: said, response } : { error: said, response };
  }));

const ME = "/v1/demo/me";
const as = (v: Visit) => ({ "x-harbor-request": "1", authorization: `Bearer ${v.access_token}` });

/** Saves a file of the member. The browser cannot send the token with a link, so it is fetched here. */
export async function save(path: string, name: string) {
  const get = async (v: Visit) => fetch(ME + path, { headers: as(v) });
  let answer = await get(await enter());
  if (answer.status === 401) answer = await get(await enter(true));
  if (!answer.ok) throw new Failure((await answer.json().catch(() => undefined))?.detail ?? "The file could not be read. Try again.", answer.status);
  const url = URL.createObjectURL(await answer.blob());
  Object.assign(document.createElement("a"), { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** Asks as the member. A token that is no longer good is renewed once, and a change keeps its key, so it is never made twice. */
export async function call<T>(path: string, body?: unknown, key?: Key, method = body === undefined ? "GET" : "POST"): Promise<T> {
  const go = (v: Visit) => send<T>(ME + path, { method, body: body === undefined ? undefined : JSON.stringify(body), headers: { ...as(v), ...key, ...(body !== undefined && { "content-type": "application/json" }) } });
  const visit = enter();
  try {
    return await go(await visit);
  } catch (e) {
    if (!(e instanceof Failure && e.status === 401)) throw e;
    // Another request may have renewed it already.
    return go(await enter(visit === coming));
  }
}

export const useVisit = () => useQuery({ queryKey: ["my", "visit"], queryFn: () => enter(), staleTime: Infinity });
export const useMe = () => useQuery({ queryKey: ["my", "me"], queryFn: () => call<Schemas["Me"]>(""), staleTime: 300_000 });
export const useChildren = () => useQuery({ queryKey: ["my", "children"], queryFn: () => call<Schemas["Child"][]>("/household"), staleTime: 300_000 });
export const useBookings = () => useQuery({ queryKey: ["my", "bookings"], queryFn: () => call<Schemas["BookingPage"]>("/bookings?limit=100") });
export const usePapers = () => useQuery({ queryKey: ["my", "papers"], queryFn: () => call<Schemas["Paper"][]>("/documents") });
export const useSigned = () => useQuery({ queryKey: ["my", "signed"], queryFn: () => call<Signed[]>("/documents/signed") });
export const useBalance = () => useQuery({ queryKey: ["my", "balance"], queryFn: () => call<Schemas["Balance"][]>("/balance") });
export const useMemberships = () => useQuery({ queryKey: ["my", "memberships"], queryFn: () => call<Membership[]>("/memberships") });
type Due = Schemas["Balance"] & { owes_minor: number };
/** The balances with a sum. One that another system keeps has none. */
export const known = (all?: Schemas["Balance"][]) => (all ?? []).filter((b): b is Due => typeof b.owes_minor === "number");
/** What is to pay here. */
export const due = (all?: Schemas["Balance"][]) => known(all).filter((b) => b.owes_minor > 0);
export const useClubs = () => useQuery({ queryKey: ["my", "clubs"], queryFn: () => call<Club[]>("/clubs"), staleTime: 300_000 });

/** After a change, whatever it may have touched is read again. */
export const renew = (client: QueryClient) => client.invalidateQueries({ queryKey: ["my"], predicate: (q) => q.queryKey[1] !== "visit" });
/** Says on the member's side that something was done. */
export const say = (text: string) => toast(text, undefined, "member");

/** The age somebody has on a day, or nothing when the club does not know it. */
export function ageOn(day: string, born?: string | null) {
  if (!born) return undefined;
  return Number(day.slice(0, 4)) - Number(born.slice(0, 4)) - (day.slice(5) < born.slice(5) ? 1 : 0);
}

/** Names for a list: the member and the children, by id. */
export function useNames() {
  const me = useMe().data, children = useChildren().data;
  const all = new Map(children?.map((c) => [c.id, c.first_name]));
  if (me) all.set(me.id, me.preferred_name || me.first_name);
  return all;
}

const cut = (zone: string, how: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(undefined, { ...how, timeZone: zone });
/** 6:00 PM by the clock of the club, wherever the reader is. */
export const hour = (at: string, zone: string) => cut(zone, { hour: "numeric", minute: "2-digit" }).format(new Date(at));
/** The day it is there, as 2030-01-31. */
export const dayAt = (at: string | Date, zone: string) => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: zone }).format(new Date(at));
export const minutes = (b: { starts_at: string; ends_at: string }) => Math.round((Date.parse(b.ends_at) - Date.parse(b.starts_at)) / 60_000);
const utc = (day: string) => new Date(`${day}T00:00:00Z`);
export const next = (day: string, by: number) => new Date(utc(day).getTime() + by * 86_400_000).toISOString().slice(0, 10);
export const weekday = (day: string) => cut("UTC", { weekday: "short" }).format(utc(day));
export const longDay = (day: string) => cut("UTC", { month: "long", day: "numeric" }).format(utc(day));
/** Today, Tomorrow, or Fri, January 18. */
export function dayWord(day: string, zone: string) {
  const now = dayAt(new Date(), zone);
  return day === now ? "Today" : day === next(now, 1) ? "Tomorrow" : `${weekday(day)}, ${longDay(day)}`;
}
/** Where somebody stands on the waitlist, or nothing when they have a place. */
export const inLine = (b: Booking) => b.state === "waiting" && (b.in_line ? `Number ${b.in_line} on the waitlist${told(b)}` : "On the waitlist");
/** When another system said so. Its place in line is never shown without it. */
function told(b: Booking) {
  if (!b.in_line_at) return "";
  const day = dayWord(dayAt(b.in_line_at, b.time_zone), b.time_zone);
  return ` as of ${said(day !== "Today" && day, hour(b.in_line_at, b.time_zone))}`;
}
/** What the club changed after it was booked. The day is said only when it is another one. */
export function changed(b: Booking, /** The new time stands beside it already. */ beside?: boolean) {
  if (b.cancelled_by_club) return "Cancelled by the club";
  if (!b.moved_from) return undefined;
  const days = [b.starts_at, b.moved_from].map((at) => dayAt(at, b.time_zone));
  const [now, was] = [b.starts_at, b.moved_from].map((at, n) => said(days[0] !== days[1] && dayWord(days[n]!, b.time_zone), hour(at, b.time_zone)));
  return beside ? `New time, it was ${was}` : `New time: ${now}, it was ${was}`;
}
/** Only what is there, with a comma between. */
export const said = (...words: (string | null | undefined | false)[]) => words.filter(Boolean).join(", ");
