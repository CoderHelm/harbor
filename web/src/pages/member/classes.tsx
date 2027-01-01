import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Failed } from "../../ui";
import { useRequests } from "./asked";
import { BookingSheet } from "./booking";
import { type Booking, call, type Class, type Club, clock, dayAt, dayWord, hour, hourThere, inLine, longDay, next, type Relative, said, shortDay, useBookings, useClubs, useFamily, useNow, useVisit, weekday } from "./data";
import { Aloud, Drawn, Nothing, Row, Sheet, useWide, Waits } from "./parts";
import { ClassSheet, places } from "./sheet";

const AHEAD = 14;
/** January 1 to 7, or January 29 to February 4. */
const days7 = (first: string) => { const last = next(first, 6); return `${longDay(first)} to ${last.slice(5, 7) === first.slice(5, 7) ? Number(last.slice(8)) : longDay(last)}`; };
type Own = { booking: Booking; who?: Relative }[];

/** The classes of a club: a day at a time on a phone, and a whole week side by side where there is room. Two weeks ahead, a week is asked for at a time. */
export function Classes() {
  const visit = useVisit().data, requests = useRequests().data, asked = useClubs(), clubs = asked.data, { people } = useFamily(), wide = useWide();
  const bookings = useBookings().data?.bookings.filter((b) => !b.cancelled_by_club) ?? [];
  const [picked, setClub] = useState<string>(), [choosing, setChoosing] = useState(false), [chosen, setDay] = useState<string>(), [kind, setKind] = useState<string>();
  const club = clubs?.find((c) => c.id === (picked ?? visit?.club.id)), zone = club?.time_zone ?? "UTC", now = useNow(), today = dayAt(now, zone);
  const from = !chosen || chosen < next(today, 7) ? today : next(today, 7);
  const week = useQuery({
    queryKey: ["my", "classes", club?.id, from], enabled: Boolean(club), refetchInterval: 60_000,
    queryFn: () => call<{ classes: Class[] }>(`/classes?club_id=${club!.id}&from=${from}&to=${next(from, 6)}`),
  });
  const day = chosen && chosen >= today ? chosen : today, kinds = [...new Set(week.data?.classes.map((c) => c.group))].sort();
  // What has ended leaves the page, and what has begun can't be booked any more.
  const all = (week.data?.classes ?? []).filter((c) => (!kind || c.group === kind) && Date.parse(c.ends_at) > now).map((c) => (c.state !== "cancelled" && Date.parse(c.starts_at) <= now ? { ...c, state: "started" } : c));
  const own = (c: Class): Own => bookings.filter((b) => b.class_id === c.id).map((booking) => ({ booking, who: people.find((p) => p.id === booking.person_id) }));
  const checking = (c: Class) => requests?.some((r) => r.class_id === c.id) ?? false;
  const [open, setOpen] = useState<Class>(), [booking, setBooking] = useState<Booking>();
  // Where nobody can be added, what is pressed is the booking there is.
  const go = (c: Class) => { const has = own(c); if (has.length && !["open", "waitlist"].includes(c.state)) setBooking(has[0]!.booking); else setOpen(c); };
  return (
    <>
      <header className="m-head">
        <h1 tabIndex={-1}>Classes</h1>
        {club && (clubs!.length > 1 ? <button type="button" className="m-pick" aria-haspopup="dialog" onClick={() => setChoosing(true)}><span className="hidden">Club: </span><span>{club.name}</span><Drawn name="next" size={18} /></button> : <span className="quiet">{club.name}</span>)}
      </header>
      {!wide && (
        <div className="m-strip" role="group" aria-label="Day">
          {/* Which day it is there is only known with the club. Until then the days keep their place and cannot be pressed. */}
          {!club ? Array.from({ length: AHEAD }, (_, n) => <button key={n} type="button" disabled aria-hidden="true"><span>{"\u00a0"}</span><b>{"\u00a0"}</b><i /></button>) : Array.from({ length: AHEAD }, (_, n) => next(today, n)).map((d) => {
            const who = people.filter((p) => bookings.some((b) => b.person_id === p.id && b.club_id === club.id && dayAt(b.starts_at, b.time_zone) === d));
            return <button key={d} type="button" aria-pressed={d === day} onClick={() => setDay(d)}><span>{weekday(d)}</span><b>{Number(d.slice(8))}</b><i aria-hidden="true">{who.map((p) => <u key={p.id} className={p.color} />)}</i>{who.length > 0 && <span className="hidden">, booked for {who.map((p) => (p.you ? "you" : p.name)).join(", ")}</span>}</button>;
          })}
        </div>
      )}
      <div className="m-tools">
        {kinds.length > 1 && <div className="m-sift" role="group" aria-label="Kind of class">{[undefined, ...kinds].map((g) => <button key={g ?? ""} type="button" aria-pressed={g === kind} onClick={() => setKind(g)}>{g ?? "All"}</button>)}</div>}
        {wide && club && <div className="m-weeks" role="group" aria-label="Week">{[today, next(today, 7)].map((d) => <button key={d} type="button" aria-pressed={from === d} onClick={() => setDay(d)}>{days7(d)}</button>)}</div>}
      </div>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : week.error ? <Failed error={week.error} again={() => week.refetch()} /> : !week.data || !club ? <Waits rows={6} tall />
        : wide ? <Week days={Array.from({ length: 7 }, (_, n) => next(from, n))} today={today} zone={zone} all={all} own={own} checking={checking} onOpen={go} />
          : <Day day={day} today={today} kind={kind} zone={zone} now={now} all={all} own={own} checking={checking} onOpen={go} />}
      {open && club && <ClassSheet c={all.find((c) => c.id === open.id) ?? open} club={club} onClose={() => setOpen(undefined)} />}
      {booking && <BookingSheet booking={bookings.find((b) => b.id === booking.id) ?? booking} onClose={() => setBooking(undefined)} />}
      {choosing && <ChooseClub clubs={clubs ?? []} onChoose={(id) => { setClub(id); setKind(undefined); setChoosing(false); }} onClose={() => setChoosing(false)} />}
    </>
  );
}

