import type { Schemas } from "@harborforclubs/client";
import { useEffect, useState } from "react";
import { BOOKED, refusalOf, useBook, useBookings, useCancelBooking, useHousehold, useMember, useRequest, useRequests, useSignIn } from "./hooks.ts";
import { useInside } from "./provider.ts";

type Class = Schemas["Class"];
type Mine = Schemas["MemberBooking"];

/**
 * What stands where the button of a class is. `book` and `wait` ask for a place, `cancel` gives it back,
 * `checking` waits for the club, and `none` is a class nobody can book now, with `why`.
 */
export type BookingAction = "book" | "wait" | "cancel" | "checking" | "none";

/** Booking one class, for the member or a child, without a look. `timeZone` is that of the timetable. */
export function useBooking(item: Class, timeZone: string) {
  const { words, write, host } = useInside();
  const { ready, signedIn, signIn, may } = useSignIn();
  const me = useMember();
  const children = (useHousehold().data ?? []).filter((c) => c.rights.includes("book_for"));
  const bookings = useBookings();
  const mine = (bookings.data ?? []).filter((b) => b.class_id === item.id && ["booked", "waiting", "checking"].includes(b.state));
  const book = useBook();
  const cancel = useCancelBooking();
  const [open, show] = useState<"who" | "cancel" | null>(null);
  const [said, say] = useState("");

  // One that was already being checked when this page was opened.
  const unsettled = !book.checking && !cancel.checking && !book.done && !cancel.done ? mine.find((b) => b.state === "checking") : undefined;
  const waiting = useRequests(unsettled !== undefined).data?.find((r) => r.result_id === unsettled?.id);
  const [found, setFound] = useState<string>();
  useEffect(() => {
    if (waiting) setFound(waiting.id);
  }, [waiting]);
  const earlier = useRequest(found, BOOKED).data;

  const people = [...(me.data ? [{ id: me.data.id, name: me.data.preferred_name || me.data.first_name }] : []), ...children.map((c) => ({ id: c.id, name: c.first_name }))];
  const left = people.filter((who) => !mine.some((b) => b.person_id === who.id));
  const name = (id: string) => people.find((who) => who.id === id)?.name ?? "";
  const names = (state: string) => write.list(mine.filter((b) => b.state === state).map((b) => name(b.person_id)).filter(Boolean));
  const when = write.dayAndTime(item.starts_at, timeZone);
  const bookable = item.state === "open" || item.state === "waitlist";
  const asked = [book.checking, cancel.checking, earlier].find((r) => r?.state === "checking") ?? waiting;
  const checking = asked !== undefined || unsettled !== undefined;
  const everybody = signedIn && people.length > 0 && left.length === 0;

  let action: BookingAction;
  if (checking && (everybody || people.length < 2)) action = "checking";
  else if (mine.length > 0 && (everybody || !bookable)) action = mine.some((b) => b.can_cancel) ? "cancel" : "none";
  else if (!bookable) action = "none";
  else action = item.state === "waitlist" ? "wait" : "book";
  const closed = { cancelled: words.cancelled, full: words.full, not_yet: item.opens_at ? words.opens(write.shortDay(item.opens_at, timeZone)) : words.started } as Record<string, string>;
  const why = action === "none" && mine.length === 0 ? (closed[item.state] ?? words.started) : undefined;

  // What a checked request came to is said in the same words as one decided at once.
  const settled = book.done?.result_id;
  const result = settled ? mine.find((b) => b.id === settled) : undefined;
  const state = result?.state;
  useEffect(() => {
    if (state === "booked" || state === "waiting") say((state === "waiting" ? words.isWaiting : words.isBooked)(item.name, when));
  }, [state, item.name, when, words]);
  const dropped = cancel.done?.id;
  useEffect(() => {
    if (dropped) say(words.isCancelled(item.name, when));
  }, [dropped, item.name, when, words]);

  const setOpen = (what: typeof open) => {
    if (what) say("");
    show(what);
  };
  const clear = () => {
    say("");
    book.clear();
    cancel.clear();
    setFound(undefined);
  };
  async function run(person_id?: string) {
    clear();
    const made = await book.run({ class_id: item.id, person_id, or_wait: item.state === "waitlist" });
    setOpen(null);
    if (made) say((made.state === "waiting" ? words.isWaiting : words.isBooked)(item.name, when));
  }
  /** What pressing the button does: sign in first, ask who it is for, or book. */
  async function press(): Promise<void> {
    clear();
    if (!signedIn) return void (await signIn({ from: host.carry("hb_day", item.date) }));
    if (people.length > 1) return setOpen(open === "who" ? null : "who");
    return run();
  }
  async function drop(id: string) {
    clear();
    const gone = await cancel.run(id);
    setOpen(null);
    if (gone) say(words.isCancelled(item.name, when));
  }
  return {
    ready, signedIn, action, why, bookable, people, left, mine, name, names, when, open, setOpen, press, run, drop, said,
    /** Names are still on their way, so who it is for cannot be asked yet. */
    busy: !ready || book.busy || cancel.busy || (signedIn && may("profile") && !me.data && !me.error),
    checking: checking ? (asked?.what === "cancel_booking" ? words.isDropping(item.name) : words.isChecking(item.name)) : undefined,
    error: book.error ?? cancel.error ?? refusalOf(earlier),
  };
}
export type Booking = ReturnType<typeof useBooking>;

/** Whether cancelling now costs something, and what. */
export const costOf = (b: Mine, now = Date.now()): string | null => (b.free_until && Date.parse(b.free_until) < now ? (b.late_cost ?? null) : null);
