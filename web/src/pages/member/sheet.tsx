import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Failure } from "../../api";
import { local } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Failed } from "../../ui";
import { isAsked, useRequests } from "./asked";
import { BookingSheet } from "./booking";
import { keepDate } from "./calendar";
import { CoachOf, showsCoach } from "./coach";
import { ageOn, type Booking, call, type Class, type Club, dayAt, hour, inLine, minutes, renew, said, shortDay, span, until, useBookings, useCover } from "./data";
import { Drawn, Fact, Sheet } from "./parts";
import { Chosen, type Person, usePeople } from "./who";

const names = (all: string[]) => (all.length < 2 ? all.join("") : `${all.slice(0, -1).join(", ")} and ${all.at(-1)}`);
/** What came of it for each, since a place is asked for one person at a time. */
type Came = { who: Person; booking?: Booking; why?: string; /** The club was asked and has not answered yet. */ asked?: boolean };

/** A class, and who is going. Only children the member may book for are offered. What it costs and until when it can be given up is said before the button. */
export function ClassSheet({ c, club, onClose }: { c: Class; club: Pick<Club, "name" | "time_zone">; onClose: () => void }) {
  const client = useQueryClient(), each = useKeptEach(), requests = useRequests().data, people = usePeople("book_for"), zone = club.time_zone;
  const own = useBookings().data?.bookings.filter((b) => b.class_id === c.id && !b.cancelled_by_club) ?? [];
  const bookable = ["open", "waitlist"].includes(c.state), wait = c.state === "waitlist", cover = useCover(c.id, bookable);
  const [picked, setPicked] = useState<string[]>(), [change, setChange] = useState<Booking>(), [came, setCame] = useState<Came[]>();
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();

  const ages = c.min_age && c.max_age ? `${c.min_age} to ${c.max_age}` : c.min_age ? `${c.min_age} and older` : c.max_age ? `up to ${c.max_age}` : undefined;
  const fits = (born?: string | null) => { const age = ageOn(c.date, born); return age === undefined || ((c.min_age ?? 0) <= age && age <= (c.max_age ?? 200)); };
  const rows = people.map((who) => {
    const has = own.find((b) => b.person_id === who.id), asked = requests?.some((r) => r.class_id === c.id && r.person_id === who.id), its = cover.data?.find((x) => x.person_id === who.id);
    return { who, has, asked, its, why: asked ? "The club is checking this" : has ? inLine(has) || "Booked" : !fits(who.born) ? `For ages ${ages}` : its && !its.covered ? (its.why ?? "Please see the front desk.") : undefined };
  });
  const free = rows.filter((r) => !r.why);
  // The member alone to begin with, or the first child who can go. Nobody chosen is a choice as well.
  const going = picked ? free.filter((r) => picked.includes(r.who.id)) : free.slice(0, 1);
  const late = Boolean(c.free_until) && Date.parse(c.free_until!) <= Date.now();
  const costs = [c.late_cost, c.missed_cost].filter(Boolean).join(" ");
  const by = [...new Set(going.map((r) => r.its?.by).filter(Boolean))];

  // One person after the other, each with a key of their own, so pressing twice books once. Who got in and who did not is kept apart.
  const book = async () => {
    setBusy(true);
    setError(undefined);
    const all: Came[] = [];
    let last: unknown;
    for (const { who } of going) {
      try {
        all.push({ who, booking: await each(who.id, (key) => call<Booking>("/bookings", { class_id: c.id, person_id: who.id, or_wait: wait }, key)) });
      } catch (e) {
        last = e;
        all.push({ who, why: e instanceof Failure ? e.message : "Something went wrong. Try again.", asked: isAsked(e) });
      }
    }
    setBusy(false);
    if (all.some((x) => x.booking || x.asked)) setCame(all); else setError(last);
    void renew(client);
  };

  if (change) return <BookingSheet booking={own.find((b) => b.id === change.id) ?? change} onClose={onClose} />;
  if (came) return <Done c={c} zone={zone} came={came} place={said(c.room, club.name)} onAgain={() => { setPicked(came.filter((x) => !x.booking && !x.asked).map((x) => x.who.id)); setCame(undefined); }} onClose={onClose} />;
  const text = wait ? "Join the waitlist" : "Book", only = people.length === 1;
  return (
    <Sheet title={c.name} photo={c.picture} onClose={onClose}>
      <p className="m-when">{shortDay(c.date, zone)}, {span(c, zone)}</p>
      <dl className="m-facts">
        {c.room && <Fact name="Where">{c.room}</Fact>}
        {c.coach && !showsCoach(c) && <Fact name="Coach">{c.coach}</Fact>}
        <Fact name="Places">{places(c, zone) || "Started"}</Fact>
        {bookable && by.length > 0 && <Fact name="Covered by">{by.join(", ")}</Fact>}
        {(!c.coach || showsCoach(c)) && <Fact name="Length">{minutes(c)} minutes</Fact>}
      </dl>
      {c.description && <p className="m-about">{c.description}</p>}
      <CoachOf of={c} />
      {(bookable || rows.some((r) => r.has || r.asked)) && !(only && free.length) && (
        <><h3>Who’s going?</h3><ul className="m-who">{rows.filter((r) => bookable || r.has || r.asked).map((r) => <Chosen key={r.who.id} who={r.who} why={r.why} on={going.includes(r)} text={cover.isPending ? "\u00a0" : r.its?.by}
          end={r.has && <Button small aria-label={`Change the booking of ${r.who.name}`} onClick={() => setChange(r.has)}>Change</Button>}
          onChange={(on) => { setError(undefined); setPicked([...going.map((g) => g.who.id).filter((id) => id !== r.who.id), ...(on ? [r.who.id] : [])]); }} />)}</ul></>
      )}
      <div className="m-foot">
        {error !== undefined && <Failed error={error} />}
        {bookable && free.length > 0 && <Button kind="main" busy={busy} disabled={!going.length} onClick={book}>{!going.length ? "Choose who is going" : going.length === 1 && going[0]!.who.you ? text : `${text} for ${names(going.map((g) => (g.who.you ? "you" : g.who.name)))}`}</Button>}
        {c.state === "open" && going.length > c.places_left && <p>Only {c.places_left} {c.places_left === 1 ? "place is" : "places are"} left.</p>}
        {bookable && free.length > 0 && costs && <p>{late ? "It is already too late to cancel this class for free." : `Free to cancel until ${until(c.free_until!, zone)}.`} {local(costs)}</p>}
        {!(bookable && free.length) && rows.some((r) => r.asked) ? <p>You do not need to ask again.</p> : !bookable && own.length === 0 && <p>{closed(c, zone)}</p>}
      </div>
    </Sheet>
  );
}

