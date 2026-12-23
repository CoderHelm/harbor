import type { Schemas } from "@harborforclubs/client";
import { type Booking, costOf, useBooking } from "@harborforclubs/hooks";
import { View } from "react-native";
import { type ElementProps, Frame, Quiet, Row, Status, Strong } from "./frame.tsx";
import { useInside } from "./provider.tsx";

type Class = Schemas["Class"];

/** The button of a class, or what stands in its place. */
export function BookAction({ item, timeZone, booking, large }: { item: Class; timeZone: string; booking: Booking; large?: boolean }) {
  const { words, write, parts } = useInside();
  const { action, open, setOpen } = booking;
  if (action === "checking") return <Quiet>{words.checking}</Quiet>;
  if (action === "none") return booking.why ? <Quiet>{booking.why}</Quiet> : null;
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
      aria-label={(waits ? words.joinWaitlistNamed : words.bookNamed)(item.name, write.time(item.starts_at, timeZone))}
      aria-expanded={booking.signedIn && booking.people.length > 1 ? open === "who" : undefined}
      onClick={() => void booking.press()}
    >
      {waits ? words.joinWaitlist : words.book}
    </parts.Button>
  );
}

/** What opens under a class: for whom, or whether to really cancel, and how it went. */
export function BookBelow({ item, booking }: { item: Class; booking: Booking }) {
  const { words, parts, own } = useInside();
  const { open, setOpen, left, mine, name, busy, run, drop, error } = booking;
  const mineToCancel = mine.filter((b) => b.can_cancel);
  return (
    <>
      {open === "who" && (
        <View style={[{ gap: 12, paddingTop: 20, paddingBottom: 8 }, own("panel")]}>
          <Strong>{words.forWhom}</Strong>
          <Row style={own("buttons")}>
            {left.map((who) => (
              <parts.Button key={who.id} busy={busy} onClick={() => void run(who.id)}>{who.name}</parts.Button>
            ))}
            <parts.Button kind="link" onClick={() => setOpen(null)}>{words.noThanks}</parts.Button>
          </Row>
          {mineToCancel.map((b) => (
            <parts.Button key={b.id} kind="link" busy={busy} onClick={() => void drop(b.id)}>{words.cancelNamed(item.name, name(b.person_id))}</parts.Button>
          ))}
        </View>
      )}
      {open === "cancel" && (
        <View style={[{ gap: 16, paddingTop: 20, paddingBottom: 8 }, own("panel")]}>
          {mineToCancel.map((b) => (
            <CancelAsk key={b.id} booking={b} who={mine.length > 1 ? name(b.person_id) : undefined} busy={busy} onCancel={() => void drop(b.id)} onKeep={() => setOpen(null)} />
          ))}
        </View>
      )}
      {error && <parts.Problem error={error} />}
      <Status>{booking.checking ?? booking.said}</Status>
    </>
  );
}

/** Says what a cancellation costs before it is made. */
export function CancelAsk(props: { booking: Schemas["MemberBooking"]; who?: string; busy: boolean; onCancel: () => void; onKeep: () => void }) {
  const { words, parts, own } = useInside();
  const { booking: b } = props;
  return (
    <View style={{ gap: 12 }}>
      <View>
        <Strong>{words.cancelAsk(props.who ? `${b.name}, ${props.who}` : b.name)}</Strong>
        <Quiet>{costOf(b) ?? words.cancelFree}</Quiet>
      </View>
      <Row style={[{ gap: 20 }, own("buttons")]}>
        <parts.Button busy={props.busy} onClick={props.onCancel}>{words.cancelDo}</parts.Button>
        <parts.Button kind="link" onClick={props.onKeep}>{words.keep}</parts.Button>
      </Row>
    </View>
  );
}

export type BookButtonProps = ElementProps & {
  /** A class from `useSchedule`. */
  item: Class;
  /** The `time_zone` of the timetable it came from. */
  timeZone: string;
};

/** Books one class. Asks somebody to sign in first when they have not. */
export function BookButton({ item, timeZone, style }: BookButtonProps) {
  const booking = useBooking(item, timeZone);
  return (
    <Frame style={[{ alignItems: "flex-start" }, style]} state={booking.error ? "problem" : booking.action}>
      <BookAction item={item} timeZone={timeZone} booking={booking} />
      <BookBelow item={item} booking={booking} />
    </Frame>
  );
}
