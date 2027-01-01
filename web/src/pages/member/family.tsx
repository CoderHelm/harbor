import { useState } from "react";
import { Link } from "react-router";
import type { Schemas } from "../../api";
import { lettersOf } from "../../ui";
import { BookingSheet } from "./booking";
import { ageOn, type Booking, dayAt, useBookings, useChildren, useMe, useNames, usePapers, useVisit } from "./data";
import { BookingRow } from "./home";
import { SignButton } from "./papers";
import { both, Nothing, Part, Row } from "./parts";

const mays: [string, string][] = [["book_for", "book classes"], ["sign_for", "sign papers"]];

/** Everyone the member may look after, with what is ahead for each. */
export function Family() {
  const children = useChildren(), visit = useVisit(), asked = both(children, visit);
  return (
    <>
      <h1 tabIndex={-1}>Family</h1>
      {asked.isPending || asked.error || !children.data?.length || !visit.data
        ? <Part title="Children" asked={asked}><Nothing>Nobody is linked to you. To add a child, please see the front desk.</Nothing></Part>
        : children.data.map((c) => <One key={c.id} c={c} zone={visit.data.club.time_zone} />)}
    </>
  );
}

function One({ c, zone }: { c: Schemas["Child"]; zone: string }) {
  const bookings = useBookings(), papers = usePapers().data?.filter((p) => p.person_id === c.id) ?? [], names = useNames();
  const [open, setOpen] = useState<Booking>();
  const ahead = bookings.data?.bookings.filter((b) => b.person_id === c.id).slice(0, 5) ?? [], age = ageOn(dayAt(new Date(), zone), c.birth_date);
  const may = mays.filter(([right]) => c.rights.includes(right)).map(([, word]) => word);
  return (
    <section className="m-child">
      <header><span className="m-face" aria-hidden="true">{lettersOf(`${c.first_name} ${c.last_name}`)}</span><div><h2>{c.first_name} {c.last_name}</h2><p className="quiet">{[age !== undefined && `Age ${age}`, may.length > 0 && `you can ${may.join(" and ")}`].filter(Boolean).join(", ")}</p></div></header>
      {papers.length > 0 && <Part title="To sign"><ul>{papers.map((p) => <Row key={p.id} title={p.title} end={<SignButton paper={p} />} />)}</ul></Part>}
      <Part title="Coming up" asked={bookings}>
        {ahead.length ? <ul>{ahead.map((b) => <BookingRow key={b.id} b={b} names={names} own onOpen={() => setOpen(b)} />)}</ul> : <Nothing>Nothing booked.{c.rights.includes("book_for") && <> <Link className="link" to="/my/classes">Find a class</Link></>}</Nothing>}
      </Part>
      {open && <BookingSheet booking={open} onClose={() => setOpen(undefined)} />}
    </section>
  );
}

/** On a phone the pages that have no place in the bar are here. */
export function Account() {
  const me = useMe().data, family = useChildren().data, papers = usePapers().data;
  const pages: [string, string, string?][] = [
    ["/my/membership", "Membership", "Your plan, freeze or end it"],
    ["/my/family", "Family", family?.map((c) => c.first_name).join(", ")],
    ["/my/bookings", "Bookings", "Everything you have booked"],
    ["/my/papers", "Papers", papers && (papers.length ? `${papers.length} to sign` : "Everything is signed")],
    ["/my/messages", "Messages", "From the club"],
  ];
  return (
    <>
      <h1 tabIndex={-1}>Account</h1>
      {me && <p className="quiet">{me.preferred_name || me.first_name} {me.last_name}</p>}
      <ul className="m-pages">{pages.map(([to, name, text]) => <li key={to}><Link className="m-row" to={to}><span className="m-what"><b>{name}</b><small>{text || "\u00a0"}</small></span></Link></li>)}</ul>
    </>
  );
}
