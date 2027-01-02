import { type QueryClient, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { date as asDate, local as asLocal } from "../../format";
import { ask, Failure, type Key, type Schemas } from "../../api";
import { fetch } from "../../release";
import { toast } from "../../ui/toast";
import { know } from "../../zone";
import { dayAt, dayWord, hour, shortDay, whole } from "./days";

export const date = (day: string) => whole(asDate(day));
/** What the server says, with its days and sums as they are read here. */
export const local = (text: string) => asLocal(text.replace(/\b\d{4}-\d{2}-\d{2}\b/g, date));

export * from "./days";

/** These routes are not in the published API, because only the demo has them. Most answer with its types. */
export type Class = Schemas["Class"] & { min_age: number | null; max_age: number | null; free_until: string | null; late_cost: string | null; missed_cost: string | null; /** What the coach agreed to show. */ coach_text: string | null; coach_photo: string | null };
export type Club = { id: string; name: string; time_zone: string };
export type Booking = Schemas["MemberBooking"];
export type Membership = Schemas["MyMembership"] & { /** Only for the member who pays, and only while there is one. */ next_payment: { on: string; amount: Schemas["Money"] } | null };
export type Signed = { id: string; title: string; person_id: string; signed_on: string; signed_by: string; good_until: string | null; counts: boolean; has_file: boolean };
/** What lets somebody into a class, or what stands in the way. */
export type Cover = { person_id: string; covered: boolean; /** The membership or the pack it goes on. */ by: string | null; why: string | null; /** What cancelling late and not coming cost this person. */ late_cost: string | null; missed_cost: string | null };
/** The club today, as it wrote it itself. The hours are by its own clock, as 06:00. */
export type ClubDay = { address: string | null; phone: string | null; closed: boolean; why: string | null; hours: { area: string | null; opens: string; closes: string }[] };
/** A class the member keeps coming to, and the next one of it. */
export type Usual = { club_id: string; club: string; time_zone: string; class: Class };
export type Message = { id: string; channel: string; subject: string; body: string | null; sent_at: string; club: string | null };

/** A paper to sign, and why it matters now: the door stays shut without it, or a class that is booked asks for it. */
export type Paper = Schemas["Paper"];
export type Receipt = Schemas["Receipt"];

/** How the club looks to its members. What is empty is Harbor’s own. */
export type Look = Schemas["MyLook"];

/** The invented member somebody looks as, and what the club shows of itself. */
type Visit = {
  access_token: string;
  club: Club & { phone: string | null };
  look: Look;
  clocks?: Schemas["ClubClock"][];
};

let coming: Promise<Visit> | undefined;
/** The token stays in memory, so nothing of it is left in the browser when the page closes. */
const enter = (again = false) => {
  if (!coming || again) {
    const headers = { "x-harbor-request": "1", "content-type": "application/json" };
    // No hour of a club is shown before its clock is known.
    coming = send<Visit>("/v1/demo/member", { method: "POST", headers, body: "{}" }).then((v) => { know(v.clocks ?? []); return v; });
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

/** A file of the member. The browser cannot send the token with a link or a picture, so it is fetched here. */
async function answer(path: string) {
  const get = async (v: Visit) => fetch(ME + path, { headers: as(v) });
  let all = await get(await enter());
  if (all.status === 401) all = await get(await enter(true));
  if (!all.ok) throw new Failure((await all.json().catch(() => undefined))?.detail ?? "The file could not be read. Try again.", all.status);
  return all;
}
const file = async (path: string) => (await answer(path)).blob();

/** A picture the club shows, as an address that an image can have. It never changes under its id, so it is asked for once. */
const shown = (path: string, id?: string | null) => ({
  queryKey: ["picture", path, id], enabled: Boolean(id), staleTime: Infinity, retry: 1,
  queryFn: async () => {
    const blob = await file(path);
    return new Promise<string>((is, no) => { const r = new FileReader(); r.onload = () => is(r.result as string); r.onerror = () => no(r.error); r.readAsDataURL(blob); });
  },
});
export const usePicture = (id: string | null | undefined, wide: number) => useQuery(shown(`/images/${id}/${wide}`, id));
/** The photo of a coach who agreed that members see it. */
export const useCoachPhoto = (id?: string | null) => useQuery(shown(`/coach-photos/${id}`, id));

/** Saves a file of the member, by the name the server gives it where none is said. */
export async function save(path: string, name?: string) {
  const all = await answer(path), url = URL.createObjectURL(await all.blob());
  Object.assign(document.createElement("a"), { href: url, download: name ?? all.headers.get("content-disposition")?.match(/filename="([^"]+)"/)?.[1] ?? "file" }).click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** Asks as the member. A token that is no longer good is renewed once, and a change keeps its key, so it is never made twice. */
export async function call<T>(path: string, body?: unknown, key?: Key & { /** The version that was read. */ "if-match"?: string }, method = body === undefined ? "GET" : "POST"): Promise<T> {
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
/** The look comes with the visit, so the first page is never in another color. Later it is asked for like everything else. */
export function useLook() {
  const visit = useVisit().data;
  return useQuery({ queryKey: ["my", "look", visit?.club.id], enabled: Boolean(visit), initialData: visit?.look, staleTime: 300_000, queryFn: () => call<Look>(`/look?club_id=${visit!.club.id}`) }).data;
}
export const useMe = () => useQuery({ queryKey: ["my", "me"], queryFn: () => call<Schemas["Me"]>(""), staleTime: 300_000 });
export const useChildren = () => useQuery({ queryKey: ["my", "children"], queryFn: () => call<Schemas["Child"][]>("/household"), staleTime: 300_000 });
export const useBookings = () => useQuery({ queryKey: ["my", "bookings"], queryFn: () => call<Schemas["BookingPage"]>("/bookings?limit=100") });
export const usePapers = () => useQuery({ queryKey: ["my", "papers"], queryFn: () => call<Paper[]>("/documents") });
export const useSigned = () => useQuery({ queryKey: ["my", "signed"], queryFn: () => call<Signed[]>("/documents/signed") });
export const useBalance = () => useQuery({ queryKey: ["my", "balance"], queryFn: () => call<Schemas["Balance"][]>("/balance") });
export const useMemberships = () => useQuery({ queryKey: ["my", "memberships"], queryFn: () => call<Membership[]>("/memberships") });
export const useClubDay = (club?: string) => useQuery({ queryKey: ["my", "club-day", club], enabled: Boolean(club), queryFn: () => call<ClubDay>(`/clubs/${club}/today`), staleTime: 300_000 });
export const useUsual = () => useQuery({ queryKey: ["my", "usual"], queryFn: () => call<Usual[]>("/usual-classes") });
export const useCover = (id: string, ask: boolean) => useQuery({ queryKey: ["my", "cover", id], enabled: ask, queryFn: () => call<Cover[]>(`/classes/${id}/cover`) });
/** The classes of a span that somebody can go to by age and by what they have. Whether there is still a place is said by the class. */
export const useFits = (person: string | undefined, club: string | undefined, from: string, to: string) => useQuery({ queryKey: ["my", "fits", person, club, from], enabled: Boolean(person && club), queryFn: () => call<Schemas["FittingClasses"]>(`/classes/fits?person_id=${person}&club_id=${club}&from=${from}&to=${to}`) });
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

/** The member and the children, in an order that stays. */
export function useFamily() {
  const me = useMe().data, children = useChildren().data;
  const all = [...(me ? [{ id: me.id, name: me.preferred_name || me.first_name, you: true }] : []), ...(children ?? []).map((c) => ({ id: c.id, name: c.first_name, you: false }))];
  return { ready: Boolean(me && children), people: all };
}
/** Who else is on a membership the member pays for: another adult, or a child they are not linked to. Only the name is known. */
export function useAlsoCovered() {
  const me = useMe().data, children = useChildren().data, plans = useMemberships().data;
  if (!me || !children || !plans) return undefined;
  const found = new Set<string>();
  for (const m of plans.filter((m) => m.pays && m.state !== "ended")) {
    const names = [me.first_name, ...children.map((c) => c.first_name)];
    for (const name of m.covers) { const at = names.indexOf(name); if (at < 0) found.add(name); else names.splice(at, 1); }
  }
  return [...found];
}
export type Relative = ReturnType<typeof useFamily>["people"][number];

/** The time now, so that what has begun or ended says so by itself and not when somebody presses something. */
export function useNow() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 15_000); return () => clearInterval(t); }, []);
  return now;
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
export const inLine = (b: Pick<Booking, "state" | "time_zone"> & Partial<Pick<Booking, "in_line" | "in_line_at">>) => b.state === "waiting" && (b.in_line ? `${b.in_line}${ends[order.select(b.in_line)]} on the waitlist${told(b)}` : "On the waitlist");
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
