import type { Schemas } from "@harborforclubs/client";
import { useEffect, useState } from "react";
import { BookAction, BookBelow, useBooking } from "./book.tsx";
import { addDays } from "./format.ts";
import { ClubChoice, type ElementProps, Frame, useCarried } from "./frame.tsx";
import { useClub, useSchedule } from "./hooks.ts";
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
  const { club, clubs, choose, fixed, error: noClubs, reload } = useClub();
  const [from, setFrom] = useState<string>();
  const [day, setDay] = useState<string>();
  const [carried] = useCarried("hb_day");
  const week = useSchedule(club?.id, from ? { from, to: addDays(from, 6) } : {});
  const table = week.data;
  // The club says what today is. The browser may be in another zone.
  const [today, setToday] = useState<string>();
  useEffect(() => {
    if (table && !from) setToday(table.from);
  }, [table, from]);
  useEffect(() => {
    if (!carried || !today || !/^\d{4}-\d\d-\d\d$/.test(carried)) return;
    const weeks = Math.floor((Date.parse(carried) - Date.parse(today)) / 604_800_000);
    if (weeks > 0 && weeks < 53) setFrom(addDays(today, weeks * 7));
    if (weeks >= 0) setDay(carried);
  }, [carried, today]);

  const first = from ?? table?.from;
  if (!first) {
    const error = noClubs ?? week.error;
    return <Frame className={className}>{error ? <parts.Problem error={error} onRetry={noClubs ? reload : week.reload} /> : <parts.Loading />}</Frame>;
  }
  const days = Array.from({ length: 7 }, (_, n) => addDays(first, n));
  const on = day && days.includes(day) ? day : first;
  const list = (table?.classes ?? []).filter((c) => c.date === on && (!only || only(c)));
  const over = on === today && list.length > 0 && list.every((c) => Date.parse(c.starts_at) <= Date.now());
  const Title = `h${level}` as "h2";
  const move = (by: number) => {
    const next = addDays(first, by);
    setFrom(next === today ? undefined : next);
    setDay(undefined);
  };
  return (
    <Frame className={className}>
      <div {...p("top")}>
        <div>
          <Title {...p("title")} aria-live="polite">{write.longDay(on)}</Title>
          <p {...p("lead")}>{!table ? words.loading : over ? words.dayOver : words.classes(list.length)}</p>
        </div>
        <div {...p("week")}>
          {!fixed && clubs.length > 1 && <ClubChoice clubs={clubs} value={club?.id ?? ""} choose={choose} />}
          <parts.Button disabled={!today || first <= today} onClick={() => move(-7)}>{words.earlier}</parts.Button>
          <parts.Button onClick={() => move(7)}>{words.later}</parts.Button>
        </div>
      </div>
      <div {...p("days")} role="group" aria-label={words.days}>
        {days.map((date) => (
          <parts.Day key={date} date={date} on={date === on} onChoose={() => setDay(date)} />
        ))}
      </div>
      {week.error ? (
        <parts.Problem error={week.error} onRetry={week.reload} />
      ) : !table ? (
        <parts.Loading />
      ) : list.length === 0 ? (
        <parts.Empty>{words.noClasses}</parts.Empty>
      ) : (
        <div {...p("table")} role="table" aria-label={write.longDay(on)}>
          <div {...p("head")} role="row">
            {[words.time, words.className, words.coach, words.room, words.places].map((w) => (
              <span key={w} role="columnheader">{w}</span>
            ))}
            <span role="columnheader"><span {...p("hidden")}>{words.book}</span></span>
          </div>
          {list.map((item) => (
            <Row key={item.id} item={item} timeZone={table.time_zone} />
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
