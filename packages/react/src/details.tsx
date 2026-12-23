import { useBooking } from "@harborforclubs/hooks";
import { BookAction, BookBelow, type BookButtonProps } from "./book.tsx";
import { Frame } from "./frame.tsx";
import { Facts } from "./plans.tsx";
import { useInside } from "./provider.tsx";

export type ClassDetailsProps = BookButtonProps & {
  /** The heading level of its name, 2 when left out. */
  level?: 1 | 2 | 3;
};

/** One class with everything about it, and a button to book. For a page or a window of its own. */
export function ClassDetails({ item, timeZone, className, level = 2 }: ClassDetailsProps) {
  const { p, words, write } = useInside();
  const booking = useBooking(item, timeZone);
  const Name = `h${level}` as "h2";
  const [booked, waiting] = [booking.names("booked"), booking.names("waiting")];
  const left = item.state === "cancelled" ? words.cancelled : item.places_left > 0 ? words.placesLeft(item.places_left, item.places) : item.state === "waitlist" ? words.waitlistOpen : words.full;
  return (
    <Frame className={className} state={booking.error ? "problem" : booking.action}>
      <Name {...p("title")}><bdi>{item.name}</bdi></Name>
      <p {...p("lead")}><bdi>{item.group}</bdi></p>
      {item.description && <p {...p("about")}>{item.description}</p>}
      <Facts
        rows={[
          [words.day, write.longDay(item.date)],
          [words.time, words.fromTo(write.time(item.starts_at, timeZone), write.time(item.ends_at, timeZone))],
          item.coach && [words.coach, <bdi>{item.coach}</bdi>],
          item.room && [words.room, <bdi>{item.room}</bdi>],
          [words.places, <>{left}{(booked || waiting) && <span {...p("quiet")}>{booked ? words.bookedFor(booked) : words.waitingFor(waiting)}</span>}</>],
        ]}
      />
      <div {...p("buttons")}><BookAction item={item} timeZone={timeZone} booking={booking} large /></div>
      <BookBelow item={item} booking={booking} />
    </Frame>
  );
}
