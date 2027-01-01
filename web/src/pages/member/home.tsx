import { useState } from "react";
import { Link } from "react-router";
import { money, phone } from "../../format";
import { Button, Failed, LinkButton } from "../../ui";
import { Asked, useLeaving, useRequests } from "./asked";
import { BookingSheet } from "./booking";
import { type Booking, type ClubDay, due, hour, longDay, shortDay, span, starts, type Usual, useBalance, useBookings, useClubDay, useFamily, useLook, useNow, usePapers, useUsual, useVisit, wall, wallNow } from "./data";
import { SignButton } from "./papers";
import { Drawn, Part, Photo } from "./parts";
import { everything, PayButton } from "./pay";
import { useReceipts } from "./receipts";
import { ClassSheet } from "./sheet";
import { Lanes, moved } from "./week";

export function Home() {
  const visit = useVisit().data, asked = useBookings(), { people } = useFamily(), papers = usePapers(), balance = useBalance(), now = useNow();
  const [open, setOpen] = useState<{ booking: Booking; cancel?: boolean }>();
  const all = asked.data?.bookings;
  const owes = due(balance.data), needs = [papers, balance].find((a) => a.error);
  // What it is for, when it is one bill. Several are a sum, and the list of bills says what of.
  const bills = useReceipts().data?.pages[0]?.receipts.filter((r) => r.state === "open") ?? [];
  const its = (b: { club_id: string; currency: string; owes_minor: number }) => { const open = bills.filter((r) => r.club_id === b.club_id && r.total.currency === b.currency); return open.length === 1 && open[0]!.total.amount_minor === b.owes_minor && `${open[0]!.what}, ${longDay(open[0]!.date)}`; };
  const todo = (papers.data?.length ?? 0) + owes.length > 0;
  return (
    <>
      <h1 className="hidden" tabIndex={-1}>Home</h1>
      {asked.error ? <div className="m-no-next"><Failed error={asked.error} again={() => asked.refetch()} /></div> : <Next all={all} now={now} onOpen={(booking) => setOpen({ booking })} />}
      <Asked />
      <div className={todo || needs ? "m-two" : undefined}>
        {(todo || needs) && (
          <Part title="Needs you" asked={needs}>
            <ul className="m-needs">
              {papers.data?.map((p) => {
                const who = people.find((x) => x.id === p.person_id);
                return <li key={p.id + p.person_id}><div><b>{p.title}</b><small>{who && !who.you ? `To sign for ${who.name}` : "To sign"}</small></div><SignButton paper={p} main /></li>;
              })}
              {owes.map((b) => <li key={b.club_id + b.currency}><div><b>Pay {money(b.owes_minor, b.currency)}</b><small>{[its(b), owes.length > 1 && b.club].filter(Boolean).join(", ") || "Several bills"}</small></div><PayButton bill={everything(b)} small /></li>)}
            </ul>
          </Part>
        )}
        {visit && <Club club={visit.club} now={now} />}
      </div>
      <Part title={people.length > 1 ? "Your family’s week" : "Your week"} end={<Link className="m-more" to="/my/bookings">All bookings</Link>}>
        {!asked.error && <Lanes bookings={all} onOpen={(booking) => setOpen({ booking })} />}
      </Part>
      <Usually />
      {open && <BookingSheet {...open} booking={all?.find((b) => b.id === open.booking.id) ?? open.booking} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** What is on next, whoever goes, and the code that opens the door to it. */
function Next({ all, now, onOpen }: { all?: Booking[]; now: number; onOpen: (b: Booking) => void }) {
  const { people } = useFamily(), leaving = useLeaving(), club = useLook()?.picture;
  if (!all) return <section className="m-hero m-wait" role="status"><span className="hidden">Loading</span></section>;
  // A place on the waitlist is not a class to go to yet.
  const b = all.find((x) => x.state === "booked" && !x.cancelled_by_club && Date.parse(x.ends_at) > now), who = people.find((p) => p.id === b?.person_id);
  return (
    <section className="m-hero" aria-label="On next">
      <Photo id={b?.picture ?? club} />
      <div>
        {b ? (
          <>
            <p className="m-soon">{starts(b, b.time_zone, now)}</p>
            <h2>{b.name}</h2>
            {leaving(b) ? <p className="m-news">Checking your cancellation</p> : moved(b) && <p className="m-news">{moved(b)}</p>}
            <p>{[span(b, b.time_zone), b.room].filter(Boolean).join(", ")}{(b.coach || (who && !who.you)) && <><br />{[who && !who.you && `For ${who.name}`, b.coach && `with ${b.coach}`].filter(Boolean).join(", ")}</>}</p>
          </>
        ) : <><h2>Nothing booked</h2><p>Your next class will stand here.</p></>}
        <div className="m-do">
          <LinkButton to="/my/code">Show door code</LinkButton>
          {b ? <Button onClick={() => onOpen(b)}>Details</Button> : <LinkButton to="/my/classes">Find a class</LinkButton>}
        </div>
      </div>
    </section>
  );
}

/** When the club is open today, in its own words and by its own clock. */
function today(d: ClubDay, zone: string, now: number) {
  if (d.closed) return { main: d.why ? `Closed today, ${d.why}` : "Closed today", rest: [] };
  const at = wallNow(now, zone), say = (h: ClubDay["hours"][number]) => (at < h.opens ? `opens at ${wall(h.opens)}` : at < h.closes || h.closes <= h.opens ? `open until ${wall(h.closes)}` : "closed now");
  // The hours without an area are the club's own. Several a day mean that it closes in between.
  const own = d.hours.filter((h) => !h.area), first = own.find((h) => at < h.closes || h.closes <= h.opens) ?? own.at(-1);
  const big = (s: string) => s[0]!.toUpperCase() + s.slice(1);
  return { main: first && big(say(first)), rest: d.hours.filter((h) => h.area).map((h) => `${h.area} ${say(h)}`) };
}

function Club({ club, now }: { club: { id: string; name: string; time_zone: string; phone: string | null }; now: number }) {
  const day = useClubDay(club.id).data, call = day?.phone ?? club.phone, says = day && today(day, club.time_zone, now);
  return (
    <Part title="The club today">
      <div className="m-club-day">
        {says?.main && <b>{says.main}</b>}
        {says?.rest.map((r) => <span key={r}>{r}</span>)}
        {day?.address && <span className="quiet m-address">{day.address}</span>}
        {!says?.main && !day?.address && <b>{club.name}</b>}
        <div className="m-do">
          {call && <a className="button plain small" href={`tel:${call.replace(/[^+\d]/g, "")}`} aria-label={`Call ${phone(call)}`}><Drawn name="phone" size={20} />Call</a>}
          {day?.address && <a className="button plain small" target="_blank" rel="noreferrer" href={`https://www.google.com/maps/dir/?api=1&destination=${encodeURIComponent(`${club.name}, ${day.address.replace(/\s*\n\s*/g, ", ")}`)}`}><Drawn name="way" size={20} />Directions</a>}
        </div>
      </div>
    </Part>
  );
}

/** What the member keeps coming to, with the next one of each. Without any the part is not there. */
function Usually() {
  const all = useUsual().data ?? [], requests = useRequests().data, [open, setOpen] = useState<Usual>();
  if (!all.length) return null;
  const when = (u: Usual) => `${shortDay(u.class.date, u.time_zone)}, ${hour(u.class.starts_at, u.time_zone)}`;
  return (
    <Part title="Classes you usually take" end={<Link className="m-more" to="/my/classes">All classes</Link>}>
      <ul className="m-again">
        {all.map((u) => (
          <li key={u.class.id}><Photo id={u.class.picture} /><b>{u.class.name}</b><small>{when(u)}</small>{requests?.some((r) => r.class_id === u.class.id) ? <span className="m-tag m-checking">Checking</span> : <Button small aria-label={`${u.class.state === "open" ? "Book" : "Join the waitlist for"} ${u.class.name}, ${when(u)}`} onClick={() => setOpen(u)}>{u.class.state === "open" ? "Book" : "Waitlist"}</Button>}</li>
        ))}
      </ul>
      {open && <ClassSheet c={all.find((u) => u.class.id === open.class.id)?.class ?? open.class} club={{ name: open.club, time_zone: open.time_zone }} onClose={() => setOpen(undefined)} />}
    </Part>
  );
}
