import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { local } from "../../format";
import { Failure } from "../../api";
import { useKeptEach } from "../../kept";
import { Button, Dialog, Failed } from "../../ui";
import { ageOn, type Booking, call, type Class, type Club, dayAt, dayWord, hour, inLine, minutes, next, renew, said, say, useBookings, useClubs, useNames, useVisit, weekday } from "./data";
import { BookingSheet } from "./booking";
import { SignForClass } from "./papers";
import { Fact, Nothing, Waits } from "./parts";
import { usePeople, Who } from "./who";

const AHEAD = 14;

/** The time now, so that a class leaves the list when it ends and not when somebody presses something. */
function useNow() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const t = setInterval(() => setNow(Date.now()), 15_000); return () => clearInterval(t); }, []);
  return now;
}

/** The classes of a day. Two weeks ahead, a week is asked for at a time. */
export function Classes() {
  const visit = useVisit().data, asked = useClubs(), clubs = asked.data, bookings = useBookings().data?.bookings.filter((b) => !b.cancelled_by_club) ?? [];
  const [picked, setClub] = useState<string>();
  const [choosing, setChoosing] = useState(false);
  const club = clubs?.find((c) => c.id === (picked ?? visit?.club.id));
  const zone = club?.time_zone ?? "UTC", today = dayAt(new Date(), zone);
  const [chosen, setDay] = useState<string>();
  const [group, setGroup] = useState<string>();
  const from = !chosen || chosen < next(today, 7) ? today : next(today, 7);
  const week = useQuery({
    queryKey: ["my", "classes", club?.id, from], enabled: Boolean(club), refetchInterval: 60_000,
    queryFn: () => call<{ classes: Class[] }>(`/classes?club_id=${club!.id}&from=${from}&to=${next(from, 6)}`),
  });
  const now = useNow(), tomorrow = next(today, 1);
  const day = chosen && chosen >= today ? chosen : today;
  const groups = [...new Set(week.data?.classes.map((c) => c.group))].sort();
  // What has ended leaves the list, and what has begun can't be booked any more.
  const on = (d: string) => (week.data?.classes ?? []).filter((c) => c.date === d && (!group || c.group === group) && Date.parse(c.ends_at) > now)
    .map((c) => (c.state !== "cancelled" && Date.parse(c.starts_at) <= now ? { ...c, state: "started" } : c));
  const shown = on(day);
  // When nothing of today is still to begin, tomorrow follows on the same page.
  const over = day === today && !shown.some((c) => Date.parse(c.starts_at) > now);
  const mine = new Set(bookings.filter((b) => b.club_id === club?.id).map((b) => dayAt(b.starts_at, b.time_zone)));
  const [open, setOpen] = useState<Class>();
  const [booking, setBooking] = useState<Booking>();
  const list = (classes: Class[]) => classes.length > 0 && <ul className="m-classes">{classes.map((c) => <Line key={c.id} c={c} zone={zone} picture={visit?.pictures[c.name]} own={bookings.filter((b) => b.class_id === c.id)} onOpen={() => setOpen(c)} onBooking={setBooking} />)}</ul>;
  const none = <Nothing>{group ? `No ${group} on this day.` : "No classes on this day."}</Nothing>;
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Classes</h1>{club && (clubs!.length > 1 ? <button type="button" className="m-choice" aria-haspopup="dialog" onClick={() => setChoosing(true)}><span className="hidden">Club: </span>{club.name}</button> : <span className="quiet">{club.name}</span>)}</header>
      <div className="m-week" role="group" aria-label="Day">
        {/* Which day it is there is only known with the club. Until then the days keep their place and cannot be pressed. */}
        {!club ? Array.from({ length: AHEAD }, (_, n) => <button key={n} type="button" disabled aria-hidden="true"><span>{"\u00a0"}</span><b /></button>) : Array.from({ length: AHEAD }, (_, n) => next(today, n)).map((d) => (
          <button key={d} type="button" aria-pressed={d === day} onClick={() => setDay(d)} className={mine.has(d) ? "has" : undefined}>
            <span>{weekday(d)}</span><b>{Number(d.slice(8))}</b>{mine.has(d) && <span className="hidden">, you have a booking</span>}
          </button>
        ))}
      </div>
      {groups.length > 1 && (
        <div className="m-groups" role="group" aria-label="Kind of class">
          {[undefined, ...groups].map((g) => <button key={g ?? ""} type="button" aria-pressed={g === group} onClick={() => setGroup(g)}>{g ?? "All"}</button>)}
        </div>
      )}
      <h2 className="m-date">{club ? dayWord(day, zone) : <span className="hidden">Loading</span>}{!club && "\u00a0"}</h2>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : week.error ? <Failed error={week.error} again={() => week.refetch()} /> : !week.data ? <Waits rows={6} tall />
        : <>
            {list(shown)}
            {over ? <Nothing>{group ? `No more ${group} today.` : "No more classes today."}</Nothing> : shown.length === 0 && none}
            {over && <><h2 className="m-date">{dayWord(tomorrow, zone)}</h2>{on(tomorrow).length ? list(on(tomorrow)) : none}</>}
          </>}
      {open && club && <ClassSheet c={open} club={club} own={bookings.filter((b) => b.class_id === open.id)} picture={visit?.pictures[open.name]} onBooking={(b) => { setOpen(undefined); setBooking(b); }} onClose={() => setOpen(undefined)} />}
      {booking && <BookingSheet booking={booking} onClose={() => setBooking(undefined)} />}
      {choosing && <ChooseClub clubs={clubs ?? []} onChoose={(id) => { setClub(id); setGroup(undefined); setChoosing(false); }} onClose={() => setChoosing(false)} />}
    </>
  );
}

