import { HarborError, type Schemas } from "@harborforclubs/client";
import { useState } from "react";
import { type ElementProps, Frame, Panel, carry } from "./frame.tsx";
import { isRequest, useBook, useBookings, useCancelBooking, useHousehold, useMember, useRequest, useRequests, useSignIn, isLate } from "./hooks.ts";
import { useInside } from "./provider.tsx";

type Class = Schemas["Class"];

/** Booking one class, for the member or a child. The schedule uses it, and so can your own rows. */
export function useBooking(item: Class, timeZone: string) {
  const { words, write } = useInside();
  const { ready, signedIn, signIn } = useSignIn();
  const me = useMember().data;
  const children = (useHousehold().data ?? []).filter((c) => c.rights.includes("book_for"));
  const mine = (useBookings().data ?? []).filter((b) => b.class_id === item.id && (b.state === "booked" || b.state === "waiting"));
  const book = useBook();
  const cancel = useCancelBooking();
  const [open, show] = useState<"who" | "cancel" | null>(null);
  const [told, say] = useState("");
  // The club may take a while to answer. Until then nobody is told that they are booked.
  const [asked, follow] = useState<Schemas["MyRequest"]>();
  const earlier = useRequests().data?.find((r) => r.class_id === item.id);
  if (!asked && earlier) follow(earlier);
  const request = useRequest(asked);
  const checking = request?.state === "checking";
  const setOpen = (what: typeof open) => {
    if (what) say("");
    show(what);
  };

  const people = [...(me ? [{ id: me.id, name: me.preferred_name || me.first_name }] : []), ...children.map((c) => ({ id: c.id, name: c.first_name }))];
  const left = people.filter((who) => !mine.some((b) => b.person_id === who.id));
  const name = (id: string) => people.find((who) => who.id === id)?.name ?? "";
  const names = (state: string) => write.list(mine.filter((b) => b.state === state).map((b) => name(b.person_id)).filter(Boolean));
  const when = write.dayAndTime(item.starts_at, timeZone, item.starts_local);
  const bookable = item.state === "open" || item.state === "waitlist";

  const result = (b: Schemas["MemberBooking"]) => (b.state === "cancelled" ? words.isCancelled : b.state === "waiting" ? words.isWaiting : words.isBooked)(item.name, when);
  const said = !request ? told : request.booking ? result(request.booking) : request.state === "refused" ? "" : checking ? isLate(request) ? words.notAnswered : (request.what === "book" ? words.isChecking : words.isDropping)(item.name) : request.detail;
  const refused = request?.state === "refused" ? new HarborError({ type: "refused", detail: request.detail }) : undefined;

  async function run(person_id?: string) {
    follow(undefined);
    const made = await book.run({ class_id: item.id, person_id, or_wait: item.state === "waitlist" });
    if (!made) return;
    setOpen(null);
    if (isRequest(made)) follow(made);
    else say(result(made));
  }
  function press() {
    say("");
    book.clear();
    if (!signedIn) return signIn(carry("hb_day", item.date));
    if (people.length > 1) return setOpen(open === "who" ? null : "who");
    return run();
  }
  async function drop(id: string) {
    follow(undefined);
    const made = await cancel.run(id);
    if (!made) return;
    setOpen(null);
    if (isRequest(made)) follow(made);
  }
  return { ready, signedIn, bookable, people, left, mine, name, names, when, open, setOpen, press, run, drop, book, cancel, said, checking, refused };
}
type Booking = ReturnType<typeof useBooking>;