/** How many places there are, in the few words of a list. */
export const places = (c: Class, zone: string) => ({
  open: c.places_left < 4 ? `Only ${c.places_left} left` : `${c.places_left} left`, waitlist: "Full", full: "Full", closed: "Closed", started: "Started", cancelled: "Cancelled",
  not_yet: c.opens_at ? `Opens ${said(shortDay(dayAt(c.opens_at, zone), zone), hour(c.opens_at, zone))}` : "Not open yet",
})[c.state] ?? "";

const closed = (c: Class, zone: string) => ({
  full: "This class and its waitlist are full. Please choose another one.", cancelled: "The club cancelled this class. Please choose another one.", started: "This class has started. Please choose another one.",
  not_yet: c.opens_at ? `You can book from ${said(shortDay(dayAt(c.opens_at, zone), zone), hour(c.opens_at, zone))}.` : "This class can't be booked yet.",
})[c.state] ?? "This class can't be booked online. Please see the front desk.";

function Done({ c, zone, came, place, onAgain, onClose }: { c: Class; zone: string; came: Came[]; place: string; onAgain: () => void; onClose: () => void }) {
  const into = came.filter((x) => x.booking?.state === "booked"), line = came.filter((x) => x.booking?.state === "waiting"), open = came.filter((x) => x.asked), not = came.filter((x) => !x.booking && !x.asked);
  const say = (all: Came[], one: string, many: string) => (all.length === 1 ? (all[0]!.who.you ? `You’re ${one}` : `${all[0]!.who.name} is ${one}`) : all.length === 2 && all.some((x) => x.who.you) && !not.length && !open.length ? `You’re both ${many}` : `${names(all.map((x) => (x.who.you ? "You" : x.who.name)))} are ${many}`);
  const day = shortDay(c.date, zone), when = `${["Today", "Tomorrow"].includes(day) ? day.toLowerCase() : day} at ${hour(c.starts_at, zone)}`;
  return (
    <Sheet title={into.length ? say(into, "in", "in") : line.length ? say(line, "in line", "in line") : "Checking"} onClose={onClose}>
      <div className="m-done">
        <i aria-hidden="true"><Drawn name={into.length || line.length ? "tick" : "clock"} size={48} /></i>
        <p className="m-when">{c.name}, {when}</p>
        {(into.length > 0 || line.length > 0) && <p className="quiet">{into.length ? said(c.room, c.coach && `with ${c.coach}`) : "We will message you when a place comes free."}</p>}
        {into.length > 0 && line.map((x) => <p key={x.who.id}><b>{x.who.name}</b> is {inLine(x.booking!) || "in line"}. We will message you when a place comes free.</p>)}
        {open.map((x) => <p key={x.who.id}>{came.length > 1 && <><b>{x.who.you ? "You" : x.who.name}</b>: </>}{x.why}</p>)}
        {not.map((x) => <p key={x.who.id} className="m-news">{x.who.you ? "You" : x.who.name} did not get in. {x.why}</p>)}
      </div>
      <div className="m-foot">
        <Button kind="main" onClick={onClose}>{into.length || line.length ? "Done" : "OK"}</Button>
        {not.length > 0 && <Button onClick={onAgain}>Look again for {names(not.map((x) => (x.who.you ? "you" : x.who.name)))}</Button>}
        {into.length > 0 && <Button onClick={() => keepDate(into[0]!.booking!, place)}>Add to my calendar</Button>}
      </div>
    </Sheet>
  );
}