const parts: [string, number, number][] = [["Morning", 0, 12], ["Afternoon", 12, 17], ["Evening", 17, 24]];
type Shown = { zone: string; all: Class[]; own: (c: Class) => Own; /** The club has not answered yet what was asked about it. */ checking: (c: Class) => boolean; onOpen: (c: Class) => void };

function Day({ day, today, kind, zone, now, all, own, checking, onOpen }: Shown & { day: string; today: string; kind?: string; now: number }) {
  const on = (d: string) => all.filter((c) => c.date === d), shown = on(day), tomorrow = next(today, 1);
  // When nothing of today is still to begin, tomorrow follows on the same page.
  const over = day === today && !shown.some((c) => Date.parse(c.starts_at) > now);
  const list = (classes: Class[]) => parts.map(([name, a, b]) => {
    const its = classes.filter((c) => { const h = hourThere(c.starts_at, zone); return h >= a && h < b; });
    return its.length > 0 && <section key={name}><h3>{name}</h3><ul className="m-classes">{its.map((c) => <Line key={c.id} c={c} zone={zone} own={own(c)} checking={checking(c)} onOpen={() => onOpen(c)} />)}</ul></section>;
  });
  const none = <Nothing>{kind ? `No ${kind} on this day.` : "No classes on this day."}</Nothing>;
  return (
    <>
      <h2 className="m-date">{dayWord(day, zone)}</h2>
      {list(shown)}
      {over ? <Nothing>{kind ? `No more ${kind} today.` : "No more classes today."}</Nothing> : shown.length === 0 && none}
      {over && <><h2 className="m-date">{dayWord(tomorrow, zone)}</h2>{on(tomorrow).length ? list(on(tomorrow)) : none}</>}
    </>
  );
}

const whose = (own: Own) => own.map((o) => (o.who?.you ? "You" : o.who?.name)).filter(Boolean).join(", ");
/** Everybody in it waits, so nobody has a place. */
const waits = (own: Own) => own.length > 0 && own.every((o) => o.booking.state === "waiting");

