import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useLocation } from "react-router";
import { Failure } from "../../api";
import { useKeptEach } from "../../kept";
import { Button, Failed } from "../../ui";
import { isAsked, useRequests } from "./asked";
import { BookingSheet, untilThen } from "./booking";
import { keepDate } from "./calendar";
import { CoachOf } from "./coach";
import { names } from "./coming";
import { ageOn, type Booking, call, type Class, type Club, dayAt, dayWord, hour, inLine, local, longDay, minutes, renew, said, shortDay, span, until, useBookings, useCover } from "./data";
import { SignFirst, ticked } from "./papers";
import { Drawn, Fact } from "./parts";
import { type Person, usePeople } from "./who";

/** What came of it for each, since a place is asked for one person at a time. */
type Came = { who: Person; booking?: Booking; why?: string; /** The club was asked and has not answered yet. */ asked?: boolean };

/** A class, and who is going. Only children the member may book for are offered. What it costs and until when it can be given up stands right under the button, and what came of it on the same page. */
export function ClassPage({ c, club, first }: { c: Class; club: Pick<Club, "name" | "time_zone">; /** Who it was looked for. */ first?: string }) {
  const client = useQueryClient(), at = useLocation(), here = at.pathname + at.search, each = useKeptEach(), requests = useRequests().data, people = usePeople("book_for"), zone = club.time_zone;
  const own = useBookings().data?.bookings.filter((b) => b.class_id === c.id && !b.cancelled_by_club) ?? [];
  const bookable = ["open", "waitlist"].includes(c.state), wait = c.state === "waitlist", cover = useCover(c.id, bookable);
  const [picked, setPicked] = useState<string[] | undefined>(() => ticked(here)), [change, setChange] = useState<Booking>(), [told, setCame] = useState<Came[]>();
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();

  // A place that was given up again on this page is not said to be there any more.
  const still = told?.filter((x) => !x.booking || own.some((b) => b.id === x.booking!.id)), came = still?.length ? still : undefined;
  const ages = c.min_age && c.max_age ? `${c.min_age} to ${c.max_age}` : c.min_age ? `${c.min_age} and older` : c.max_age ? `up to ${c.max_age}` : undefined;
  const fits = (born?: string | null) => { const age = ageOn(c.date, born); return age === undefined || ((c.min_age ?? 0) <= age && age <= (c.max_age ?? 200)); };
  const rows = people.map((who) => {
    const has = own.find((b) => b.person_id === who.id), asked = requests?.some((r) => r.class_id === c.id && r.person_id === who.id), its = cover.data?.find((x) => x.person_id === who.id);
    return { who, has, asked, its, not: came?.find((x) => x.who.id === who.id && !x.booking && !x.asked)?.why, why: asked ? "Checking" : has ? "Booked" : !fits(who.born) ? `For ages ${ages}` : its && !its.covered ? (its.why ?? "Please see the front desk.") : undefined };
  });
  const free = rows.filter((r) => !r.why), stays = rows.filter((r) => r.has || r.asked), cannot = rows.filter((r) => r.why && !r.has && !r.asked), alone = people.length === 1;
  // Whoever it was looked for, or the member, or the first child who can go. Nobody chosen is a choice as well.
  const going = picked ? free.filter((r) => picked.includes(r.who.id)) : came ? [] : [free.find((r) => r.who.id === first) ?? (stays.length ? undefined : free[0])].filter((r) => r !== undefined);
  // Whoever is ticked signs first. Of somebody who is not, the line says so and the button stays as it is.
  const signs = going.find((r) => r.its?.sign_first.length), papers = signs?.its?.sign_first ?? [], known = Boolean(signs) && error instanceof Failure && error.kind === "sign_first";
  const late = Boolean(c.free_until) && Date.parse(c.free_until!) <= Date.now();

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
    await renew(client);
    setBusy(false);
    setPicked(undefined);
    if (all.length > 1 || all.some((x) => x.booking || x.asked)) setCame(all); else setError(last);
  };

  const word = dayWord(c.date, zone), when = word.includes(",") ? word : `${word}, ${longDay(c.date)}`, text = wait ? "Join the waitlist" : "Book";
  const into = came?.filter((x) => x.booking?.state === "booked") ?? [], line = came?.filter((x) => x.booking?.state === "waiting") ?? [], open = came?.filter((x) => x.asked) ?? [];
  const say = (all: Came[], a: string) => all.length > 0 && `${a}${alone ? "" : ` for ${names(all.map((x) => x.who.name))}`}.`;
  const block = alone && rows[0]?.why && !rows[0].has && !rows[0].asked ? rows[0].why : undefined, mine = own.find((b) => b.state === "booked");
  // What giving the place up costs goes by what each pays with. The same for all is said once, and otherwise it is a line for each.
  const gratis = c.free_until && !late ? `free to cancel until ${until(c.free_until, zone)}.` : undefined, upper = (x?: string) => x && x.charAt(0).toUpperCase() + x.slice(1);
  const pays = going.map(({ who, its }) => ({ who: who.name, cost: [its?.late_cost, its?.missed_cost].filter(Boolean).map((x) => local(x!)).join(" ") }));
  const kinds = [...new Set(pays.map((x) => x.cost))].map((cost) => ({ cost, who: names(pays.filter((x) => x.cost === cost).map((x) => x.who)) }));
  const rules = kinds.length < 2 ? [[late && kinds[0]?.cost ? "It is already too late to cancel for free." : upper(gratis), kinds[0]?.cost].filter(Boolean).join(" ")]
    : kinds.map(({ who, cost }) => { const what = cost ? cost.charAt(0).toLowerCase() + cost.slice(1) : gratis; return what && `${who}: ${what}`; });
  return (
    <div className="m-class">
      <h1 tabIndex={-1}>{c.name}</h1>
      <p className="m-lead">{when}<br />{span(c, zone)}</p>
      <div role="status">{came && <p className="m-came">{(into.length > 0 || line.length > 0) && <Drawn name="tick" size={18} />}<span>{[say(into, "Booked"), say(line, "On the waitlist"), say(open, "Being checked by the club")].filter(Boolean).join(" ") || "Nobody got a place."}{line.length > 0 && " We will message you when a place comes free."}</span></p>}</div>
      <dl className="m-dl">
        {c.room && <Fact name="Where">{c.room}</Fact>}
        {c.coach && <Fact name="Coach">{c.coach}</Fact>}
        <Fact name="Places">{c.state === "open" ? <span className={c.places_left < 4 ? "m-red" : undefined}>{c.places_left} left of {c.places}</span> : places(c, zone)}</Fact>
        {alone && !rows[0]?.why && rows[0]?.its?.by && <Fact name={rows[0].its.by === "Nothing to pay" ? "Price" : "Paid with"}>{rows[0].its.by}</Fact>}
        {!c.coach && <Fact name="Length">{minutes(c)} minutes</Fact>}
      </dl>
      {stays.length > 0 && <><h2>{alone ? "Your booking" : "Going"}</h2><ul>{stays.map((r) => {
        const line = r.has && inLine(r.has);
        return <li key={r.who.id} className="m-person"><span><b>{r.who.name}</b><small className={line ? "m-amber" : undefined}>{r.asked ? "Checking" : line || "Booked"}</small></span>{r.has && !r.asked && <button type="button" className="m-word" aria-label={`Change the booking of ${r.who.name}`} onClick={() => setChange(r.has)}>Change</button>}</li>;
      })}</ul></>}
      {bookable && !alone && free.length > 0 && <><h2>{stays.length ? "Who else?" : "Who is going?"}</h2><ul>{free.map((r) => (
        <li key={r.who.id}><label className="m-person"><span><b>{r.who.name}</b><small>{r.its?.sign_first.length ? "Needs a signature" : r.not ?? (cover.isPending ? "\u00a0" : r.its?.by)}</small></span><input type="checkbox" checked={going.includes(r)} onChange={(e) => { setError(undefined); setPicked([...going.map((g) => g.who.id).filter((id) => id !== r.who.id), ...(e.target.checked ? [r.who.id] : [])]); }} /><i className="m-box" aria-hidden="true"><Drawn name="tick" size={16} /></i></label></li>
      ))}</ul></>}
      {bookable && !alone && cannot.length > 0 && <><h3>Can’t go</h3><ul className="m-cannot">{cannot.map((r) => <li key={r.who.id}><b>{r.who.name}</b><span>{r.not ?? r.why}</span></li>)}</ul></>}
      {c.description && <p className="m-note">{c.description}</p>}
      <CoachOf of={c} />
      <div className="m-foot">
        {error !== undefined && !known && <Failed error={error} />}
        {signs && bookable ? <><SignFirst ask={{ class_id: c.id, person_id: signs.who.id }} back={{ to: here, name: c.name, going: going.map((r) => r.who.id) }}>{papers.length > 1 ? `Sign ${papers.length} papers` : `Sign: ${papers[0]}`}</SignFirst><p>You need to sign {papers.length > 1 ? "these" : "this"}{signs.who.you ? "" : ` for ${signs.who.name}`} before you book.</p></>
          : ((!came && !stays.length) || going.length > 0) && bookable && free.length > 0 ? (
          <>
            <Button kind="main" busy={busy} disabled={!going.length} onClick={book}>{!going.length ? "Choose who is going" : alone ? text : `${text} for ${names(going.map((g) => g.who.name))}`}</Button>
            {c.state === "open" && going.length > c.places_left && <p className="m-red">Only {c.places_left} {c.places_left === 1 ? "place is" : "places are"} left.</p>}
            {rules.map((x) => x && <p key={x}>{x}</p>)}
          </>
        ) : mine ? <><Button onClick={() => keepDate(mine, said(c.room, club.name))}>Add to calendar</Button>{untilThen(mine, zone) && <p>{untilThen(mine, zone)}</p>}</>
          : block ? <p>{block}</p>
          : rows.some((r) => r.asked) ? <p>The club is checking your booking. You do not need to ask again.</p>
          : !own.length && <p>{bookable ? "Nobody of your family can go to this class." : closed(c, zone)}</p>}
      </div>
      {change && <BookingSheet booking={own.find((b) => b.id === change.id) ?? change} onClose={() => setChange(undefined)} />}
    </div>
  );
}

/** How many places there are, in the few words of a list. */
export const places = (c: Class, zone: string) => ({
  open: c.places_left === 1 ? "1 place" : `${c.places_left} places`, waitlist: "Full", full: "Full", closed: "Closed", started: "Started", cancelled: "Cancelled",
  not_yet: c.opens_at ? `Opens ${said(shortDay(dayAt(c.opens_at, zone), zone), hour(c.opens_at, zone))}` : "Not open yet",
})[c.state] ?? "";

const closed = (c: Class, zone: string) => ({
  full: "This class and its waitlist are full. Please choose another one.", cancelled: "The club cancelled this class. Please choose another one.", started: "This class has started. Please choose another one.",
  not_yet: c.opens_at ? `You can book from ${said(shortDay(dayAt(c.opens_at, zone), zone), hour(c.opens_at, zone))}.` : "This class can't be booked yet.",
})[c.state] ?? "This class can't be booked online. Please see the front desk.";
