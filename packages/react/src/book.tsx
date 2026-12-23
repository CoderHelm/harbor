import type { Schemas } from "@harborforclubs/client";
import { type Booking, costOf, useBooking } from "@harborforclubs/hooks";
import { type ElementProps, Frame, Panel } from "./frame.tsx";
import { useInside } from "./provider.tsx";

type Class = Schemas["Class"];

/** The button of a class, or what stands in its place. */
export function BookAction({ item, timeZone, booking, large }: { item: Class; timeZone: string; booking: Booking; large?: boolean }) {
  const { p, words, write, parts } = useInside();
  const { action, open, setOpen } = booking;
  const time = write.time(item.starts_at, timeZone);
  if (action === "checking") return <span {...p("quiet")}>{words.checking}</span>;
  if (action === "none") return booking.why ? <span {...p("quiet")}>{booking.why}</span> : null;
  if (action === "cancel") {
    return (
      <parts.Button small={!large} busy={booking.busy} aria-label={words.cancelNamed(item.name, booking.when)} aria-expanded={open === "cancel"} onClick={() => setOpen(open === "cancel" ? null : "cancel")}>
        {words.cancel}
      </parts.Button>
    );
  }
  const waits = action === "wait";
  return (
    <parts.Button
      small={!large}
      kind={waits && !large ? "plain" : "main"}
      busy={booking.busy}
      aria-label={(waits ? words.joinWaitlistNamed : words.bookNamed)(item.name, time)}
      aria-expanded={booking.signedIn && booking.people.length > 1 ? open === "who" : undefined}
      onClick={() => void booking.press()}
    >
      {waits ? words.joinWaitlist : words.book}
    </parts.Button>
  );
}

/** What opens under a class: for whom, or whether to really cancel, and how it went. */
export function BookBelow({ item, booking }: { item: Class; booking: Booking }) {
  const { p, words, parts } = useInside();
  const { open, setOpen, left, mine, name, busy, run, drop, error } = booking;
  return (
    <>
      {open === "who" && (
        <Panel label={words.forWhom} onClose={() => setOpen(null)}>
          <strong {...p("strong")}>{words.forWhom}</strong>
          <div {...p("buttons")}>
            {left.map((who) => (
              <parts.Button key={who.id} busy={busy} onClick={() => void run(who.id)}>{who.name}</parts.Button>
            ))}
            <parts.Button kind="link" onClick={() => setOpen(null)}>{words.noThanks}</parts.Button>
          </div>
          {mine.filter((b) => b.can_cancel).map((b) => (
            <parts.Button key={b.id} kind="link" busy={busy} onClick={() => void drop(b.id)}>
              {words.cancelNamed(item.name, name(b.person_id))}
            </parts.Button>
          ))}
        </Panel>
      )}
      {open === "cancel" && (
        <Panel label={words.cancelAsk(item.name)} onClose={() => setOpen(null)}>
          {mine.filter((b) => b.can_cancel).map((b) => (
            <CancelAsk key={b.id} booking={b} who={mine.length > 1 ? name(b.person_id) : undefined} busy={busy} onCancel={() => void drop(b.id)} onKeep={() => setOpen(null)} />
          ))}
        </Panel>
      )}
      {error && <parts.Problem error={error} />}
      <span {...p("status")} role="status">{booking.checking ?? booking.said}</span>
    </>
  );
}

/** Says what a cancellation costs before it is made. */
export function CancelAsk(props: { booking: Schemas["MemberBooking"]; who?: string; busy: boolean; onCancel: () => void; onKeep: () => void }) {
  const { p, words, parts } = useInside();
  const { booking: b } = props;
  return (
    <div {...p("form")}>
      <strong {...p("strong")}>{words.cancelAsk(props.who ? `${b.name}, ${props.who}` : b.name)}</strong>
      <span {...p("quiet")}>{costOf(b) ?? words.cancelFree}</span>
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
    <Frame inline className={className} state={booking.error ? "problem" : booking.action}>
      <BookAction item={item} timeZone={timeZone} booking={booking} />
      <BookBelow item={item} booking={booking} />
    </Frame>
  );
}