/** One class of a day. The whole line opens it, and what its button would do is said in its name. */
function Line({ c, zone, own, checking, onOpen }: { c: Class; zone: string; own: Own; checking: boolean; onOpen: () => void }) {
  const at = clock(c.starts_at, zone), word = places(c, zone), act = c.state === "open" || c.state === "waitlist";
  return (
    <li>
      <button type="button" className={own.length ? `m-line m-own ${own[0]!.who?.color}` : "m-line"} onClick={onOpen}>
        <span className="m-at">{at.time}<small><Aloud> </Aloud>to {hour(c.ends_at, zone)}</small></span><Aloud />
        <span className="m-what"><b>{c.name}</b><small><Aloud />{said(c.room, c.coach)}</small></span>
        <Aloud />
        <span className="m-act">
          {checking ? <strong>Checking</strong> : own.length ? <strong>{waits(own) ? <><Aloud>{whose(own)}: </Aloud>{inLine(own[0]!.booking)}</> : <><Drawn name="tick" size={18} /><Aloud>booked for </Aloud>{whose(own)}</>}</strong>
            : <>{c.state === "open" && <span className="m-do-soft">Book</span>}{c.state === "waitlist" && <span className="m-do-line">Waitlist</span>}{act && <Aloud />}<small className={c.state === "open" && c.places_left < 4 ? "m-few" : undefined}>{word}</small></>}
        </span>
      </button>
    </li>
  );
}

/** A week with a column for each day. */
function Week({ days, today, zone, all, own, checking, onOpen }: Shown & { days: string[]; today: string }) {
  return (
    <div className="m-week">
      {days.map((d) => {
        const its = all.filter((c) => c.date === d);
        return (
          <section key={d} aria-label={shortDay(d, zone)}>
            <h2 className={d === today ? "m-now" : undefined}>{d === today ? "Today" : weekday(d)}<b>{Number(d.slice(8))}</b></h2>
            <ul>{its.map((c) => {
              const mine = own(c), line = waits(mine), word = places(c, zone);
              return (
                <li key={c.id}><button type="button" className={`m-card ${mine.length ? `${mine[0]!.who?.color} ${line ? "m-in-line" : "m-own"}` : c.state === "open" ? "" : "m-shut"}`} onClick={() => onOpen(c)}>
                  <span>{hour(c.starts_at, zone)}</span><Aloud /><b>{c.name}</b><Aloud />
                  <small className={!mine.length && c.state === "open" && c.places_left < 4 ? "m-few" : undefined}>{checking(c) ? "Checking" : mine.length ? (line ? `${whose(mine)}, ${inLine(mine[0]!.booking)}` : whose(mine)) : c.state === "waitlist" ? "Full, waitlist" : c.state === "open" && c.places_left > 3 ? c.coach ?? c.room ?? word : word}</small>
                </button></li>
              );
            })}</ul>
            {its.length === 0 && <p>{d === today ? "No more today" : "None"}</p>}
          </section>
        );
      })}
    </div>
  );
}

/** Among many clubs, typing a part of the name is enough. */
function ChooseClub({ clubs, onChoose, onClose }: { clubs: Club[]; onChoose: (id: string) => void; onClose: () => void }) {
  const [text, setText] = useState(""), found = clubs.filter((c) => c.name.toLowerCase().includes(text.trim().toLowerCase()));
  return (
    <Sheet title="Choose a club" onClose={onClose}>
      {clubs.length > 8 && <input className="m-search" type="search" aria-label="Find a club" placeholder="Name of the club" value={text} onChange={(e) => setText(e.target.value)} />}
      <ul className="m-list">{found.slice(0, 30).map((c) => <Row key={c.id} title={c.name} onOpen={() => onChoose(c.id)} />)}</ul>
      {found.length > 30 && <p className="quiet">30 of {found.length}. Keep typing.</p>}
      {found.length === 0 && <Nothing>No clubs match.</Nothing>}
    </Sheet>
  );
}
