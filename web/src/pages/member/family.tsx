import { useState } from "react";
import { Link } from "react-router";
import type { Schemas } from "../../api";
import { BookingSheet } from "./booking";
import { ageOn, type Booking, dayAt, type Relative, useBookings, useChildren, useFamily, usePapers, useVisit } from "./data";
import { SignButton } from "./papers";
import { Back, both, Face, Nothing, Part } from "./parts";
import { Agenda } from "./week";

const mays: [string, string][] = [["book_for", "book classes"], ["sign_for", "sign papers"]];

/** Everyone the member may look after, with what is ahead for each. */
export function Family() {
  const children = useChildren(), visit = useVisit(), { people } = useFamily(), asked = both(children, visit);
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Family</h1>
      {asked.isPending || asked.error || !children.data?.length || !visit.data
        ? <Part title="Children" asked={asked}><Nothing>Nobody is linked to you. To add a child, please see the front desk.</Nothing></Part>
        : <div className="m-children">{children.data.map((c) => <One key={c.id} c={c} who={people.find((p) => p.id === c.id)} zone={visit.data.club.time_zone} />)}</div>}
    </>
  );
}

function One({ c, who, zone }: { c: Schemas["Child"]; who?: Relative; zone: string }) {
  const bookings = useBookings(), papers = usePapers().data?.filter((p) => p.person_id === c.id) ?? [];
  const [open, setOpen] = useState<Booking>();
  const ahead = bookings.data?.bookings.filter((b) => b.person_id === c.id).slice(0, 5) ?? [], age = ageOn(dayAt(new Date(), zone), c.birth_date);
  const may = mays.filter(([right]) => c.rights.includes(right)).map(([, word]) => word);
  return (
    <section className="m-child">
      <header>{who && <Face who={who} />}<div><h2>{c.first_name} {c.last_name}</h2><p className="quiet">{[age !== undefined && `Age ${age}`, may.length > 0 && `you can ${may.join(" and ")}`].filter(Boolean).join(", ")}</p></div></header>
      {papers.length > 0 && <ul className="m-needs">{papers.map((p) => <li key={p.id}><div><b>{p.title}</b><small>To sign for {c.first_name}</small></div><SignButton paper={p} main /></li>)}</ul>}
      <Part title="Coming up" asked={bookings}>
        {ahead.length ? <Agenda bookings={ahead} onOpen={setOpen} /> : <Nothing>Nothing booked.{c.rights.includes("book_for") && <> <Link className="link" to="/my/classes">Find a class</Link></>}</Nothing>}
      </Part>
      {open && <BookingSheet booking={open} onClose={() => setOpen(undefined)} />}
    </section>
  );
}
