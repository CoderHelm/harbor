import { useState } from "react";
import { Link } from "react-router";
import { money, phone } from "../../format";
import { Button, Failed, LinkButton } from "../../ui";
import { BookingSheet } from "./booking";
import { type Booking, changed, dayAt, dayWord, hour, inLine, minutes, said, useBalance, useBookings, useMe, useNames, usePapers, useVisit, weekday } from "./data";
import { SignButton } from "./papers";
import { everything, PayButton } from "./pay";
import { Fact, Part, Row, Waits } from "./parts";

export const when = (b: Booking) => `${dayWord(dayAt(b.starts_at, b.time_zone), b.time_zone)}, ${hour(b.starts_at, b.time_zone)}`;

export const Day = ({ day }: { day: string }) => <span className="m-day"><small>{weekday(day)}</small><b>{Number(day.slice(8))}</b></span>;

/** Whose class it is, in the same place on every line. */
function Whose({ id, names }: { id: string; names: Map<string, string> }) {
  const you = useMe().data?.id === id;
  return <span className={you ? "m-whose you" : "m-whose"}>{you ? "You" : names.get(id)}</span>;
}

export function BookingRow({ b, names, own, onOpen }: { b: Booking; names: Map<string, string>; /** The page says whose it is. */ own?: boolean; onOpen: () => void }) {
  const news = changed(b);
  return <Row lead={<Day day={dayAt(b.starts_at, b.time_zone)} />} title={b.name} text={<>{news && <strong className="m-news">{news}</strong>}{said((!news || b.cancelled_by_club) && hour(b.starts_at, b.time_zone), b.room, inLine(b))}</>} end={!own && names.size > 1 && <Whose id={b.person_id} names={names} />} onOpen={onOpen} />;
}

export function Home() {
  const visit = useVisit().data, bookings = useBookings(), papers = usePapers(), balance = useBalance(), names = useNames();
  const [open, setOpen] = useState<{ booking: Booking; cancel?: boolean }>();
  const all = bookings.data?.bookings ?? [];
  // A place on the waitlist is not a class to go to yet.
  const first = all.find((b) => b.state === "booked");
  const rest = all.filter((b) => b !== first).slice(0, 4);
  const owes = balance.data?.filter((b) => b.owes_minor > 0) ?? [];
  // The next class as the list of classes shows it, or the club when nothing is booked. Another room would mislead.
  const picture = visit?.pictures[first ? first.name : ""];
  return (
    <>
      <h1 className="hidden">Home</h1>
      {bookings.error ? <Failed error={bookings.error} again={() => bookings.refetch()} /> : bookings.isPending ? <div className="m-next waits" role="status"><span className="hidden">Loading</span></div> : (
        <section className="m-next">
          <div className="m-shot">
            {picture && <img src={picture} alt="" />}
            {first ? <div><h2>{when(first)}</h2><p>{first.name}</p>{first.moved_from && <p className="m-news">{changed(first, true)}</p>}<small>{said(first.room, first.coach, `${minutes(first)} min`, names.size > 1 && names.get(first.person_id))}</small></div>
              : <div><h2>Nothing booked</h2><p>{visit?.club.name}</p></div>}
          </div>
          <div className="m-two">
            <LinkButton kind="main" to="/my/code">Door code</LinkButton>
            {first ? first.can_cancel && <Button onClick={() => setOpen({ booking: first, cancel: true })}>Cancel booking</Button> : <LinkButton to="/my/classes">Find a class</LinkButton>}
          </div>
        </section>
      )}
      <div className="m-cols">
        <div>
          {(papers.isPending || balance.isPending || papers.error || balance.error || papers.data.length > 0 || owes.length > 0) && (
            <Part title="To do" asked={papers.error ? papers : balance.error ? balance : papers.isPending ? papers : balance}>
              <ul>
                {papers.data?.map((p) => <Row key={p.id + p.person_id} title={p.title} text={`To sign, for ${names.get(p.person_id) ?? "you"}`} end={<SignButton paper={p} />} />)}
                {owes.map((b) => <Row key={b.club_id + b.currency} title={`${money(b.owes_minor, b.currency)} to pay`} text={b.club} end={<PayButton bill={everything(b)} />} />)}
              </ul>
            </Part>
          )}
          {bookings.isPending ? <Part title="Coming up"><Waits /></Part> : rest.length > 0 && (
            <Part title="Coming up" end={all.length > rest.length + 1 && <Link className="link" to="/my/bookings">All {all.length}</Link>}>
              <ul>{rest.map((b) => <BookingRow key={b.id} b={b} names={names} onOpen={() => setOpen({ booking: b })} />)}</ul>
            </Part>
          )}
        </div>
        {visit && (
          <Part title="Your club">
            <dl>
              <Fact name="Club">{visit.club.name}</Fact>
              {visit.club.phone && <Fact name="Phone"><a className="link" href={`tel:${visit.club.phone.replace(/[^+\d]/g, "")}`}>{phone(visit.club.phone)}</a></Fact>}
            </dl>
          </Part>
        )}
      </div>
      {open && <BookingSheet {...open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** Everything ahead, for the member and the children. */
export function Bookings() {
  const bookings = useBookings(), names = useNames();
  const [open, setOpen] = useState<Booking>();
  const [only, setOnly] = useState<string>();
  const every = bookings.data?.bookings ?? [], all = only ? every.filter((b) => b.person_id === only) : every;
  const people = [...names].filter(([id]) => every.some((b) => b.person_id === id)), me = useMe().data?.id;
  return (
    <>
      <h1 tabIndex={-1}>Your bookings</h1>
      {people.length > 1 && (
        <div className="m-groups" role="group" aria-label="Whose classes">
          {[undefined, ...people].map((p) => <button key={p?.[0] ?? ""} type="button" aria-pressed={p?.[0] === only} onClick={() => setOnly(p?.[0])}>{!p ? "All" : p[0] === me ? "You" : p[1]}</button>)}
        </div>
      )}
      <Part title="Coming up" asked={bookings} rows={5}>
        {all.length ? <ul>{all.map((b) => <BookingRow key={b.id} b={b} names={names} own={Boolean(only)} onOpen={() => setOpen(b)} />)}</ul> : <p className="m-nothing">Nothing booked. <Link to="/my/classes">Find a class</Link></p>}
      </Part>
      {open && <BookingSheet booking={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}
