import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useClub } from "../../club";
import { date } from "../../format";
import { useMay } from "../../session";
import { Button, Empty, Failed, List, Loading, Problem, Section, TextButton } from "../../ui";
import { AppointmentForm } from "./appointment";
import { ask, clubMoment, longDay } from "./data";
import { dayOf, span } from "./plan";
import { Booked } from "./hold-form";
import { CancelBooking } from "./session";
import "../schedule.css";

type Booking = Schemas["PersonBooking"];
/** Another system that keeps the line may not say at which place somebody stands. When it did, the number comes with its time. */
const inLine = (b: Booking, zone?: string) => (!b.waitlist_position || (b.waitlist_told_at && !zone) ? "On the waitlist" : `Number ${b.waitlist_position} on the waitlist${b.waitlist_told_at ? ` as of ${clubMoment(b.waitlist_told_at, zone!)}` : ""}`);
type Court = Schemas["SpaceBooking"];
const courtDay = (b: Court) => `/schedule?view=day&by=room&day=${dayOf(b.starts_local)}`;
const states: Record<string, string> = { attended: "Attended", no_show: "No-show", cancelled: "Cancelled", booked: "Not checked in", waiting: "Stayed on the waitlist" };

/** The next three, for the overview. */
export function NextBookings({ person }: { person: string }) {
  const q = useQuery({ queryKey: ["schedule", "person", person], queryFn: () => ask(api.GET("/v1/people/{id}/bookings", { params: { path: { id: person } } })) });
  const { clubs } = useClub();
  if (q.error) return <Section title="Next bookings"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  const next = q.data && [
    ...q.data.upcoming.map((b) => ({ id: b.id, name: b.name, to: `/schedule?day=${dayOf(b.starts_local)}&class=${b.session_id}`, about: [b.instructor, b.space, b.club], b, status: b.state === "waiting" ? inLine(b, clubs.find((c) => c.name === b.club)?.time_zone) : b.spot ? `Spot ${b.spot}` : "Booked" })),
    ...q.data.spaces.filter((b) => b.state === "booked").map((b) => ({ id: b.id, name: b.space, to: courtDay(b), about: ["Court or field"], b, status: "Booked" })),
  ].sort((a, b) => a.b.starts_local.localeCompare(b.b.starts_local)).slice(0, 3);
  return (
    <Section title="Next bookings" aside={<Link to={`/members/${person}/bookings`}>All bookings</Link>}>
      {!next ? <Loading rows={2} /> : !next.length ? <p className="quiet">Nothing booked.</p> : <List label="Next bookings" first="What" rows={next} id={(b) => b.id} name={(b) => b.name} to={(b) => b.to} sub={(b) => b.about.filter(Boolean).join(", ")} columns={[
        { name: "When", phone: true, cell: ({ b }) => <>{longDay(dayOf(b.starts_local))}<small>{span(b)}</small></> },
        { name: "Status", cell: (b) => b.status },
      ]} />}
    </Section>
  );
}

