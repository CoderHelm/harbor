import type { Schemas } from "@harborforclubs/client";
import { useEffect, useState } from "react";
import { addDays } from "./format.ts";
import { useClub, useSchedule } from "./hooks.ts";
import { useCarried } from "./provider.ts";

const WEEK = 604_800_000;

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
  useEffect(() => {
    if (!carried || !today || !/^\d{4}-\d\d-\d\d$/.test(carried)) return;
    const weeks = Math.floor((Date.parse(carried) - Date.parse(today)) / WEEK);
    if (weeks > 0 && weeks < 53) setFrom(addDays(today, weeks * 7));
    if (weeks >= 0) setDay(carried);
  }, [carried, today]);

  const first = from ?? table?.from ?? today;
  const days = first ? Array.from({ length: 7 }, (_, n) => addDays(first, n)) : [];
  const on = day && days.includes(day) ? day : first;
  const move = (by: number) => {
    if (!first) return;
    const next = addDays(first, by);
    setFrom(next === today ? undefined : next);
    setDay(undefined);
  };
  return {
    club, clubs, choose, fixed, days, setDay,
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