const word = (c: Class, zone: string) => ({ open: `${c.places_left} left`, waitlist: "Full", full: "Full", closed: "Closed", started: "Started", cancelled: "Cancelled", not_yet: c.opens_at ? `Opens ${said(dayWord(dayAt(c.opens_at, zone), zone), hour(c.opens_at, zone))}` : "Not open yet" })[c.state] ?? "";

function Line({ c, zone, own, picture, onOpen, onBooking }: { c: Class; zone: string; own: Booking[]; picture?: string; onOpen: () => void; onBooking: (b: Booking) => void }) {
  const names = useNames(), waiting = own[0]?.state === "waiting";
  return (
    <li>
      <span className="m-time"><b>{hour(c.starts_at, zone)}</b><small>{minutes(c)} min</small></span>
      {picture ? <img src={picture} alt="" loading="lazy" /> : <i aria-hidden="true">{c.group}</i>}
      <button type="button" className="m-class" onClick={onOpen}><b>{c.name}</b><small>{said(c.room, c.coach)}</small></button>
      <span className="m-act">
        {own.length ? <><button type="button" className="link" onClick={() => onBooking(own[0]!)}>{waiting ? "Waiting" : "Booked"}</button><small>{waiting ? inLine(own[0]!) : own.map((b) => names.get(b.person_id)).join(", ")}</small></>
          : <>{c.state === "open" && <Button kind="main" onClick={onOpen} aria-label={`Book ${c.name}, ${hour(c.starts_at, zone)}`}>Book</Button>}{c.state === "waitlist" && <Button onClick={onOpen} aria-label={`Join waitlist for ${c.name}, ${hour(c.starts_at, zone)}`}>Waitlist</Button>}<small>{word(c, zone)}</small></>}
      </span>
    </li>
  );
}

