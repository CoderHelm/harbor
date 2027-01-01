import { type MouseEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { choose, useEvery, useToday } from "../../../club";
import { count, many } from "../../../format";
import { useMay } from "../../../session";
import { Button, Choose, DateField, Dialog, Empty, Failed, Icon, IconButton, Menu, Page, Segments, useKeys } from "../../../ui";
import { AwayPanel } from "../away";
import { useByRegion, useScope } from "../../../scope";
import { ColumnsButton } from "../../../ui/table";
import type { Schemas } from "../../../api";
import { ClassForm, type Start } from "../class-form";
import { dayName, daySpan, longDay, shortDay, spanKey, useLists, useNarrow, useOneClub, useSpan } from "../data";
import { clock, dayOf, elsewhere, heldBy, hourOf, hoursOf, lanes, localOf, minutesOf, type Place, type Session, shift, startOf, week, weekday } from "../plan";
import { HoldForm } from "../hold-form";
import { Publish } from "../publish";
import { SessionPanel } from "../session";
import { Agenda } from "./agenda";
import { ClubDay } from "./clubs";
import type { Kinds } from "./block";
import { type CoachRow, CoachRows, freeUntil } from "./coach-rows";
import { CoverPanel } from "./cover";
import { GuestLine, useGuest } from "./guest";
import type { Handling } from "./hands";
import { Hint } from "./hint";
import { grouped } from "./layout";
import { Month, monthSessions, turnMonth, useMonth } from "./month";
import { hoursAt, withClosed } from "./plans";
import { PublishChosen } from "./publish-chosen";
import { ClassRows, useClassColumns } from "./rows";
import { Shape } from "./shape";
import { type Column, TimeGrid } from "./time-grid";
import { byStart, counted, type Crew, crews, has, matching, type Side, sides, type Trouble, troubles, useView, type View, views } from "./view";
import { type Row, WeekRows } from "./week-rows";
import { type Doing, useWork } from "./work";
import "./calendar.css";

const viewWords: Record<View, string> = { day: "Day", week: "Week", month: "Month", list: "List" }, sideWords: Record<Side, string> = { room: "By room", coach: "By coach", time: "By time", club: "By club" }, zoomWords = ["Lines every 60 min", "Lines every 30 min", "Lines every 15 min"];
const monthName = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric", timeZone: "UTC" });
const FOLDED = "harbor-calendar-folded";
/** Classes without anybody stand with those who teach. */
const crewOf = (r: CoachRow): Crew => (!r.coach || r.sessions.some((s) => s.state !== "cancelled") ? "teaching" : r.busy.some((b) => !b.club) ? "away" : "free");
const order = Object.keys(crews) as Crew[];
/** So few rooms are seen at once, and need no headings. */
const FEW = 8;

/** The classes of a club. A day or a week, by room, by coach or by time, and it is worked in where it stands. */
export function Calendar() {
  const guest = useGuest(), { clubs, club, id } = useOneClub(guest.club, guest.turn), here = useToday(id), chosenView = useView(here), v = chosenView.by === "club" && (chosenView.view !== "day" || clubs.length < 2) ? { ...chosenView, by: "room" as Side } : chosenView, phone = useNarrow(), root = useRef<HTMLDivElement>(null), [slim, setSlim] = useState(false), [seeking, setSeeking] = useState(false);
  const { day, set } = v, days = useMemo(() => week(day), [day]), from = days[0]!, to = days[6]!;
  const span = useSpan(id, from, to), lists = useLists(id), writes = useMay("schedule.write") && !guest.id;
  const [adding, setAdding] = useState<Start>(), [publishing, setPublishing] = useState(false), [away, setAway] = useState<{ id: string; name: string }>(), [asking, setAsking] = useState<"date" | "filters">(), [choosing, setChoosing] = useState(false), [making, setMaking] = useState(false), [ids, setIds] = useState<Set<string>>(new Set());
  const [folded, setFolded] = useState(() => new Set((localStorage.getItem(FOLDED) ?? "").split(",").filter(Boolean)));
  const view = phone ? "list" : v.view, turn = (by: number) => (view === "month" ? turnMonth(day, by) : shift(day, view === "week" || (view === "list" && !phone) ? 7 * by : by)), turned = view === "day" && v.by === "coach";
  const kinds = useMemo<Kinds>(() => new Map((lists.setup?.groups ?? []).map((g, n) => [g.id, { name: g.name, color: (n % 8) + 1 }])), [lists.setup]);
  const all = useMemo(() => span.data && withClosed(span.data), [span.data]), table = useMemo(() => new Map((all ?? []).map((s) => [s.id, s])), [all]);
  const found = useMemo(() => (all ? matching(all, v).toSorted(byStart) : []), [all, v.kinds.join(), v.rooms.join(), v.coaches.join(), v.shows.join(), v.search]);
  const inDay = useMemo(() => found.filter((s) => dayOf(s.starts_local) === day), [found, day]);
  const now = span.data?.now_local ?? `${here}T00:00`, today = dayOf(now), at = minutesOf(now), holds = useMemo(() => span.data?.holds ?? [], [span.data]), filtered = found.length !== all?.length;
  const chosen = useMemo(() => [...ids].flatMap((x) => table.get(x) ?? []), [ids, table]), clear = () => { setIds(new Set()); setChoosing(false); };
  const work = useWork({ timetable: span.data, queryKey: spanKey(id, from, to), lists, chosen, clear });
  const open = (sessionId: string) => { setAway(undefined); set({ class: sessionId, cover: undefined }); };
  const leave = useCallback((c: { id: string; name: string }) => { set({ class: undefined, cover: undefined }); setAway(c); }, [set]);
  const pick = (more: string[]) => setIds((was) => { const next = new Set(was), off = more.every((x) => next.has(x)); for (const x of more) if (off) next.delete(x); else next.add(x); return next; });
  const [held, setHeld] = useState<Schemas["Hold"]>();
  const press = (sessionId: string, e: MouseEvent) => { const hold = holds.find((h) => h.id === sessionId); if (hold) setHeld(hold); else if (writes && (choosing || e.metaKey || e.ctrlKey || e.shiftKey) ) pick([sessionId]); else open(sessionId); };
  // The panel takes room from the calendar, and the class it is about stays in sight.
  useEffect(() => { const n = requestAnimationFrame(() => requestAnimationFrame(() => root.current?.querySelector(".cal-entry[aria-current], .cal-block[aria-current], .cal-bar[aria-current]")?.scrollIntoView({ block: "nearest", inline: "nearest" }))); return () => cancelAnimationFrame(n); }, [v.open]);
  // Opened from a link, it is not there before the classes are.
  const drawn = Boolean(span.data) && lists.ready;
  useEffect(() => { const n = requestAnimationFrame(() => requestAnimationFrame(() => root.current?.querySelector(".cal-block[aria-current]")?.scrollIntoView({ block: "center", inline: "nearest" }))); return () => cancelAnimationFrame(n); }, [drawn]);
  const inWeek = view === "week" || (view === "list" && !phone), before = view === "month" ? "Month before" : inWeek ? "Week before" : "Day before", after = view === "month" ? "Next month" : inWeek ? "Next week" : "Next day";
  const scope = useScope(), toClub = (x: string) => { choose(x); set({ by: "room", q: undefined }); };
  useEvery(view === "day" && v.by === "club", toClub);
  useByRegion(view === "day" && v.by === "club");
  // Beside an open panel the tools stay in one row.
  useEffect(() => { const el = root.current!, watch = new ResizeObserver(() => setSlim(el.clientWidth < 1000)); watch.observe(el); return () => watch.disconnect(); }, []);
  const byId = useCallback((x: string) => table.get(x), [table]);

  const words = (s: Session | undefined, p: Place) => {
    const where = p.space_id ? lists.rooms.get(p.space_id) : undefined, who = p.staff[0] && lists.coaches.find((c) => c.id === p.staff[0])?.name, others = s && ids.size > 1 && ids.has(s.id);
    return [view === "week" && dayName(dayOf(localOf(p.start)), true), `${clock(p.start % 1440)} to ${clock((p.start % 1440) + p.minutes)}`, others ? many(ids.size, "class", "classes") : v.by === "coach" ? who ?? "No coach" : where].filter(Boolean).join(", ");
  };
  const handling: Handling = {
    byId, may: (s) => writes && s.state !== "cancelled" && startOf(s) > at, check: work.check, words, drop: work.drop, choose: (more) => { if (writes) setIds((was) => new Set([...was, ...more])); },
    ...(writes ? { draw: (p: Place) => setAdding({ local: localOf(p.start), space: p.space_id, coach: p.staff[0], minutes: p.minutes }) } : {}),
  };
  useKeys([
    { key: "t", says: "Today", run: () => set({ day: undefined }) },
    { key: "]", says: after, run: () => set({ day: turn(1) }) }, { key: "[", says: before, run: () => set({ day: turn(-1) }) },
    { key: "g", says: "Go to a date", run: () => setAsking("date") },
    ...views.map((x, n) => ({ key: String(n + 1), says: viewWords[x], run: () => set({ view: x }) })),
    { key: "r", says: "By room", run: () => set({ by: "room" }) }, { key: "c", says: "By coach", run: () => set({ by: "coach" }) }, { key: "h", says: "By time", run: () => set({ by: "time" }) },
    { key: "+", says: "Closer", run: () => set({ zoom: String(Math.min(2, v.zoom + 1)) }) }, { key: "-", says: "Further away", run: () => set({ zoom: String(Math.max(0, v.zoom - 1)) }) },
    ...(writes ? [
      { key: "n", says: "Add a class", run: () => setAdding({ local: `${day}T09:00` }) },
      { key: "x", says: "Choose the class in focus", run: () => { const x = (document.activeElement as HTMLElement | null)?.dataset.id; if (x && table.has(x)) pick([x]); } },
      { key: "a", says: "Choose every class shown", run: () => { if (view !== "month" && v.by !== "club") pick((inWeek ? found : inDay).map((s) => s.id)); } },
    ] : []),
  ]);

  const hours = useMemo(() => hoursOf([...(all ?? []).map((s) => ({ start: startOf(s), minutes: s.minutes })), ...holds.map((h) => ({ start: minutesOf(h.starts_local), minutes: h.minutes }))]), [all, holds]);
  /** The rooms in their groups, such as studios, pools and courts. */
  const rooms = useMemo(() => {
    const names = new Map((lists.setup?.space_kinds ?? []).map((k) => [k.code, k.name])), its = lists.spaces.filter((r) => !v.rooms.length || v.rooms.includes(r.id)).map((r) => ({ id: r.id, name: r.name, group: names.get(r.kind) ?? "Other rooms" }));
    const order = [...new Set(its.map((r) => r.group))];
    return order.length > 1 && its.length > FEW ? order.flatMap((g) => its.filter((r) => r.group === g)) : its.map((r) => ({ ...r, group: "" }));
  }, [lists.setup, lists.spaces, v.rooms.join()]);
  const busyOnly = v.busyOnly || filtered, others = useMemo(() => elsewhere({ sessions: all ?? [], holds }, lists.rooms), [all, holds, lists.rooms]);
  const columns = useMemo<Column[]>(() => {
    if (view === "week") return days.map((d) => ({ key: d, day: d, name: longDay(d), head: <button type="button" onClick={() => set({ view: "day", day: d })}>{dayName(d, true)} <b>{Number(d.slice(8))}</b></button>, now: d === today, sessions: found.filter((s) => dayOf(s.starts_local) === d), holds: [] }));
    if (v.by === "time") return [{ key: day, day, name: longDay(day), sub: many(inDay.length, "class", "classes"), sessions: inDay, holds: [] }];
    const by = grouped(inDay, (s) => s.space_id ?? ""), known = new Set(rooms.map((r) => r.id));
    const its = [...rooms.map((r) => ({ ...r, space: r.id as string | null })), ...[...by.keys()].filter((k) => !known.has(k)).map((k) => ({ id: k, name: lists.rooms.get(k) ?? "No room", group: "", space: k || null }))];
    return its.map((r) => { const sessions = by.get(r.id) ?? [], kept = holds.filter((h) => h.space_id === r.id && dayOf(h.starts_local) === day), booked = kept.filter((h) => h.booking_id).length; return { key: r.id, space: r.space, name: r.name, group: r.group, day, sub: sessions.length ? many(sessions.length, "class", "classes") : booked ? many(booked, "booking") : "No classes", sessions, holds: kept, others: others.get(r.id)?.filter((x) => dayOf(x.starts_local) === day) }; }).filter((c) => !busyOnly || c.sessions.length > 0 || (!filtered && c.holds.some((h) => h.booking_id)));
  }, [view, v.by, day, days, found, inDay, holds, others, rooms, lists.rooms, today, busyOnly, filtered, set]);
  const rows = useMemo<Row[]>(() => {
    if (view !== "week" || v.by === "time") return [];
    const booked = new Set<string>(), by = new Map<string, Row>(), row = (key: string, name: string) => { let r = by.get(key); if (!r) by.set(key, r = { key, name, days: days.map(() => []) }); return r; }, sum = (r: Row) => r.days.reduce((n, d) => n + d.length, 0);
    if (v.by === "room") for (const r of rooms) {
      // What members booked in it stands with what is on in the rooms that touch it.
      const own = holds.filter((h) => h.booking_id && h.space_id === r.id).map((h) => ({ id: h.id, room: heldBy(h), name: h.kind_name, starts_local: h.starts_local, minutes: h.minutes, setup_minutes: h.setup_minutes, turnover_minutes: h.turnover_minutes, hold: h }));
      const its = own.length ? [...own, ...(others.get(r.id) ?? [])] : others.get(r.id);
      if (own.length) booked.add(r.id);
      row(r.id, r.name).others = its && days.map((d) => its.filter((x) => dayOf(x.starts_local) === d));
    }
    for (const s of found) {
      const n = days.indexOf(dayOf(s.starts_local));
      if (n < 0) continue;
      if (v.by === "room") row(s.space_id ?? "", s.space ?? "No room").days[n]!.push(s);
      else if (!s.staff.length) row("", "No coach").days[n]!.push(s);
      else for (const x of s.staff) row(x.instructor_id, x.name).days[n]!.push(s);
    }
    const out = [...by.values()].map((r) => ({ ...r, sub: sum(r) ? many(sum(r), "class", "classes") : "No classes" }));
    if (v.by === "coach") return out.sort((a, b) => Number(b.key === "") - Number(a.key === "") || a.name.localeCompare(b.name));
    const group = new Map(rooms.map((r) => [r.id, r.group])), kept = busyOnly ? out.filter((r) => sum(r) > 0 || (!filtered && booked.has(r.key))) : out;
    if (!rooms.some((r) => r.group)) return kept;
    return [...grouped(kept, (r) => group.get(r.key) || "Other rooms")].flatMap(([name, its]) => [{ key: name, name, sub: `${many(its.length, "room", "rooms")}, ${many(its.reduce((n, r) => n + sum(r), 0), "class", "classes")}`, days: [], group: { folded: folded.has(name) } }, ...(folded.has(name) ? [] : its)]);
  }, [view, v.by, days, found, holds, others, rooms, busyOnly, filtered, folded]);
  const coachRows = useMemo<CoachRow[]>(() => {
    if (!turned || !span.data) return [];
    const by = new Map<string, Session[]>(), none = inDay.filter((s) => !s.staff.length), lane = lanes(none, startOf, (s) => startOf(s) + s.minutes), busy = grouped(span.data.busy.filter((b) => dayOf(b.starts_local) === day), (b) => b.instructor_id);
    for (const s of inDay) for (const x of s.staff) { const its = by.get(x.instructor_id); if (its) its.push(s); else by.set(x.instructor_id, [s]); }
    const nobody = [...grouped(none, (s) => lane.get(s)!.lane)].map(([n, sessions]): CoachRow => ({ key: `nobody ${n}`, name: "No coach", sub: many(sessions.length, "class", "classes"), sessions, busy: [] }));
    const its = lists.coaches.filter((c) => by.has(c.id) || (!filtered && hoursAt(c, id, weekday(day)).length > 0) || (filtered && v.free !== undefined)).map((c): CoachRow => ({ key: c.id, name: c.name, sub: by.has(c.id) ? many(by.get(c.id)!.length, "class", "classes") : "No classes", coach: c, sessions: by.get(c.id) ?? [], busy: busy.get(c.id) ?? [] }));
    // Who teaches comes first, then who is free, then who is away.
    if (v.free === undefined) return [...nobody, ...its.toSorted((a, b) => order.indexOf(crewOf(a)) - order.indexOf(crewOf(b)))];
    // Whoever is looked for has nothing else then, whatever the filter hides.
    const whole = grouped(span.data.sessions.filter((s) => dayOf(s.starts_local) === day).flatMap((s) => s.staff.map((x) => ({ who: x.instructor_id, s }))), (x) => x.who);
    return its.flatMap((r) => { const until = freeUntil({ ...r, sessions: (whole.get(r.key) ?? []).map((x) => x.s) }, id, day, v.free!); return until === null ? [] : [{ row: { ...r, sub: `Free until ${clock(until % 1440)}` }, until }]; }).sort((a, b) => b.until - a.until).map((x) => x.row);
  }, [turned, span.data, inDay, lists.coaches, id, day, filtered, v.free]);
  const counts = useMemo(() => { const out = new Map<string, number>(); for (const s of found) if (s.state !== "cancelled") out.set(dayOf(s.starts_local), (out.get(dayOf(s.starts_local)) ?? 0) + 1); return out; }, [found]);
  /** By time holds only as long as the classes of one moment can be read side by side. */
  const crowd = useMemo(() => (v.by !== "time" || view === "list" ? 0 : Math.max(0, ...columns.map((c) => Math.max(0, ...[...lanes(c.sessions, startOf, (s) => startOf(s) + s.minutes).values()].map((l) => l.lane + 1))))), [v.by, view, columns]);
  const fits = view === "week" ? 4 : 12;

  const month = useMonth(id, day, view === "month"), ofMonth = useMemo(() => (view === "month" ? matching(monthSessions(month.weeks), v).toSorted(byStart) : []), [view, month.weeks, v.kinds.join(), v.rooms.join(), v.coaches.join(), v.shows.join(), v.search]);
  const look = useClassColumns(kinds, now);
  const inView = view === "month" ? ofMonth.filter((s) => s.starts_local.startsWith(day.slice(0, 7))) : inWeek ? found : inDay, on = inView.filter((s) => s.state !== "cancelled"), ahead = inView.filter((s) => startOf(s) > at), planned = span.data?.planned ?? 0;
  const toggle = (name: "kind" | "show", its: string[], one: string) => set({ [name]: its.includes(one) ? its.filter((x) => x !== one) : [...its, one] });
  const number = (t: Trouble) => ahead.filter((s) => has(s, t)).length, open1 = number("cover") + number("coach");
  // Whoever only looks at the schedule sees which classes they are. The list with who is free is for whoever may give them.
  const toCover = () => set(writes ? { cover: "yes", class: undefined } : { show: ["cover", "coach"] });
  const title = inWeek ? daySpan(from, to) : view === "month" ? monthName.format(new Date(`${day}T00:00:00Z`)) : phone || slim ? `${dayName(day, true)}, ${shortDay(day)}` : longDay(day);
  const clearFilters = () => set({ kind: "", show: undefined, q: undefined, room: undefined, coach: undefined, free: undefined });
  const chips: [string, string, () => void][] = [
    ...v.kinds.map((k): [string, string, () => void] => [k, kinds.get(k)?.name ?? "Class type", () => toggle("kind", v.kinds, k)]), ...v.shows.map((t): [string, string, () => void] => [t, troubles[t], () => toggle("show", v.shows, t)]),
    ...(turned && v.free !== undefined ? [["free", `Free at ${v.free % 60 ? clock(v.free) : hourOf(v.free / 60)}`, () => set({ free: undefined })] as [string, string, () => void]] : []),
  ];
  const fold = (name: string) => setFolded((was) => { const next = new Set(was); if (!next.delete(name)) next.add(name); localStorage.setItem(FOLDED, [...next].join()); return next; });
  const views1 = views.map((x) => ({ value: x, name: viewWords[x] })), sides1 = sides.filter((x) => x !== "club" || (view === "day" && clubs.length > 1)).map((x) => ({ value: x, name: slim ? sideWords[x].replace("By ", "").replace(/^./, (a) => a.toUpperCase()) : sideWords[x] }));

  const crew = v.free === undefined ? v.crew : undefined, crewed = useMemo(() => (crew ? coachRows.filter((r) => crewOf(r) === crew) : coachRows), [coachRows, crew]), persons = coachRows.filter((r) => r.coach);

  let body: ReactNode;
  const again = () => { void span.refetch(); lists.again(); month.again(); };
  if (lists.error ?? (view === "month" ? month.error : span.error)) body = <Failed error={lists.error ?? month.error ?? span.error} again={again} />;
  else if (view === "day" && v.by === "club") body = <ClubDay label={`${title}, by club`} day={day} clubs={scope.kind === "club" ? clubs : scope.clubs} v={v} onClub={toClub} />;
  else if (view === "month" && lists.ready) body = <Month label={title} day={day} weeks={month.weeks} sessions={ofMonth} now={now} kinds={kinds} onDay={(d) => set({ view: "day", day: d })} />;
  // The classes of another week are never shown under these days.
  else if (guest.waits || !span.data || span.isPlaceholderData || !lists.ready) body = <Shape names={v.by === "room" && view !== "list" ? rooms.map((r) => r.name) : []} heads={view === "day" || phone ? [""] : days.map((d) => `${dayName(d, true)} ${Number(d.slice(8))}`)} />;
  else if (view === "list" && phone) body = <Agenda day={day} sessions={inDay} now={now} kinds={kinds} open={v.open} counts={counts} onDay={(d) => set({ day: d })} onOpen={open} />;
  else if (!inView.length && filtered && !(turned && v.free !== undefined)) body = <Empty title="No class matches" action={<Button onClick={clearFilters}>Clear filters</Button>} />;
  else if (view === "list") body = <ClassRows label={title} sessions={found} now={now} kinds={kinds} look={look} sort={v.sort} chosen={ids} choose={writes ? setIds : undefined} open={v.open} onSort={(x) => set({ sort: x })} onOpen={open} />;
  else if (turned) body = crewed.length ? <CoachRows label={`${title}, by coach`} day={day} rows={crewed} club={id} hours={hours} zoom={v.zoom} now={now} kinds={kinds} open={v.open} chosen={ids} free={v.free} handling={handling} onPress={press} onAway={writes ? leave : undefined} onFree={(m) => set({ free: v.free === m ? undefined : String(m) })} /> : <Empty title={v.free !== undefined ? "Nobody is free then" : crew === "away" ? "Nobody is away" : crew === "free" ? "Everybody who works teaches" : "Nobody works on this day"} action={(v.free !== undefined || crew) && <Button onClick={() => set({ free: undefined, who: undefined })}>Show everybody</Button>} />;
  else if (view === "week" && v.by !== "time") body = <WeekRows key={v.by} label={`${title}, ${sideWords[v.by].toLowerCase()}`} first={v.by === "room" ? "Room" : "Coach"} days={days.map((d) => ({ day: d, head: <button type="button" onClick={() => set({ view: "day", day: d })}>{dayName(d, true)} <b>{Number(d.slice(8))}</b><span>{count(counts.get(d) ?? 0)}</span></button> }))} rows={rows} now={now} kinds={kinds} open={v.open} chosen={ids} lines={v.lines} by={v.by === "coach" ? "coach" : "room"} handling={handling} onPress={press} onFold={fold} />;
  else if (crowd > fits) body = <Empty title={`${crowd} classes at the same time`} action={<Button onClick={() => set({ by: "room" })}>Show by room</Button>}>That is more than fit side by side. Choose a class type, or look at it by room.</Empty>;
  else body = <TimeGrid key={`${view} ${v.by}`} label={`${title}, ${sideWords[v.by].toLowerCase()}`} columns={columns} least={view === "week" ? Math.max(150, crowd * 88) : v.by === "time" ? Math.max(600, crowd * 116) : 132} block={v.by === "time" && view === "day" ? 112 : 76} hours={hours} zoom={v.zoom} now={now} kinds={kinds} tells={v.by === "time" ? "room" : "coach"} open={v.open} chosen={ids} handling={handling} onPress={press} onRest={(c) => set({ view: "day", by: "room", day: c.day })} />;

  const statuses = Object.entries(troubles) as [Trouble, string][], finds = v.by === "club" ? "Find a club" : "Find a class, room or coach";
  const kindItems = [...kinds].map(([key, k]) => ({ name: k.name, on: v.kinds.includes(key), do: () => toggle("kind", v.kinds, key) })), statusItems = statuses.map(([key, name]) => ({ name, on: v.shows.includes(key), do: () => toggle("show", v.shows, key) }));
  return (
    <Page
      fill title={title}
      beside={<nav className="cal-steps" aria-label="Dates">{!phone && <><IconButton icon="back" label={before} onClick={() => set({ day: turn(-1) })} /><IconButton icon="next" label={after} onClick={() => set({ day: turn(1) })} /></>}{(!phone || day !== here) && <Button small onClick={() => set({ day: undefined })}>Today</Button>}{!phone && <IconButton icon="calendar" label="Go to a date" onClick={() => setAsking("date")} />}</nav>}
      actions={phone ? <><IconButton icon="filter" label={chips.length ? `Filters, ${chips.length} on` : "Filters"} onClick={() => setAsking("filters")} />{writes && <IconButton icon="plus" label="Add a class" onClick={() => setAdding({ local: `${day}T09:00` })} />}</>
        : writes && v.by !== "club" && <>{view !== "month" && view !== "list" && <Button onClick={() => setChoosing(true)}>Choose several</Button>}{planned > 0 && <Button onClick={() => setPublishing(true)}>Publish</Button>}<Button kind="main" onClick={() => setAdding({ local: `${day}T09:00` })}>Add a class</Button></>}
    >
      <div className="cal" ref={root}>
        {guest.id && <GuestLine guest={guest} club={id} />}
        {!phone && <div className="tool-row cal-tools">
          <Segments quiet label="View" value={view} options={views1} onChange={(x) => set({ view: x })} />
          {view !== "list" && view !== "month" && <Segments quiet label="Arranged" value={v.by} options={sides1} onChange={(x) => set({ by: x, free: undefined })} />}
          {slim ? <Menu label="Filters" words={<Icon name="filter" size={16} />} look="button plain small" end={false} items={[...kindItems, ...statusItems.map((x, n) => ({ ...x, line: n === 0 }))]} /> : <>
            <Menu words="Class type" look="button plain small" end={false} items={kindItems} />
            <Menu words="Status" look="button plain small" end={false} items={statusItems} />
          </>}
          {view === "list" ? <ColumnsButton columns={look.columns} layout={look.layout} onLayout={look.set} onReset={look.reset} changed={look.changed} /> : !["month", "club"].includes(view === "month" ? view : v.by) && <Menu label="How it looks" words={<Icon name="columns" size={16} />} look="button plain small" end={false} items={[
            ...(view === "week" && v.by !== "time" ? [{ name: "As many lines as it needs", on: !v.lines, do: () => set({ rows: "" }) }, { name: "One line for each class", on: v.lines === "one", do: () => set({ rows: "one" }) }, { name: "Two lines for each class", on: v.lines === "two", do: () => set({ rows: "two" }) }] : zoomWords.map((name, n) => ({ name, on: n === v.zoom, do: () => set({ zoom: String(n) }) }))),
            ...(v.by === "room" ? [{ name: "Only rooms with classes", line: true, on: v.busyOnly, do: () => set({ empty: v.busyOnly ? "all" : "no" }) }] : []),
          ]} />}
          {slim && !seeking && !v.search ? <IconButton icon="search" label={finds} onClick={() => setSeeking(true)} /> : <input type="search" className="cal-search" autoFocus={slim && seeking} placeholder={v.by === "club" ? "Club" : "Class, room or coach"} aria-label={finds} value={v.search} onChange={(e) => set({ q: e.target.value })} onBlur={() => setSeeking(false)} />}
          {chips.map(([key, name, off]) => <button type="button" key={key} className="cal-chip" aria-label={`Remove ${name}`} onClick={off}>{name}<Icon name="close" size={14} /></button>)}
          {v.by === "club" && <p className="cal-facts"><span>Classes in each hour</span><span className="cal-shade">Empty<i aria-hidden="true" />Full</span></p>}
          {v.by !== "club" && (view === "month" ? month.weeks.some((w) => w.data) : span.data && !span.isPlaceholderData) && <p className="cal-facts" role="status">
            {open1 > 0 && <button type="button" className="bad" onClick={toCover}>{slim ? `${count(open1)} no coach` : [number("cover") && `${count(number("cover"))} ${counted("cover", number("cover"))}`, number("coach") && `${count(number("coach"))} no coach`].filter(Boolean).join(", ")}</button>}
            {number("closed") > 0 && <button type="button" className="bad" aria-pressed={v.shows.includes("closed")} onClick={() => toggle("show", v.shows, "closed")}>{count(number("closed"))} {slim ? "closed" : counted("closed", number("closed"))}</button>}
            {number("planned") > 0 && <span className="cal-extra">{count(number("planned"))} not published</span>}
            <span className="cal-extra">{many(on.length, "class", "classes")}</span><span className="cal-extra">{count(on.reduce((n, s) => n + s.taken, 0))} booked</span>
          </p>}
        </div>}
        {turned && span.data && lists.ready && <div className="tool-row cal-crew">
          {v.free === undefined && <Segments quiet label="Coaches" value={crew ?? "all"} options={[{ value: "all" as const, name: `Everybody ${count(persons.length)}` }, ...order.map((x) => ({ value: x, name: `${crews[x]} ${count(persons.filter((r) => crewOf(r) === x).length)}` }))]} onChange={(x) => set({ who: x === "all" ? undefined : x })} />}
          <p><span><i />Not working</span><span><i className="away" />Away or at another club</span></p>
        </div>}
        {body}
        {(ids.size > 0 || choosing) && <div className="cal-chosen" role="region" aria-label="Chosen classes">
          <b role="status">{many(chosen.length, "class", "classes")} chosen</b>
          {([["move", "Move"], ["copy", "Copy"], ["room", "Room"], ["coach", "Coach"], ["cancel", "Cancel classes"]] as [Doing, string][]).map(([what, name]) => <Button small key={what} disabled={!chosen.length} onClick={() => work.many(what)}>{name}</Button>)}
          {chosen.some((s) => has(s, "planned") && startOf(s) > at) && <Button small onClick={() => setMaking(true)}>Publish</Button>}
          <IconButton icon="close" label="Choose none" onClick={clear} />
        </div>}
        {!phone && view !== "list" && view !== "month" && <Hint root={root} byId={byId} kinds={kinds} />}
      </div>
      {v.open && <SessionPanel key={v.open} id={v.open} guest={guest} onClose={() => set({ class: undefined })} />}
      {away && !v.open && !v.covers && <AwayPanel key={away.id} coach={away} day={day < today ? today : day} onClose={() => setAway(undefined)} />}
      {v.covers && writes && !v.open && span.data && <CoverPanel club={id} title={title} from={view === "month" ? `${day.slice(0, 7)}-01` : inWeek ? from : day} to={view === "month" ? shift(turnMonth(day, 1), -1) : inWeek ? to : day} sessions={inView} today={today} coaches={lists.coaches} setup={lists.setup} writes={writes} onOpen={(x) => set({ class: x })} onClose={() => set({ cover: undefined })} />}
      {adding && <ClassForm club={id} start={adding} onClose={() => setAdding(undefined)} />}
      {held && <HoldForm hold={held} onClose={() => setHeld(undefined)} />}
      {publishing && club && <Publish club={club} from={today} onClose={() => setPublishing(false)} />}
      {making && <PublishChosen club={id} its={chosen} sessions={all ?? []} now={now} onClose={() => setMaking(false)} onDone={() => { setMaking(false); clear(); }} />}
      {work.dialogs}
      {asking === "date" && <Dialog title="Go to a date" onClose={() => setAsking(undefined)}><DateField label="Date" value={day} onChange={(d) => { if (d) { set({ day: d }); setAsking(undefined); } }} /></Dialog>}
      {asking === "filters" && <Dialog title="Filters" onClose={() => setAsking(undefined)}><form onSubmit={(e) => { e.preventDefault(); setAsking(undefined); }}>
        <Choose label="Class type" value={v.kinds[0] ?? ""} onChange={(e) => set({ kind: e.target.value })}><option value="">Every type</option>{[...kinds].map(([key, k]) => <option key={key} value={key}>{k.name}</option>)}</Choose>
        <Choose label="Status" value={v.shows[0] ?? ""} onChange={(e) => set({ show: e.target.value || undefined })}><option value="">Every status</option>{statuses.map(([key, name]) => <option key={key} value={key}>{name}</option>)}</Choose>
        <DateField label="Date" value={day} onChange={(d) => { if (d) set({ day: d }); }} />
        {(open1 > 0 || number("closed") > 0 || (writes && planned > 0)) && <p className="cal-also">{open1 > 0 && <Button onClick={() => { setAsking(undefined); toCover(); }}>{many(open1, "class", "classes")} without a coach</Button>}{number("closed") > 0 && <Button onClick={() => { setAsking(undefined); set({ show: "closed" }); }}>{many(number("closed"), "class", "classes")} in a closed room</Button>}{writes && planned > 0 && <Button onClick={() => { setAsking(undefined); setPublishing(true); }}>Publish</Button>}</p>}
        <footer>{chips.length > 0 && <Button onClick={clearFilters}>Clear</Button>}<Button type="submit" kind="main">Show {many(inDay.length, "class", "classes")}</Button></footer></form>
      </Dialog>}
    </Page>
  );
}
