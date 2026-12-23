import type { Schemas } from "@harborforclubs/client";
import { useBooking, useWeek } from "@harborforclubs/hooks";
import { View } from "react-native";
import { BookAction, BookBelow } from "./book.tsx";
import { Age, type ElementProps, Frame, Quiet, Row, Title } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type ScheduleProps = ElementProps & {
  /** Only the classes this says yes to. */
  only?: (item: Schemas["Class"]) => boolean;
};

/** A club's week: a card for each day, and that day's classes with a button to book. Put it in a scroll view. */
export function Schedule({ style, only }: ScheduleProps) {
  const { words, write, parts, own, colors } = useInside();
  const week = useWeek(only);
  const { day, classes, error } = week;
  if (!day) {
    return <Frame style={style} state={error ? "problem" : "loading"}>{error ? <parts.Problem error={error} onRetry={week.reload} /> : <parts.Loading />}</Frame>;
  }
  return (
    <Frame style={style} state={classes ? (error ? "old" : "ready") : error ? "problem" : "loading"}>
      <View style={[{ gap: 6, marginBottom: 20 }, own("top")]}>
        <Title>{write.longDay(day)}</Title>
        {classes && <Quiet live style={[{ fontSize: 17, lineHeight: 24 }, own("lead")]}>{words.classes(classes.length)}</Quiet>}
        {!week.fixed && week.clubs.length > 1 && (
          <Row style={{ paddingTop: 10 }}>
            {week.clubs.map((c) => (
              <parts.Button key={c.id} small aria-pressed={c.id === week.club?.id} onClick={() => week.choose(c.id)}>{c.name}</parts.Button>
            ))}
          </Row>
        )}
        <Row style={[{ paddingTop: 10 }, own("week")]}>
          <parts.Button aria-label={words.earlierWeek} disabled={!week.earlier} onClick={week.earlier}>{words.earlier}</parts.Button>
          <parts.Button aria-label={words.laterWeek} onClick={week.later}>{words.later}</parts.Button>
        </Row>
      </View>
      <View accessibilityLabel={words.days} style={[{ flexDirection: "row", gap: 6, marginBottom: 12 }, own("days")]}>
        {week.days.map((date) => (
          <parts.Day key={date} date={date} on={date === day} over={week.isOver(date)} onChoose={() => week.setDay(date)} />
        ))}
      </View>
      {classes && <Age of={week} />}
      {!classes ? (
        error ? <parts.Problem error={error} onRetry={week.reload} /> : <parts.Loading />
      ) : classes.length === 0 ? (
        <parts.Empty>{words.noClasses}</parts.Empty>
      ) : (
        <View style={{ borderTopWidth: 1, borderColor: colors.ink }}>
          {classes.map((item) => <ClassOf key={item.id} item={item} timeZone={week.timeZone} />)}
        </View>
      )}
    </Frame>
  );
}

function ClassOf({ item, timeZone }: { item: Schemas["Class"]; timeZone: string }) {
  const { words, parts } = useInside();
  const booking = useBooking(item, timeZone);
  const [booked, waiting] = [booking.names("booked"), booking.names("waiting")];
  const lines = [
    item.state === "cancelled" ? null : item.places_left > 0 ? words.placesLeft(item.places_left, item.places) : words.full,
    booked ? words.bookedFor(booked) : waiting ? words.waitingFor(waiting) : item.state === "waitlist" ? words.waitlistOpen : null,
  ];
  const standing = lines.map((line) => line && <Quiet key={line}>{line}</Quiet>);
  return <parts.ClassRow item={item} timeZone={timeZone} standing={standing} action={<BookAction item={item} timeZone={timeZone} booking={booking} />} below={<BookBelow item={item} booking={booking} />} />;
}
