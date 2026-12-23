import { useBooking } from "@harborforclubs/hooks";
import { Text, View } from "react-native";
import { Facts } from "./block.tsx";
import { BookAction, BookBelow, type BookButtonProps } from "./book.tsx";
import { Frame, Quiet, Row, Title, useType } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type ClassDetailsProps = BookButtonProps;

/** One class with everything about it, and a button to book. For a screen of its own. */
export function ClassDetails({ item, timeZone, style }: ClassDetailsProps) {
  const { words, write, colors, own } = useInside();
  const type = useType();
  const booking = useBooking(item, timeZone);
  const [booked, waiting] = [booking.names("booked"), booking.names("waiting")];
  const left = item.state === "cancelled" ? words.cancelled : item.places_left > 0 ? words.placesLeft(item.places_left, item.places) : item.state === "waitlist" ? words.waitlistOpen : words.full;
  return (
    <Frame style={style} state={booking.error ? "problem" : booking.action}>
      <Title>{item.name}</Title>
      <Quiet style={[{ fontSize: 17, lineHeight: 24 }, own("lead")]}>{item.group}</Quiet>
      {item.description && <Text style={[type(16), { color: colors.text, marginTop: 14 }, own("about")]}>{item.description}</Text>}
      <View style={{ marginTop: 20, marginBottom: 20, borderTopWidth: 1, borderColor: colors.ink }}>
        <Facts
          rows={[
            [words.day, write.longDay(item.date)],
            [words.time, words.fromTo(write.time(item.starts_at, timeZone), write.time(item.ends_at, timeZone))],
            item.coach && [words.coach, item.coach],
            item.room && [words.room, item.room],
            [words.places, left, booked ? words.bookedFor(booked) : waiting ? words.waitingFor(waiting) : undefined],
          ]}
        />
      </View>
      <Row><BookAction item={item} timeZone={timeZone} booking={booking} large /></Row>
      <BookBelow item={item} booking={booking} />
    </Frame>
  );
}
