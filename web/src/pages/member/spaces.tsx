import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router";
import type { Schemas } from "../../api";
import { useKept } from "../../kept";
import { Button, Failed, LinkButton } from "../../ui";
import { keepDate } from "./calendar";
import { Clubs, Days, parts, useChosen } from "./classes";
import { few } from "./coming";
import { call, type Club, clock, dayAt, dayWord, hour, hourThere, longDay, renew, said, say, shortDay, span, until, useClubs, useNames, useNow, useVisit } from "./data";
import { Aloud, Drawn, Fact, Nothing, Row, Sheet, useBeside, useWide, Waits } from "./parts";
import { type Person, usePeople } from "./who";

type Free = Schemas["FreeDay"];
type Space = Schemas["FreeSpace"];
type Time = Schemas["FreeTime"];
export type SpaceBooking = Schemas["SpaceBooking"];

/** What the member and the children have booked, soonest first. One that the club cancelled stays until its time is over. */
export const useSpaceBookings = () => useQuery({ queryKey: ["my", "space-bookings"], queryFn: () => call<SpaceBooking[]>("/space-bookings") });
/** What members can book at a club, without the times. */
const usePlaces = (club?: string) => useQuery({ queryKey: ["my", "places", club], enabled: Boolean(club), queryFn: () => call<Free>(`/spaces?club_id=${club}`) });

const ends = (at: string, minutes: number) => new Date(Date.parse(at) + minutes * 60_000).toISOString();

