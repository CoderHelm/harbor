import { queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import api, { ask, Failure, type Key, type Schemas } from "../../api";
import { useClub } from "../../club";
import { moment, momentIn } from "../../format";
import { useKept } from "../../kept";
import { useScope } from "../../scope";
import { Button, Dialog, lettersOf } from "../../ui";
import { wall, zoneName } from "../../zone";

/** A change with one key for one intention, so a press that is repeated does nothing twice. `fresh` names what has to be read again. */
export function useChange<I, O>(send: (input: I, key: Key) => Promise<O>, { fresh = [], done, failed }: { fresh?: string[]; done?: (answer: O, input: I) => void; failed?: (e: Error) => void } = {}) {
  const client = useQueryClient();
  // Two presses can come before the page has drawn the first.
  const sending = useRef(false);
  const change = useKept(send, (answer, input) => { sending.current = false; for (const k of fresh) client.invalidateQueries({ queryKey: [k] }); done?.(answer, input); }, (e) => { sending.current = false; failed?.(e); });
  const wrong = (field: string) => (change.error instanceof Failure && change.error.field === field ? change.error.message : undefined);
  const go = (input: I) => { if (sending.current) return; sending.current = true; change.mutate(input); };
  return { go, busy: change.isPending, error: change.error, wrong, clear: change.reset };
}

/** Things that belong to one club need one, also when someone looks at all of them. */
export function useOneClub() {
  const { clubs, club, choose } = useClub();
  return { clubs, club: club ?? (clubs.length === 1 ? clubs[0] : undefined), choose };
}

/** Which desk something is done at, also while the list of them is on its way. */
export type Here = () => Promise<string | undefined>;
export const pointsOf = (club?: string) => queryOptions({ queryKey: ["points", club], staleTime: 300_000, queryFn: () => ask(api.GET("/v1/access/points", { params: { query: { club_id: club! } } })) });
export const usePoints = (club?: string) => useQuery({ ...pointsOf(club), enabled: Boolean(club) });

/** Which desk of the club this computer stands at. */
export const POINT = "harbor-desk-point";
export const desksOf = (all?: Schemas["Point"][]) => (all ?? []).filter((p) => p.kind === "desk");

/** The photo, or the first letters of the name. The number changes with the photo, so a browser may keep it. */
export function Face({ id, name, photo, large }: { id: string; name: string; photo?: number | null; large?: boolean }) {
  const look = large ? "face large" : "face", src = photo ? `/v1/people/${id}/photo?v=${photo}` : undefined, [lost, setLost] = useState<string>();
  // One that can't be loaded leaves the letters at its place, in the same size.
  return src && src !== lost ? <img className={look} src={src} alt="" onError={() => setLost(src)} /> : <span className={look} aria-hidden="true">{lettersOf(name)}</span>;
}

/** A moment on the clock of a club, by the rules of Harbor. Without a zone it is the clock of this device. */
const shown = (text: string, zone: string | undefined, how: Intl.DateTimeFormatOptions, language?: string) =>
  new Intl.DateTimeFormat(language, { ...how, timeZone: zone && "UTC" }).format(zone ? wall(Date.parse(text), zone) : new Date(text));
/** The day of a moment where the club is, as 2030-01-31. Without a zone it is the day of this device. */
export const dayThere = (text: string, zone?: string) => shown(text, zone, { dateStyle: "short" }, "sv-SE");
export const todayThere = (zone?: string) => dayThere(new Date().toISOString(), zone);
export const clockThere = (text: string, zone?: string) => shown(text, zone, { timeStyle: "short" });
/** A time of today is a time, and any other has its day. */
export const when = (text: string, zone?: string) => (dayThere(text, zone) === todayThere(zone) ? clockThere(text, zone) : zone ? momentIn(text, zone) : moment(text));

/** Each club has its own clock. With clubs of more than one time zone in sight, a time says which one it is of. */
export function useWhen() {
  const { clubs } = useScope();
  const several = useMemo(() => { const now = new Date().toISOString(); return new Set([...new Set(clubs.map((c) => c.time_zone))].map((z) => zoneName(now, z))).size > 1; }, [clubs]);
  return useCallback((text: string, zone: string) => (several ? `${when(text, zone)} ${zoneName(text, zone)}` : when(text, zone)), [several]);
}
type When = ReturnType<typeof useWhen>;
/** Columns that show a time, made again only when it is said another way. */
export function useTimed<T>(columns: (at: When) => T): T {
  const at = useWhen();
  return useMemo(() => columns(at), [columns, at]);
}

/** A question before something that cannot be taken back. */
export function Sure({ title, children, does, keep = "Cancel", busy, onDo, onClose }: { title: string; children: React.ReactNode; does: string; /** The other button, where what is done is a cancelling itself. */ keep?: string; busy?: boolean; onDo: () => void; onClose: () => void }) {
  return <Dialog title={title} onClose={onClose}>{children}<footer><Button onClick={onClose}>{keep}</Button><Button kind="main" busy={busy} onClick={onDo}>{does}</Button></footer></Dialog>;
}

const words: Record<string, string> = { "membership.joined": "A membership starts", "membership.state_changed": "A membership changes status", "membership.state_changed:frozen": "A membership is frozen", "membership.state_changed:ended": "A membership ends", "person.created": "A person is added", "person.updated": "A person's details change", "booking.made": "A class is booked", "booking.cancelled": "A booking is cancelled", "sale.made": "A sale is made at the desk", "sale.returned": "Items are returned at the desk", "payment.taken": "A payment is taken at the desk", "entry.let_in": "Someone checks in", "entry.refused": "Someone is not let in" };
/** One without words of its own reads as Letter: filed. */
export function eventWords(type: string) {
  const [thing = "", what = ""] = type.split(".");
  const plain = (t: string) => t.replace(/[_:]/g, " ");
  return words[type] ?? `${plain(thing).replace(/^./, (c) => c.toUpperCase())}: ${plain(what)}`;
}
export const useEvents = () => useQuery({ queryKey: ["event-types"], staleTime: 300_000, queryFn: () => ask(api.GET("/v1/event-types")) });

export function save(file: Blob, name: string) {
  const url = URL.createObjectURL(file);
  Object.assign(document.createElement("a"), { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

/** The time where the club is. */
export function Clock({ zone }: { zone: string }) {
  const [now, setNow] = useState(() => new Date().toISOString());
  useEffect(() => { const t = setInterval(() => setNow(new Date().toISOString()), 5_000); return () => clearInterval(t); }, []);
  return <time className="desk-clock">{clockThere(now, zone)}</time>;
}
