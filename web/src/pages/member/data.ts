import { type QueryClient, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { ask, Failure, type Key, type Schemas } from "../../api";
import { fetch } from "../../release";
import { toast } from "../../ui/toast";

/** These routes are not in the published API, because only the demo has them. Most answer with its types. */
export type Class = Schemas["Class"] & { min_age: number | null; max_age: number | null; free_until: string | null; late_cost: string | null; missed_cost: string | null };
export type Club = { id: string; name: string; time_zone: string };
export type Booking = Schemas["MemberBooking"];
export type Membership = Schemas["MyMembership"] & { /** Only for the member who pays, and only while there is one. */ next_payment: { on: string; amount: Schemas["Money"] } | null };
export type Signed = { id: string; title: string; person_id: string; signed_on: string; signed_by: string; good_until: string | null; counts: boolean; has_file: boolean };
/** What lets somebody into a class, or what stands in the way. */
export type Cover = { person_id: string; covered: boolean; /** The membership or the pack it goes on. */ by: string | null; why: string | null };
/** The club today, as it wrote it itself. The hours are by its own clock, as 06:00. */
export type ClubDay = { address: string | null; phone: string | null; closed: boolean; why: string | null; hours: { area: string | null; opens: string; closes: string }[] };
/** A class the member keeps coming to, and the next one of it. */
export type Usual = { club_id: string; club: string; time_zone: string; class: Class };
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

/** What the member asked for and has not heard the end of, by its id. Another system may still have to answer. */
export const requested = new Map<string, Schemas["MyRequest"]>();

const send = <T>(path: string, init: RequestInit) =>
  ask(fetch(path, init).then(async (response) => {
    const said = (await response.json().catch(() => undefined)) as T, open = said as Schemas["MyRequest"] | undefined;
    if (response.status === 202 && open?.result_id && open.state === "checking") requested.set(open.id, open);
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
export const useClubDay = (club?: string) => useQuery({ queryKey: ["my", "club-day", club], enabled: Boolean(club), queryFn: () => call<ClubDay>(`/clubs/${club}/today`), staleTime: 300_000 });
export const useUsual = () => useQuery({ queryKey: ["my", "usual"], queryFn: () => call<Usual[]>("/usual-classes") });
export const useCover = (id: string, ask: boolean) => useQuery({ queryKey: ["my", "cover", id], enabled: ask, queryFn: () => call<Cover[]>(`/classes/${id}/cover`) });
export const useClubs = () => useQuery({ queryKey: ["my", "clubs"], queryFn: () => call<Club[]>("/clubs"), staleTime: 300_000 });

type Due = Schemas["Balance"] & { owes_minor: number };
/** The balances with a sum. One that another system keeps has none. */
export const known = (all?: Schemas["Balance"][]) => (all ?? []).filter((b): b is Due => typeof b.owes_minor === "number");
/** What is to pay here. */
export const due = (all?: Schemas["Balance"][]) => known(all).filter((b) => b.owes_minor > 0);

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

/** The member and the children in an order that stays, each with the color they have on every page. */
export function useFamily() {
  const me = useMe().data, children = useChildren().data;
  const all = [...(me ? [{ id: me.id, name: me.preferred_name || me.first_name, you: true }] : []), ...(children ?? []).map((c) => ({ id: c.id, name: c.first_name, you: false }))];
  return { ready: Boolean(me && children), people: all.map((p, n) => ({ ...p, color: `m-p${n % 6}` })) };
}
export type Relative = ReturnType<typeof useFamily>["people"][number];

/** The time now, so that what has begun or ended says so by itself and not when somebody presses something. */
export function useNow() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 15_000); return () => clearInterval(t); }, []);
  return now;
}

const cut = (zone: string, how: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(undefined, { ...how, timeZone: zone });
/** 6:00 PM by the clock of the club, wherever the reader is. */
export const hour = (at: string, zone: string) => cut(zone, { hour: "numeric", minute: "2-digit" }).format(new Date(at));
/** The same in two parts, so that the second can be written small. It is empty where nobody says AM and PM. */
export function clock(at: string, zone: string) {
  const parts = cut(zone, { hour: "numeric", minute: "2-digit" }).formatToParts(new Date(at)), half = parts.find((p) => p.type === "dayPeriod")?.value ?? "";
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
export const hourThere = (at: string | number, zone: string) => Number(new Intl.DateTimeFormat("en-GB", { hour: "2-digit", hourCycle: "h23", timeZone: zone }).format(new Date(at)));
/** The time there, as 18:30. */
export const wallNow = (now: number, zone: string) => new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: zone }).format(new Date(now));
/** The day it is there, as 2030-01-31. */
export const dayAt = (at: string | number | Date, zone: string) => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: zone }).format(new Date(at));
export const minutes = (b: { starts_at: string; ends_at: string }) => Math.round((Date.parse(b.ends_at) - Date.parse(b.starts_at)) / 60_000);
const utc = (day: string) => new Date(`${day}T00:00:00Z`);
export const next = (day: string, by: number) => new Date(utc(day).getTime() + by * 86_400_000).toISOString().slice(0, 10);
export const weekday = (day: string) => cut("UTC", { weekday: "short" }).format(utc(day));
const fullDay = (day: string) => cut("UTC", { weekday: "long" }).format(utc(day));
export const longDay = (day: string) => cut("UTC", { month: "long", day: "numeric" }).format(utc(day));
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
/** How long until something starts, or the day when that is not today. */
export function starts(b: { starts_at: string; ends_at: string }, zone: string, now: number) {
  const left = Math.ceil((Date.parse(b.starts_at) - now) / 60_000);
  if (Date.parse(b.ends_at) <= now) return "Over";
  if (left <= 0) return "On now";
  if (left < 60) return `Starts in ${left} ${left === 1 ? "minute" : "minutes"}`;
  const day = dayAt(b.starts_at, zone);
  if (day !== dayAt(now, zone)) return shortDay(day, zone);
  const hours = Math.round(left / 60);
  return `Starts in ${hours} ${hours === 1 ? "hour" : "hours"}`;
}
const order = new Intl.PluralRules("en", { type: "ordinal" }), ends = { one: "st", two: "nd", few: "rd", other: "th", zero: "th", many: "th" };
/** Where somebody stands on the waitlist, or nothing when they have a place. */
export const inLine = (b: Pick<Booking, "state" | "time_zone"> & Partial<Pick<Booking, "in_line" | "in_line_at">>) => b.state === "waiting" && (b.in_line ? `${b.in_line}${ends[order.select(b.in_line)]} in line${told(b)}` : "On the waitlist");
/** When another system said so. Its place in line is never shown without it. */
const told = (b: Pick<Booking, "time_zone"> & Partial<Pick<Booking, "in_line_at">>) => (b.in_line_at ? ` as of ${[dayWord(dayAt(b.in_line_at, b.time_zone), b.time_zone)].map((d) => (d === "Today" ? "" : `${d}, `))[0]}${hour(b.in_line_at, b.time_zone)}` : "");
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