/** A class, and for whom. Only children the member may book for are offered. */
function ClassSheet({ c, club, own, picture, onBooking, onClose }: { c: Class; club: Club; own: Booking[]; picture?: string; onBooking: (b: Booking) => void; onClose: () => void }) {
  const client = useQueryClient(), people = usePeople("book_for");
  const ages = c.min_age && c.max_age ? `${c.min_age} to ${c.max_age}` : c.min_age ? `${c.min_age} and older` : c.max_age ? `Up to ${c.max_age}` : undefined;
  const fits = (born?: string | null) => { const age = ageOn(c.date, born); return age === undefined || ((c.min_age ?? 0) <= age && age <= (c.max_age ?? 200)); };
  const rest = people.filter((p) => !own.some((b) => b.person_id === p.id)).map((p) => (fits(p.born) ? p : { ...p, why: `Ages ${ages?.replace("Up", "up")}` }));
  const free = rest.filter((p) => !p.why);
  const [picked, setWho] = useState<string>();
  const who = free.find((p) => p.id === picked) ?? free[0];
  const bookable = ["open", "waitlist"].includes(c.state), wait = c.state === "waitlist", each = useKeptEach(), zone = club.time_zone;
  const late = Boolean(c.free_until) && Date.parse(c.free_until!) <= Date.now();
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();
  // One key for one person, so pressing twice books once.
  const book = async (person: string) => {
    setBusy(true);
    setError(undefined);
    try {
      const b = await each(person, (key) => call<Booking>("/bookings", { class_id: c.id, person_id: person, or_wait: wait }, key));
      say(b.state === "waiting" ? `${c.name}: ${String(inLine(b)).toLowerCase()}.` : `${c.name} is booked.`);
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  return (
    <Dialog title={c.name} onClose={onClose}>
      {picture ? <img className="m-sheet-shot" src={picture} alt="" /> : <i className="m-sheet-shot" aria-hidden="true">{c.group}</i>}
      <dl>
        <Fact name="Time">{dayWord(c.date, zone)}, {hour(c.starts_at, zone)} to {hour(c.ends_at, zone)}</Fact>
        <Fact name="Room">{said(c.room, club.name)}</Fact>
        {c.coach && <Fact name="Coach">{c.coach}</Fact>}
        <Fact name="Places">{c.state === "open" ? `${c.places_left} of ${c.places} left` : word(c, zone)}</Fact>
        {ages && <Fact name="Ages">{ages}</Fact>}
        {bookable && c.free_until && !late && <Fact name="Free to cancel until">{dayWord(dayAt(c.free_until, zone), zone)}, {hour(c.free_until, zone)}</Fact>}
      </dl>
      {bookable && (c.late_cost || c.missed_cost) && <p className="m-about">{late && "It is already too late to cancel this class for free. "}{local([c.late_cost, c.missed_cost].filter(Boolean).join(" "))}</p>}
      {c.description && <p className="m-about">{c.description}</p>}
      {own.length > 0 && <ul className="m-own">{own.map((b) => <li key={b.id}><span>{people.find((p) => p.id === b.person_id)?.name}: {b.state === "waiting" ? "on the waitlist" : "booked"}</span><button type="button" className="link" onClick={() => onBooking(b)}>Change</button></li>)}</ul>}
      {bookable && people.length > 1 && rest.length > 0 && <Who legend="Who is coming" people={rest} value={who?.id} onChange={(id) => { setWho(id); setError(undefined); }} />}
      {error !== undefined && <Failed error={error} />}
      {bookable && who && error instanceof Failure && error.kind === "sign_first" ? <div className="m-foot"><SignForClass person={who.id} of={c.id} /></div> : bookable && who && <div className="m-foot"><Button kind="main" busy={busy} onClick={() => book(who.id)}>{wait ? (people.length > 1 ? `Join waitlist for ${who.name}` : "Join waitlist") : people.length > 1 ? `Book for ${who.name}` : "Book"}</Button></div>}
    </Dialog>
  );
}

/** Among many clubs, typing a part of the name is enough. */
function ChooseClub({ clubs, onChoose, onClose }: { clubs: Club[]; onChoose: (id: string) => void; onClose: () => void }) {
  const [text, setText] = useState("");
  const found = clubs.filter((c) => c.name.toLowerCase().includes(text.trim().toLowerCase()));
  return (
    <Dialog title="Club" onClose={onClose}>
      {clubs.length > 8 && <input className="m-search" type="search" aria-label="Find a club" placeholder="Name of the club" value={text} onChange={(e) => setText(e.target.value)} />}
      <ul className="m-clubs">{found.slice(0, 30).map((c) => <li key={c.id}><button type="button" onClick={() => onChoose(c.id)}>{c.name}</button></li>)}</ul>
      {found.length > 30 && <p className="quiet">30 of {found.length}. Keep typing.</p>}
      {found.length === 0 && <Nothing>No clubs match.</Nothing>}
    </Dialog>
  );
}