/** The courts and fields a club lets its members book, a day at a time. One that is opened stands beside the list, and on a phone it is a page of its own. */
export function Spaces({ club: its }: { /** Leave out for the one in the address, or the member's own. */ club?: Club }) {
  const { id } = useParams(), beside = useBeside(), wide = useWide(), at = useChosen(), go = useNavigate(), { key } = useLocation(), now = useNow();
  const visit = useVisit().data, asked = useClubs(), clubs = asked.data, club = its ?? clubs?.find((c) => c.id === (at.club ?? visit?.club.id)), zone = club?.time_zone;
  const people = usePeople("book_for"), who = people.find((p) => p.id === at.who) ?? people[0], names = useNames(), places = usePlaces(club?.id), last = places.data?.last_day ?? undefined;
  const today = zone && dayAt(now, zone), day = today && (at.day && at.day >= today && (!last || at.day <= last) ? at.day : today);
  // Of somebody else the times are the same, so what was chosen stays while it is asked.
  const q = useQuery({ placeholderData: (was?: Free) => (was?.club_id === club?.id && was?.day === day ? was : undefined), queryKey: ["my", "spaces", club?.id, day, who?.id], enabled: Boolean(club && day && who), refetchInterval: 60_000, queryFn: () => call<Free>(`/spaces?club_id=${club!.id}&day=${day}&person_id=${who!.id}`) });
  const bookings = (useSpaceBookings().data ?? []).filter((b) => b.club_id === club?.id && Date.parse(b.ends_at) > now), booked = bookings.filter((b) => b.state === "booked");
  const error = asked.error ? asked : places.error ? places : q.error ? q : undefined;

  const kinds = [...new Set(places.data?.spaces.map((s) => s.kind))], chosen = at.kinds.filter((k) => kinds.includes(k));
  const all = q.data?.spaces.filter((s) => !chosen.length || chosen.includes(s.kind)).map((s) => ({ ...s, times: s.times.filter((t) => Date.parse(t.starts_at) > now) }));
  const sift = (k?: string) => at.put({ kinds: k && (chosen.includes(k) ? chosen.filter((x) => x !== k) : [...chosen, k]).join(",") });
  const found = id ? q.data?.spaces.find((s) => s.id === id) : undefined, back = `/my/spaces${at.search}`;
  const one = id && (error ? <Failed error={error.error} again={() => error.refetch()} /> : !q.data || !club || !day || !who ? <Waits rows={5} />
    : found ? <SpacePage key={id + day} space={found} club={club} clubs={clubs?.length ?? 1} day={day} who={who} people={people} note={q.isPlaceholderData ? undefined : q.data.note} own={booked.filter((b) => b.space_id === id && dayAt(b.starts_at, b.time_zone) === day)} onWho={(p) => at.put({ for: p })} />
      : <Nothing>This can’t be booked any more. <Link className="link" to={back}>See all courts and fields</Link></Nothing>);
  if (one && !beside) return <><button type="button" className="m-back" aria-label="Back" onClick={() => (key !== "default" ? go(-1) : go(back))}><Drawn name="back" /></button>{one}</>;

  const row = (s: Space) => {
    const mine = booked.filter((b) => b.space_id === s.id && dayAt(b.starts_at, b.time_zone) === day), first = s.times[0];
    return <Row key={s.id} to={`/my/spaces/${s.id}${at.search}`} on={s.id === id} title={s.name} text={said(s.kind, first && `free from ${hour(first.starts_at, zone!)}`)} end={
      mine.length ? <strong><Drawn name="tick" size={15} />{people.length < 2 ? "Booked" : <><Aloud>booked for </Aloud>{few([...new Set(mine.flatMap((b) => names.get(b.person_id) ?? []))])}</>}</strong>
        : s.opens_on ? <small>Opens {longDay(s.opens_on)}</small> : first ? <>{!(people.length < 2 && q.data?.note) && <><u>Book</u><Aloud /></>}<small>{s.times.length === 1 ? "1 time" : `${s.times.length} times`}</small></> : <small>Nothing free</small>} />;
  };
  const list = error ? <Failed error={error.error} again={() => error.refetch()} /> : !all || !day ? <Waits rows={6} /> : (
    <>
      <h2 className="m-day">{dated(day, zone!)}</h2>
      {people.length < 2 && q.data!.note && <Nothing>{q.data!.note}</Nothing>}
      {all.length ? <ul>{all.map(row)}</ul> : <Nothing>There is nothing to book here.</Nothing>}
    </>
  );
  const ahead = <Ahead bookings={bookings} names={people.length > 1 ? names : undefined} />;
  const where = !its && club && clubs!.length > 1 && <span><Clubs club={club} clubs={clubs!} onChoose={(c) => at.put({ club: c, kinds: undefined })} /></span>;
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Courts and fields</h1>{wide && where}</header>
      {!wide && where}
      <div className={beside ? "m-split m-open" : "m-split"}>
        <div>
          <Days today={today} day={day} last={last} has={(d) => booked.some((b) => dayAt(b.starts_at, b.time_zone) === d)} onChoose={(d) => at.put({ day: d === today ? undefined : d })} />
          {kinds.length > 1 && <div className="m-names m-kinds" role="group" aria-label="Kind"><button type="button" aria-pressed={!chosen.length} onClick={() => sift()}>Every kind</button>{kinds.map((k) => <button key={k} type="button" aria-pressed={chosen.includes(k)} onClick={() => sift(k)}>{k}</button>)}</div>}
          {list}
        </div>
        {beside ? one ? <aside className="m-panel" aria-label="Court or field"><Link className="m-x" aria-label="Close" to={back}><Drawn name="close" /></Link>{one}</aside> : <aside className="m-panel" aria-label="Your bookings">{ahead}</aside>
          : bookings.length > 0 && <section className="m-part">{ahead}</section>}
      </div>
    </>
  );
}

/** Today, January 1. */
const dated = (day: string, zone: string) => { const word = dayWord(day, zone); return word.includes(",") ? word : `${word}, ${longDay(day)}`; };