/** The button of a class, or what stands in its place. */
export function BookAction({ item, timeZone, booking }: { item: Class; timeZone: string; booking: Booking }) {
  const { p, words, write, parts } = useInside();
  const { mine, left, bookable, signedIn, ready, open, setOpen, press, book } = booking;
  const time = write.time(item.starts_at, timeZone, item.starts_local);
  if (booking.checking) return <span {...p("quiet")}>{words.checking}</span>;
  if (mine.length > 0 && (left.length === 0 || !bookable)) {
    if (!mine.some((b) => b.can_cancel)) return null;
    return (
      <parts.Button small aria-label={words.cancelNamed(item.name, booking.when)} aria-expanded={open === "cancel"} onClick={() => setOpen(open === "cancel" ? null : "cancel")}>
        {words.cancel}
      </parts.Button>
    );
  }
  if (!bookable) {
    const why = item.state === "cancelled" ? words.cancelled : item.state === "full" ? words.full : item.state === "not_yet" && item.opens_at ? words.opens(write.shortDay(item.opens_at, timeZone, item.opens_local), write.time(item.opens_at, timeZone, item.opens_local)) : words.started;
    return <span {...p("quiet")}>{why}</span>;
  }
  const waits = item.state === "waitlist";
  return (
    <parts.Button
      small
      busy={book.busy || !ready}
      aria-label={(waits ? words.joinWaitlistNamed : words.bookNamed)(item.name, time)}
      aria-expanded={signedIn && booking.people.length > 1 ? open === "who" : undefined}
      onClick={press}
    >
      {waits ? words.joinWaitlist : words.book}
    </parts.Button>
  );
}

/** What opens under a class: for whom, or whether to really cancel, and how it went. */
export function BookBelow({ item, booking }: { item: Class; booking: Booking }) {
  const { p, words, parts } = useInside();
  const { open, setOpen, left, mine, name, book, cancel, run, drop, said } = booking;
  const error = book.error ?? cancel.error ?? booking.refused;
  return (
    <>
      {open === "who" && (
        <Panel label={words.forWhom} onClose={() => setOpen(null)}>
          <strong {...p("strong")}>{words.forWhom}</strong>
          <div {...p("buttons")}>
            {left.map((who) => (
              <parts.Button key={who.id} busy={book.busy} onClick={() => void run(who.id)}>{who.name}</parts.Button>
            ))}
            <parts.Button kind="link" onClick={() => setOpen(null)}>{words.noThanks}</parts.Button>
          </div>
          {mine.filter((b) => b.can_cancel).map((b) => (
            <parts.Button key={b.id} kind="link" busy={cancel.busy} onClick={() => void drop(b.id)}>
              {words.cancelNamed(item.name, name(b.person_id))}
            </parts.Button>
          ))}
        </Panel>
      )}
      {open === "cancel" && (
        <Panel label={words.cancelAsk(item.name)} onClose={() => setOpen(null)}>
          {mine.filter((b) => b.can_cancel).map((b) => (
            <CancelAsk key={b.id} booking={b} who={mine.length > 1 ? name(b.person_id) : undefined} busy={cancel.busy} onCancel={() => void drop(b.id)} onKeep={() => setOpen(null)} />
          ))}
        </Panel>
      )}
      {error && <parts.Problem error={error} />}
      <span {...p("status")} role="status">{said}</span>
    </>
  );
}

/** Says what a cancellation costs before it is made. */
export function CancelAsk(props: { booking: Schemas["MemberBooking"]; who?: string; busy: boolean; onCancel: () => void; onKeep: () => void }) {
  const { p, words, parts } = useInside();
  const { booking: b } = props;
  const late = b.free_until ? Date.parse(b.free_until) < Date.now() : false;
  return (
    <div {...p("form")}>
      <strong {...p("strong")}>{words.cancelAsk(props.who ? `${b.name}, ${props.who}` : b.name)}</strong>
      <span {...p("quiet")}>{late && b.late_cost ? b.late_cost : words.cancelFree}</span>
      <div {...p("buttons")}>
        <parts.Button busy={props.busy} onClick={props.onCancel}>{words.cancelDo}</parts.Button>
        <parts.Button kind="link" onClick={props.onKeep}>{words.keep}</parts.Button>
      </div>
    </div>
  );
}

export type BookButtonProps = ElementProps & {
  /** A class from `useSchedule`. */
  item: Class;
  /** The `time_zone` of the timetable it came from. */
  timeZone: string;
};

/** Books one class. Asks somebody to sign in first when they have not. */
export function BookButton({ item, timeZone, className }: BookButtonProps) {
  const booking = useBooking(item, timeZone);
  return (
    <Frame inline className={className}>
      <BookAction item={item} timeZone={timeZone} booking={booking} />
      <BookBelow item={item} booking={booking} />
    </Frame>
  );
}
