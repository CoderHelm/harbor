import type { Schemas } from "@harborforclubs/client";
import { useBooking, useWeek } from "@harborforclubs/hooks";
import { BookAction, BookBelow } from "./book.tsx";
import { Age, ClubChoice, type ElementProps, Frame } from "./frame.tsx";
import { useInside } from "./provider.tsx";

export type ScheduleProps = ElementProps & {
  /** The heading level of the day, 2 when left out. */
  level?: 1 | 2 | 3;
  /** Only the classes this says yes to. */
  only?: (item: Schemas["Class"]) => boolean;
};

/** A club's week: a card for each day, and that day's classes with a button to book. */
export function Schedule({ className, level = 2, only }: ScheduleProps) {
  const { p, words, write, parts } = useInside();
  const week = useWeek(only);
  const { day, classes, club, error } = week;
  if (!day) {
    return <Frame className={className} state={error ? "problem" : "loading"}>{error ? <parts.Problem error={error} onRetry={week.reload} /> : <parts.Loading />}</Frame>;
  }
  const Title = `h${level}` as "h2";
  return (
    <Frame className={className} state={classes ? (error ? "old" : "ready") : error ? "problem" : "loading"}>
      <div {...p("top")}>
        <div>
          <Title {...p("title")} aria-live="polite">{write.longDay(day)}</Title>
          <p {...p("lead")}>{classes ? words.classes(classes.length) : error ? "" : words.loading}</p>
        </div>
        <div {...p("week")}>
          {!week.fixed && week.clubs.length > 1 && <ClubChoice clubs={week.clubs} value={club?.id ?? ""} choose={week.choose} />}
          <parts.Button aria-label={words.earlierWeek} disabled={!week.earlier} onClick={week.earlier}>{words.earlier}</parts.Button>
          <parts.Button aria-label={words.laterWeek} onClick={week.later}>{words.later}</parts.Button>
        </div>
      </div>
      <div {...p("days")} role="group" aria-label={words.days}>
        {week.days.map((date) => (
          <parts.Day key={date} date={date} on={date === day} over={week.isOver(date)} onChoose={() => week.setDay(date)} />
        ))}
      </div>
      {classes && <Age of={week} />}
      {!classes ? (
        error ? <parts.Problem error={error} onRetry={week.reload} /> : <parts.Loading />
      ) : classes.length === 0 ? (
        <parts.Empty>{words.noClasses}</parts.Empty>
      ) : (
        <div {...p("table")} role="table" aria-label={write.longDay(day)}>
          <div {...p("head")} role="row">
            {[words.time, words.className, words.coach, words.room, words.places].map((w) => (
              <span key={w} role="columnheader">{w}</span>
            ))}
            <span role="columnheader"><span {...p("hidden")}>{words.book}</span></span>
          </div>
          {classes.map((item) => (
            <Row key={item.id} item={item} timeZone={week.timeZone} />
          ))}
        </div>
      )}
    </Frame>
  );
}

function Row({ item, timeZone }: { item: Schemas["Class"]; timeZone: string }) {
  const { p, words, parts } = useInside();
  const booking = useBooking(item, timeZone);
  const [booked, waiting] = [booking.names("booked"), booking.names("waiting")];
  const standing = (
    <>
      {item.state === "cancelled" ? null : item.places_left > 0 ? words.placesLeft(item.places_left, item.places) : words.full}
      {booked ? <span {...p("quiet")}>{words.bookedFor(booked)}</span> : waiting ? <span {...p("quiet")}>{words.waitingFor(waiting)}</span> : item.state === "waitlist" && <span {...p("quiet")}>{words.waitlistOpen}</span>}
    </>
  );
  return <parts.ClassRow item={item} timeZone={timeZone} standing={standing} action={<BookAction item={item} timeZone={timeZone} booking={booking} />} below={<BookBelow item={item} booking={booking} />} />;
}