/** What is booked at this club already. */
function Ahead({ bookings, names }: { bookings: SpaceBooking[]; names?: Map<string, string> }) {
  const [open, setOpen] = useState<SpaceBooking>();
  return (
    <>
      <h2>Your bookings</h2>
      {bookings.length ? <ul>{bookings.map((b) => <Row key={b.id} title={b.space} onOpen={() => setOpen(b)} end={names?.get(b.person_id)}
        text={b.state === "cancelled_by_club" ? <>{shortDay(dayAt(b.starts_at, b.time_zone), b.time_zone)}, <span className="m-red">cancelled by the club</span></> : `${shortDay(dayAt(b.starts_at, b.time_zone), b.time_zone)}, ${span(b, b.time_zone)}`} />)}</ul> : <Nothing>Nothing yet.</Nothing>}
      {open && <SpaceBookingSheet booking={bookings.find((b) => b.id === open.id) ?? open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** One court or field on one day: for whom, how long and when. What it costs and until when it can be given up stands right under the button. */
function SpacePage({ space: s, club, clubs, day, who, people, note, own, onWho }: { space: Space; club: Club; clubs: number; day: string; who: Person; people: Person[]; /** Why this person cannot book on this day. */ note?: string | null; /** What is booked here on this day. */ own: SpaceBooking[]; onWho: (id: string) => void }) {
  const client = useQueryClient(), zone = club.time_zone, names = useNames(), alone = people.length < 2, now = useNow();
  const [picked, setLong] = useState<number>(), [start, setStart] = useState<string>(), [change, setChange] = useState<SpaceBooking>();
  const free = s.times.filter((t) => Date.parse(t.starts_at) > now), lengths = [...new Set(free.flatMap((t) => t.lengths))].sort((a, b) => a - b), long = lengths.find((n) => n === picked) ?? lengths[0];
  const times = free.filter((t) => t.lengths.includes(long!)), time = times.find((t) => t.starts_local === start);
  const book = useKept((t: Time, key) => call<SpaceBooking>("/space-bookings", { space_id: s.id, starts_local: t.starts_local, minutes: long, person_id: who.id }, key), (b) => { say(`Booked${alone ? "" : ` for ${who.name}`}, ${span(b, zone)}.`); setStart(undefined); void renew(client); }, () => void renew(client));
  const choose = (what: () => void) => { book.reset(); what(); };
  const last = own[0], stands = last && !time;
  return (
    <div className="m-class">
      <h1 tabIndex={-1}>{s.name}</h1>
      <p className="m-lead">{dated(day, zone)}{clubs > 1 && <><br />{club.name}</>}</p>
      <dl className="m-dl">
        <Fact name="Price">Nothing to pay</Fact>
        {lengths.length === 1 && <Fact name="Length">{long} minutes</Fact>}
      </dl>
      {own.length > 0 && <><h2>{alone ? "Your booking" : "Booked"}</h2><ul>{own.map((b) => <li key={b.id} className="m-person"><span><b>{span(b, zone)}</b>{!alone && <small>{names.get(b.person_id)}</small>}</span><button type="button" className="m-word" aria-label={`Change the booking at ${hour(b.starts_at, zone)}`} onClick={() => setChange(b)}>Change</button></li>)}</ul></>}
      {free.length > 0 && !note && <>
        {lengths.length > 1 && <><h2>How long?</h2><div className="m-names m-kinds" role="group" aria-label="How long">{lengths.map((n) => <button key={n} type="button" aria-pressed={n === long} onClick={() => choose(() => setLong(n))}>{n} minutes</button>)}</div></>}
        <h2>Which time?</h2>
        {parts.map(([name, a, b]) => {
          const its = times.filter((t) => { const h = hourThere(t.starts_at, zone); return h >= a && h < b; });
          return its.length > 0 && <div key={name}><h3>{name[0]!.toUpperCase() + name.slice(1)}</h3><div className="m-names m-kinds" role="group" aria-label={name[0]!.toUpperCase() + name.slice(1)}>{its.map((t) => <button key={t.starts_local} type="button" aria-label={hour(t.starts_at, zone)} aria-pressed={t === time} onClick={() => choose(() => setStart(t.starts_local))}>{clock(t.starts_at, zone).time}</button>)}</div></div>;
        })}
      </>}
      {free.length > 0 && !alone && <><h2>Who is it for?</h2><div role="radiogroup" aria-label="Who is it for?">{people.map((p) => (
        <label key={p.id} className="m-person"><span><b>{p.name}</b>{p.id === who.id && note && <small>{note}</small>}</span><input type="radio" name="for" checked={p.id === who.id} onChange={() => choose(() => onWho(p.id))} /><i className="m-box m-round" aria-hidden="true" /></label>
      ))}</div></>}
      <div className="m-foot">
        {book.error && <Failed error={book.error} />}
        {stands ? <><Button onClick={() => keepDate({ ...last, name: last.space }, club.name)}>Add to calendar</Button><Rule b={last} /></>
          : s.opens_on ? <p>This day can be booked from {dayWord(s.opens_on, zone)}.</p>
            : !free.length ? <p>Nothing is free on this day. Please choose another one.</p>
              : note ? alone && <p>{note}</p>
                : <><Button kind="main" busy={book.isPending} disabled={!time} onClick={() => time && book.mutate(time)}>{time ? `Book ${hour(time.starts_at, zone)}${alone ? "" : ` for ${who.name}`}` : "Choose a time"}</Button>
                  {time && <p>Until {hour(ends(time.starts_at, long!), zone)}. {time.cancel_until ? `Free to cancel until ${until(time.cancel_until, zone)}.` : "It is already too late to cancel this one online."}</p>}</>}
      </div>
      {change && <SpaceBookingSheet booking={own.find((b) => b.id === change.id) ?? change} onClose={() => setChange(undefined)} />}
    </div>
  );
}

const Rule = ({ b }: { b: SpaceBooking }) => (b.can_cancel ? <p>Free to cancel until {until(b.cancel_until, b.time_zone)}.</p> : null);

/** One booking of a court or a field, and giving it up. */
export function SpaceBookingSheet({ booking: b, cancel, onClose }: { booking: SpaceBooking; cancel?: boolean; onClose: () => void }) {
  const client = useQueryClient(), names = useNames(), club = useClubs().data?.find((c) => c.id === b.club_id), [sure, setSure] = useState(Boolean(cancel)), off = b.state === "cancelled_by_club", zone = b.time_zone;
  const leave = useKept((_: void, key) => call<SpaceBooking>(`/space-bookings/${b.id}`, undefined, key, "DELETE"), () => {
    void renew(client);
    say("Booking cancelled.");
    onClose();
  }, () => void renew(client));
  return (
    <Sheet title={sure ? "Cancel booking?" : b.space} onClose={onClose}>
      <p className="m-lead">{sure && <>{b.space}<br /></>}{shortDay(dayAt(b.starts_at, zone), zone)}, {span(b, zone)}</p>
      {off && <p className="m-red">The club cancelled this booking.{b.reason && ` ${b.reason}`}</p>}
      <dl className="m-dl">
        {names.size > 1 && <Fact name="For">{names.get(b.person_id)}</Fact>}
        {!sure && club && <Fact name="Club">{club.name}</Fact>}
        {sure && <Fact name="Cost">Nothing</Fact>}
      </dl>
      <div className="m-foot">
        {leave.error && <Failed error={leave.error} />}
        {sure ? <><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>Cancel booking</Button><button type="button" className="m-word" onClick={onClose}>Keep booking</button></>
          : off ? <LinkButton kind="main" to="/my/spaces" onClick={onClose}>Find another time</LinkButton>
            : <>{b.can_cancel ? <><Button onClick={() => setSure(true)}>Cancel booking</Button><Rule b={b} /></> : <p>To change this booking, please see the front desk.</p>}<button type="button" className="m-word" onClick={() => keepDate({ ...b, name: b.space }, club?.name ?? "")}>Add to calendar</button></>}
      </div>
    </Sheet>
  );
}