/** What a member has booked, what is left in their packs, and what they came to. */
export function MemberBookings({ person }: { person: { id: string; first_name: string } }) {
  const q = useQuery({ queryKey: ["schedule", "person", person.id], queryFn: () => ask(api.GET("/v1/people/{id}/bookings", { params: { path: { id: person.id } } })) });
  const { clubs } = useClub();
  const [cancelling, setCancelling] = useState<Booking>();
  const [court, setCourt] = useState<Court>();
  const [timing, setTiming] = useState(false);
  const books = useMay("bookings.write");
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  const book = timing && <AppointmentForm person={person} onClose={() => setTiming(false)} />;
  const { upcoming, spaces, past, packs, levels } = q.data;
  const to = (b: Booking) => `/schedule?day=${dayOf(b.starts_local)}&class=${b.session_id}`;
  const when = (b: Booking) => <>{longDay(dayOf(b.starts_local))}<small>{span(b)}</small></>;
  const moment = (b: Booking) => <span className="on-phone">{longDay(dayOf(b.starts_local))}, {span(b)}</span>;
  const zoneOf = (b: Booking) => clubs.find((c) => c.name === b.club)?.time_zone;
  const place = (b: Booking) => (b.state === "waiting" ? inLine(b, zoneOf(b)) : b.spot ? `Spot ${b.spot}` : "Booked");
  const until = (b: Booking) => {
    const zone = zoneOf(b);
    return b.state !== "waiting" && !b.enrolment_id && zone && `Free to cancel until ${clubMoment(b.free_until, zone)}`;
  };
  if (!upcoming.length && !spaces.length && !past.length && !packs.length && !levels.length) return <><Empty title="Nothing booked yet" action={books && <Button onClick={() => setTiming(true)}>Book time with a coach</Button>}>To book {person.first_name} into a class, open it in the <Link className="link" to="/schedule">calendar</Link>.</Empty>{book}</>;
  return (
    <>
      <Section title="Coming up" aside={<>{books && <TextButton onClick={() => setTiming(true)}>Book time with a coach</TextButton>}<Link to="/schedule">Calendar</Link></>}>
        {upcoming.length ? <List label="Coming up" first="Class" rows={upcoming} id={(b) => b.id} name={(b) => b.name} to={to} sub={(b) => <>{moment(b)}{[b.instructor, b.space, b.club].filter(Boolean).join(", ")}<span className="on-phone">{[place(b), until(b)].filter(Boolean).join(". ")}</span></>} columns={[
          { name: "When", cell: when },
          { name: "Status", cell: (b) => <>{place(b)}{until(b) && <small>{until(b)}</small>}</> },
          { name: "Actions", quiet: true, right: true, phone: true, cell: (b) => books && !b.enrolment_id && <Button small aria-label={`Cancel ${b.name}, ${longDay(dayOf(b.starts_local))}, ${span(b)}`} onClick={() => setCancelling(b)}>Cancel</Button> },
        ]} /> : <p className="quiet">Nothing booked.</p>}
      </Section>
      {spaces.length > 0 && <Section title="Courts and fields"><List label="Courts and fields" first="Where" rows={spaces} id={(b) => b.id} name={(b) => b.space} to={courtDay} sub={(b) => <><span className="on-phone">{longDay(dayOf(b.starts_local))}, {span(b)}</span>{clubs.find((c) => c.id === b.club_id)?.name}</>} columns={[
        { name: "When", cell: (b) => <>{longDay(dayOf(b.starts_local))}<small>{span(b)}</small></> },
        { name: "Status", cell: (b) => (b.state === "booked" ? "Booked" : <>Cancelled by the club{b.reason && <small>{b.reason}</small>}</>) },
        { name: "Actions", quiet: true, right: true, phone: true, cell: (b) => books && b.state === "booked" && <Button small aria-label={`Cancel ${b.space}, ${longDay(dayOf(b.starts_local))}, ${span(b)}`} onClick={() => setCourt(b)}>Cancel</Button> },
      ]} /></Section>}
      {packs.length > 0 && <Section title="Packs"><List label="Packs" first="Pack" rows={packs} id={(p) => p.id} name={(p) => p.name} sub={(p) => p.expires_on && `Until ${date(p.expires_on)}`} columns={[{ name: "Left", right: true, phone: true, cell: (p) => (p.used >= p.sessions ? <Problem>None left</Problem> : `${p.sessions - p.used} of ${p.sessions} left`) }]} /></Section>}
      {levels.length > 0 && <Section title="Levels passed"><List label="Levels passed" first="Level" rows={levels} id={(l) => l.group + l.name} name={(l) => l.name} sub={(l) => l.group} columns={[{ name: "When", phone: true, cell: (l) => <>{date(l.passed_on)}<small>{l.recorded_by}</small></> }]} /></Section>}
      {past.length > 0 && <Section title="Earlier"><List label="Earlier" first="Class" rows={past} id={(b) => b.id} name={(b) => b.name} to={to} sub={(b) => <>{moment(b)}{b.club}</>} columns={[
        { name: "When", cell: when }, { name: "What happened", phone: true, cell: (b) => <>{states[b.state]}{b.late && <small>Late</small>}</> },
      ]} /></Section>}
      {book}
      {court && <Booked id={court.id} h={{ ...court, title: court.space, person: person.first_name }} onClose={() => setCourt(undefined)} />}
      {cancelling && <CancelBooking p={{ id: cancelling.id, first_name: person.first_name }} s={cancelling} late={cancelling.state === "booked" && new Date(cancelling.free_until) <= new Date()} onClose={() => setCancelling(undefined)} />}
    </>
  );
}
