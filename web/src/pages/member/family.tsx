import { Link } from "react-router";
import type { Schemas } from "../../api";
import { Failed } from "../../ui";
import { Coming, together } from "./coming";
import { ageOn, dayAt, useAlsoCovered, useBookings, useChildren, useFamily, usePapers, useVisit } from "./data";
import { ToSign } from "./papers";
import { Back, both, Nothing, Part, Row, Waits } from "./parts";

const mays: [string, string][] = [["book_for", "book classes"], ["sign_for", "sign papers"]];

/** Everyone the member may look after, with what is ahead for each. */
export function Family() {
  const children = useChildren(), visit = useVisit(), others = useAlsoCovered() ?? [], asked = both(children, visit);
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Family</h1>
      {asked.isPending || asked.error || !children.data?.length || !visit.data
        ? <Part title="Children" asked={asked}><Nothing>Nobody is linked to you. To add a child, please see the front desk.</Nothing></Part>
        : <div className="m-children">{children.data.map((c) => <One key={c.id} c={c} zone={visit.data.club.time_zone} />)}</div>}
      {others.length > 0 && <div className="m-children"><Part title="Also on your membership"><ul>{others.map((name) => <Row key={name} title={name} text={`You can't book or sign for ${name}.`} />)}</ul></Part></div>}
    </>
  );
}

function One({ c, zone }: { c: Schemas["Child"]; zone: string }) {
  const bookings = useBookings(), { people } = useFamily(), papers = usePapers().data?.filter((p) => p.person_id === c.id) ?? [];
  const ahead = bookings.data?.bookings.filter((b) => b.person_id === c.id).slice(0, 5) ?? [], age = ageOn(dayAt(new Date(), zone), c.birth_date);
  const not = mays.filter(([right]) => !c.rights.includes(right)).map(([, word]) => word);
  return (
    <section className="m-child">
      <h2>{c.first_name} {c.last_name}</h2>
      {age !== undefined && <p className="m-note">Age {age}</p>}
      {not.length > 0 && <p>You can't {not.join(" or ")} for {c.first_name}. To change that, please see the front desk.</p>}
      {papers.length > 0 && <ul>{papers.map((p) => <li key={p.id}><ToSign paper={p} /></li>)}</ul>}
      {bookings.error ? <Failed error={bookings.error} again={() => bookings.refetch()} /> : bookings.isPending ? <Waits rows={2} /> : ahead.length ? <Coming all={together(ahead, people)} alone /> : <Nothing>Nothing booked. {c.rights.includes("book_for") && <Link className="link" to={`/my/classes?for=${c.id}`}>Find a class</Link>}</Nothing>}
    </section>
  );
}
