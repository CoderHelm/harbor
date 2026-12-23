import type { Schemas } from "@harborforclubs/client";
import { useEffect, useRef, useState } from "react";
import { addDays, dayIn } from "./format.ts";
import { useClub, useSchedule } from "./hooks.ts";
import { useCarried, useInside } from "./provider.ts";

const WEEK = 604_800_000;

/** What day it is at the club. It goes on while a page stays open, and is empty until the browser has looked. */
function useClubDay(zone: string | undefined): string | undefined {
  const { host } = useInside();
  const [day, set] = useState<string>();
  useEffect(() => {
    if (!zone) return;
    const look = () => set(dayIn(zone));
    look();
    const timer = setInterval(look, 30_000);
    const stop = host.watch(look);
    return () => {
      clearInterval(timer);
      stop();
    };
  }, [zone, host]);
  return day;
}

/** A club's week, a day at a time, without a look. `only` leaves out classes. */
export function useWeek(only?: (item: Schemas["Class"]) => boolean) {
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
  const clubDay = useClubDay(table?.time_zone);
  const seen = useRef(clubDay);
  const askAgain = week.reload;
  useEffect(() => {
    if (seen.current && clubDay !== seen.current) askAgain();
    seen.current = clubDay;
  }, [clubDay, askAgain]);
  /** A page that was open over midnight, or a copy without a network, still has a day that is over. */
  const isOver = (date: string) => clubDay !== undefined && date < clubDay;
  useEffect(() => {
    if (!carried || !today || !/^\d{4}-\d\d-\d\d$/.test(carried)) return;
    const weeks = Math.floor((Date.parse(carried) - Date.parse(today)) / WEEK);
    if (weeks > 0 && weeks < 53) setFrom(addDays(today, weeks * 7));
    if (weeks >= 0) setDay(carried);
  }, [carried, today]);

  const first = from ?? table?.from ?? today;
  const days = first ? Array.from({ length: 7 }, (_, n) => addDays(first, n)) : [];
  const on = day && days.includes(day) && !isOver(day) ? day : (days.find((d) => !isOver(d)) ?? first);
  const move = (by: number) => {
    if (!first) return;
    const next = addDays(first, by);
    setFrom(next === today ? undefined : next);
    setDay(undefined);
  };
  return {
    club, clubs, choose, fixed, days, isOver,
    /** A day that is over cannot be chosen. */
    setDay: (date: string) => void (isOver(date) || setDay(date)),
    /** The day that is shown, once the club has said what today is. */
    day: on,
    classes: table?.classes.filter((c) => c.date === on && (!only || only(c))),
    timeZone: table?.time_zone ?? club?.time_zone ?? "UTC",
    earlier: today && first && first > today ? () => move(-7) : undefined,
    later: () => move(7),
    asOf: week.asOf,
    error: table ? week.error : (noClubs ?? week.error),
    reload: noClubs ? reload : week.reload,
  };
}
