import { useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { useToday } from "../../club";
import { many } from "../../format";
import { useMay } from "../../session";
import { Button, Dialog, Empty, Failed, IconButton, LinkButton, Loading, Page, Problem, Section, toast, useKeys } from "../../ui";
import { ClassForm, type Start } from "./class-form";
import { changeSession, dayName, daySpan, fresh, longDay, putAhead, spanKey, useLists, useNarrow, useOneClub, useSpan } from "./data";
import { Grid, trouble } from "./grid";
import { HoldForm } from "./hold-form";
import { Hours } from "./hours";
import { clock, clockOf, dayOf, endOf, localOf, minutesOf, type Place, type Session, shift, type Timetable, week } from "./plan";
import { Publish } from "./publish";
import { SessionPanel } from "./session";
import "../schedule.css";

/** The timetable: a day as a list, or the week as a grid. */
export function Classes() {
  const { clubs, club, id, chosen, choose } = useOneClub();
  const [query, setQuery] = useSearchParams();
  const set = (name: string, value?: string) => setQuery((q) => { if (value) q.set(name, value); else q.delete(name); return q; }, { replace: true });
  const here = useToday(id);
  const day = query.get("day") ?? here, view = query.get("view") === "week" ? "week" : "day";
  const coach = query.get("coach") ?? "", room = query.get("room") ?? "", open = query.get("class") ?? undefined;
  const days = week(day), from = days[0]!, to = days[6]!;
  const span = useSpan(id, from, to);
  const lists = useLists(id), phone = useNarrow();
  const [adding, setAdding] = useState<Start>();
  const [publishing, setPublishing] = useState(false);
  const writes = useMay("schedule.write");
  const step = view === "week" ? 7 : 1;
  useKeys([
    ...(writes ? [{ key: "n", says: "Add a class", run: () => setAdding({ local: `${day}T09:00` }) }] : []),
    { key: "t", says: "Today", run: () => set("day") },
    { key: "]", says: view === "week" ? "Next week" : "Next day", run: () => set("day", shift(day, step)) },
    { key: "[", says: view === "week" ? "Week before" : "Day before", run: () => set("day", shift(day, -step)) },
    { key: "w", says: view === "week" ? "Show one day" : "Show the week", run: () => set("view", view === "week" ? undefined : "week") },
  ]);
  const shown = useMemo<Timetable | undefined>(() => span.data && { ...span.data, sessions: span.data.sessions.filter((s) => (!coach || s.staff.some((x) => x.instructor_id === coach)) && (!room || s.space_id === room)) }, [span.data, coach, room]);
  if (!club) return <Page title="Classes">{span.isPending && <Loading />}</Page>;

  const inView = (shown?.sessions ?? []).filter((s) => s.state !== "cancelled" && (view === "week" || dayOf(s.starts_local) === day));
  const booked = inView.reduce((n, s) => n + s.taken, 0);
  const planned = span.data?.planned ?? 0;
  const about = shown && <>{inView.length ? `${many(inView.length, "class", "classes")}, ${many(booked, "person", "people")} booked` : "No classes"}{chosen || clubs.length < 2 ? "." : ` at ${club.name}.`}{planned > 0 && ` ${many(planned, "planned class", "planned classes")} ahead ${planned === 1 ? "is" : "are"} not public yet.`}</>;
  const alone = (d: string) => `?${new URLSearchParams({ ...Object.fromEntries([...query].filter(([name]) => name !== "view")), day: d })}`;
  const back = <IconButton icon="back" label="Week before" onClick={() => set("day", shift(day, -7))} />, next = <IconButton icon="next" label="Next week" onClick={() => set("day", shift(day, 7))} />;
  return (
    <Page title={view === "week" ? daySpan(from, to) : longDay(day)} beside={view === "week" && <nav className="weeks" aria-label="Weeks">{back}{next}</nav>} about={about} actions={<>
      {!chosen && clubs.length > 1 && <select aria-label="Club" value={id} onChange={(e) => choose(e.target.value)}>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select>}
      <select aria-label="Coach" value={coach} onChange={(e) => set("coach", e.target.value)}><option value="">All coaches</option>{lists.coaches.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</select>
      <select aria-label="Room" value={room} onChange={(e) => set("room", e.target.value)}><option value="">All rooms</option>{lists.spaces.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</select>
      {writes && planned > 0 && <Button onClick={() => setPublishing(true)}>Publish</Button>}
      {writes && <Button kind="main" onClick={() => setAdding({ local: `${day}T09:00`, space: room || undefined, coach: coach || undefined })}>Add a class</Button>}
    </>}>
      {view === "day" && <nav className="days" aria-label="Days">
        {back}
        <ol>{days.map((d) => (
          <li key={d}>
            <Link to={alone(d)} replace aria-current={view === "day" && d === day ? "date" : undefined} className={d === span.data?.now_local.slice(0, 10) ? "now-day" : undefined}>
              <span><span className="long">{dayName(d)}</span><span className="short" aria-hidden="true">{dayName(d, true)}</span></span><b>{Number(d.slice(8))}</b>
            </Link>
          </li>
        ))}</ol>
        {next}
      </nav>}
      <p className="day-links">
        <button type="button" className="link" onClick={() => set("view", view === "week" ? undefined : "week")}>{view === "week" ? "Show one day" : "Show the week"}</button>
        {(day !== (span.data?.now_local.slice(0, 10) ?? here)) && <button type="button" className="link" onClick={() => set("day")}>Go to today</button>}
      </p>
      {span.error || lists.error ? <Failed error={span.error ?? lists.error} again={() => { void span.refetch(); lists.again(); }} />
        : !shown || !lists.ready ? <Loading rows={8} />
          : view === "week" && phone ? (!shown.sessions.length ? <Empty title={coach || room ? "Nothing here matches this week" : "Nothing in this week yet"} action={writes && <LinkButton to="/weekly">Set up weekly classes</LinkButton>} /> : days.map((d) => shown.sessions.some((s) => dayOf(s.starts_local) === d) && <Section key={d} title={longDay(d)}><Day table={shown} day={d} groups={lists.groups} open={open} onOpen={(s) => set("class", s.id)} filtered /></Section>))
          : view === "day" ? <Day table={shown} day={day} groups={lists.groups} open={open} onOpen={(s) => set("class", s.id)} filtered={Boolean(coach || room)} onAdd={writes ? () => setAdding({ local: `${day}T09:00` }) : undefined} />
            : <Week table={span.data!} shown={shown} queryKey={spanKey(id, from, to)} days={days} rooms={lists.rooms} coach={coach} room={room} open={open} alone={alone} onOpen={(s) => set("class", s.id)} onAdd={writes ? setAdding : undefined} />}
      {open && <SessionPanel key={open} id={open} onClose={() => set("class")} />}
      {adding && <ClassForm club={id} start={adding} onClose={() => setAdding(undefined)} />}
      {publishing && <Publish club={club} from={dayOf(span.data!.now_local)} onClose={() => setPublishing(false)} />}
    </Page>
  );
}

function Day({ table: t, day, groups, open, filtered, onOpen, onAdd }: { table: Timetable; day: string; groups: Map<string, string>; open?: string; filtered: boolean; onOpen: (s: Session) => void; onAdd?: () => void }) {
  const rows = t.sessions.filter((s) => dayOf(s.starts_local) === day);
  const now = minutesOf(t.now_local);
  if (!rows.length) return <Empty title={filtered ? "Nothing here matches" : "Nothing on this day"} action={!filtered && onAdd && <Button onClick={onAdd}>Add a class</Button>} />;
  return (
    <table className="agenda" aria-label={longDay(day)}>
      <thead><tr><th scope="col">Time</th><th scope="col">Class</th><th scope="col">Coach</th><th scope="col">Room</th><th scope="col">Booked</th><th scope="col"><span className="hidden">Do</span></th></tr></thead>
      <tbody>{rows.map((s) => {
        const wrong = trouble(s), over = endOf(s) <= now;
        return (
          <tr key={s.id} aria-current={open === s.id || undefined} className={over ? "over" : undefined}>
            <td className="time"><b>{clockOf(s.starts_local)}</b><small>{s.minutes} min</small></td>
            <th scope="row"><button type="button" className="opens" onClick={() => onOpen(s)}>{s.name}</button><small>{s.state === "planned" ? "Planned, not public" : groups.get(s.group_id)}</small></th>
            <td className="coach">{wrong ? <Problem>{wrong}</Problem> : s.staff.map((x) => x.name).join(", ")}</td>
            <td className="room">{s.space ?? "No room"}</td>
            <td className="booked">{s.state === "cancelled" ? "" : <>{s.taken} of {s.capacity}{s.waiting > 0 && <small>{s.waiting} waiting</small>}</>}</td>
            <td className="act">{wrong && !over && s.state !== "cancelled" && <Button small tabIndex={-1} aria-hidden="true" onClick={() => onOpen(s)}>Find cover</Button>}</td>
          </tr>
        );
      })}</tbody>
    </table>
  );
}

type Move = { session: Session; to: Place };

function Week({ table, shown, queryKey, days, rooms, coach, room, open, alone, onOpen, onAdd }: {
  table: Timetable; shown: Timetable; queryKey: unknown[]; days: string[]; rooms: Map<string, string>; coach: string; room: string; open?: string; alone: (day: string) => string; onOpen: (s: Session) => void; /** Left out for someone who may only look. */ onAdd?: (s: Start) => void;
}) {
  const client = useQueryClient();
  const [asking, setAsking] = useState<Move>();
  const [hold, setHold] = useState<Timetable["holds"][number]>();
  const may = (s: Session) => onAdd !== undefined && s.state !== "cancelled" && minutesOf(s.starts_local) > minutesOf(table.now_local);
  const move = async ({ session: s, to }: Move) => {
    const body = (p: { start: number; minutes: number }) => ({ starts_local: localOf(p.start), minutes: p.minutes });
    putAhead(client, queryKey, { ...s, starts_local: localOf(to.start), minutes: to.minutes });
    try {
      const now = await changeSession(s, body(to));
      fresh(client);
      toast(`${s.name} is now ${dayName(dayOf(now.starts_local))}, ${clockOf(now.starts_local)}.`, async () => { await changeSession(now, body({ start: minutesOf(s.starts_local), minutes: s.minutes })); fresh(client); });
    } catch (e) {
      putAhead(client, queryKey, s);
      fresh(client);
      toast(e instanceof Error ? e.message : "It could not be moved.");
    }
  };
  // Nobody is told of a move they are not part of, so only a class with people in it asks first.
  const drop = (session: Session, to: Place) => (session.taken + session.waiting > 0 && session.state === "published" ? setAsking({ session, to }) : void move({ session, to }));
  const shared = { rooms, may, open, onOpen, onMove: drop, say: longDay };
  const head = (d: string) => <Link to={alone(d)}><span>{dayName(d, true)}</span> <b>{Number(d.slice(8))}</b></Link>;
  const columns = useMemo(() => days.map((d) => ({ key: d, day: d, label: longDay(d), head: head(d), ...(room ? { space: room } : {}), ...(coach ? { coach } : {}) })), [alone(days.join())]);
  return (
    <>
      {!shown.sessions.length && <p className="quiet week-empty">{coach || room ? "Nothing here matches this week." : "Nothing in this week yet."} {onAdd && <LinkButton small to="/weekly">Set up weekly classes</LinkButton>}</p>}
      {coach || room
        ? <Grid {...shared} linked columns={columns} timetable={table} onHold={setHold} onEmpty={onAdd && ((at) => onAdd({ local: at.local, space: room || undefined, coach: coach || undefined }))} />
        : <Hours {...shared} alone={alone} days={days} timetable={table} onEmpty={onAdd && ((local) => onAdd({ local }))} />}
      {onAdd && <p className="hint week-hint">Drag a class to move it, or press M on one and use the arrow keys.{!coach && !room && " Choose a room or a coach above to see the week to scale."}</p>}
      {asking && <Moving {...asking} onClose={() => setAsking(undefined)} onMove={() => { const m = asking; setAsking(undefined); void move(m); }} />}
      {hold && <HoldForm hold={hold} onClose={() => setHold(undefined)} />}
    </>
  );
}

/** Asked once before a class with people in it moves. */
function Moving({ session: s, to, onClose, onMove }: Move & { onClose: () => void; onMove: () => void }) {
  const local = localOf(to.start);
  const people = s.taken + s.waiting;
  return (
    <Dialog title={`Move ${s.name}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); onMove(); }}>
        <p>From {longDay(dayOf(s.starts_local))}, {clockOf(s.starts_local)} to {longDay(dayOf(local))}, {clockOf(local)} to {clock((to.start % 1440) + to.minutes)}.</p>
        <p>{many(people, "person is", "people are")} booked or waiting. They keep their places.</p>
        {s.pattern_id && <p className="quiet">Only this class moves. Its other weeks stay as they are.</p>}
        <footer><Button onClick={onClose}>Leave it</Button><Button type="submit" kind="main">Move class</Button></footer>
      </form>
    </Dialog>
  );
}
