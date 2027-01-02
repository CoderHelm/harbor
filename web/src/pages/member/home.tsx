import { useState } from "react";
import { Link } from "react-router";
import { every, money, phone } from "../../format";
import { Failed, LinkButton } from "../../ui";
import { Asked, useLeaving, useRequests } from "./asked";
import { Coming, type Going, Names, names, together } from "./coming";
import { type ClubDay, clock, dayAt, due, hour, longDay, said, shortDay, useBalance, useBookings, useClubDay, useFamily, useLook, useMemberships, useNow, usePapers, useUsual, useVisit, wall, wallNow } from "./data";
import { isolated } from "./isolated";
import { ToSign } from "./papers";
import { Aloud, Drawn, Fact, Mark, Nothing, Part, Rooms, useWide, Waits } from "./parts";
import { everything, PayButton } from "./pay";
import { Due, useReceipts } from "./receipts";
import { moved } from "./week";

/** So many rows of what is ahead. The rest is one press away. */
const AHEAD = 8;

export function Home() {
  const asked = useBookings(), { people, ready } = useFamily(), now = useNow(), wide = useWide(), picture = useLook()?.picture, [whose, setWhose] = useState<string>();
  const all = together((asked.data?.bookings ?? []).filter((b) => Date.parse(b.ends_at) > now), people), loaded = asked.data && ready;
  // A place on the waitlist is not a class to go to yet.
  const next = all.find((g) => g.b.state === "booked" && !g.b.cancelled_by_club), rest = all.filter((g) => g !== next), shown = rest.filter((g) => !whose || g.who.some((w) => w.id === whose));
  const today = next && shortDay(dayAt(next.b.starts_at, next.b.time_zone), next.b.time_zone) === "Today" ? "Later today" : "Today";
  const first = <>{asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : loaded ? <Next next={next} now={now} /> : <div className="m-next" role="status"><span className="hidden">Loading</span><p><strong>{"\u00a0"}</strong></p><div><b>{"\u00a0"}</b>{"\u00a0"}</div></div>}<Asked /></>;
  const coming = !asked.error && (
    <Part title="Coming up">
      {!loaded ? <Waits rows={4} /> : rest.length === 0 ? <Nothing>{next ? "Nothing else is booked." : "What you book stands here."}</Nothing> : (
        <>
          <Names people={people} chosen={whose} onChoose={setWhose} />
          {shown.length ? <Coming all={shown.slice(0, AHEAD)} today={today} /> : <Nothing>Nothing else is booked for {people.find((p) => p.id === whose)?.name}.</Nothing>}
          {shown.length > AHEAD && <Link className="m-word" to="/my/bookings">All {shown.length} bookings</Link>}
        </>
      )}
    </Part>
  );
  // With nothing booked, what somebody usually takes is the quickest way to something.
  const none = loaded && !next, main = none && !rest.length ? <Usually /> : none ? <><Usually />{coming}</> : <>{coming}<Usually /></>;
  return (
    <>
      <h1 className="hidden" tabIndex={-1}>Home</h1>
      {wide ? <div className="m-two"><div><Rooms picture={picture} />{first}{main}</div><aside><Todo /><Club now={now} hours /><Yours /></aside></div> : <><Rooms picture={picture} /><Top now={now} />{first}<Todo />{main}<Club now={now} /></>}
    </>
  );
}

/** How long until it begins, for a class of today. */
function away(b: { starts_at: string }, now: number) {
  const left = Math.ceil((Date.parse(b.starts_at) - now) / 60_000);
  if (left <= 0) return "On now";
  if (left < 60) return `in ${left} ${left === 1 ? "minute" : "minutes"}`;
  const hours = Math.round(left / 60);
  return `in ${hours} ${hours === 1 ? "hour" : "hours"}`;
}

/** What is next, whoever goes, and the code that opens the door to it. */
function Next({ next, now }: { next?: Going; now: number }) {
  const { people } = useFamily(), leaving = useLeaving(), b = next?.b, code = <LinkButton kind={b && "main"} to="/my/code"><Drawn name="code" size={18} />Show door code</LinkButton>;
  if (!b) return <section className="m-next m-none" aria-label="Next"><p><strong>Nothing booked</strong></p><LinkButton kind="main" to="/my/classes">Find a class</LinkButton>{code}</section>;
  // Another day stands before the time, so that nobody takes it for today.
  const day = dayAt(b.starts_at, b.time_zone), today = day === dayAt(now, b.time_zone);
  return (
    <section className="m-next" aria-label="Next">
      <p><strong>{said(!today && shortDay(day, b.time_zone), hour(b.starts_at, b.time_zone))}</strong>{today && <span><Aloud />{away(b, now)}</span>}</p>
      <div><b>{isolated(b.name)}{people.length > 1 && ` for ${names(next.who.map((w) => w.name))}`}</b>{next.of.some(leaving) ? "Checking your cancellation" : moved(b) ?? said(b.room, b.coach)}</div>
      {code}
    </section>
  );
}

/** What only the member can do: papers, then bills. Without anything to do it is not there. */
function Todo() {
  const { people } = useFamily(), papers = usePapers(), balance = useBalance(), owes = due(balance.data), failed = [papers, balance].find((a) => a.error), zone = useVisit().data!.club.time_zone;
  // What it is for, when it is one bill. Several are a sum, and the list of bills says what of.
  const bills = useReceipts().data?.pages[0]?.receipts.filter((r) => r.state === "open") ?? [];
  const only = (b: (typeof owes)[number]) => { const open = bills.filter((r) => r.club_id === b.club_id && r.total.currency === b.currency); return open.length === 1 && open[0]!.total.amount_minor === b.owes_minor ? open[0] : undefined; };
  if (!papers.data?.length && !owes.length && !failed) return null;
  return (
    <Part title="To do" asked={failed}>
      <ul>
        {papers.data?.map((p) => {
          const who = people.find((x) => x.id === p.person_id);
          return <li key={p.id + p.person_id}><ToSign paper={p} whose={who && !who.you ? who.name : undefined} /></li>;
        })}
        {owes.map((b) => <li key={b.club_id + b.currency} className="m-row"><span className="m-what"><b>{isolated(only(b)?.what ?? "Bills")}, {money(b.owes_minor, b.currency)}</b><small><Due on={only(b)?.due_on} zone={zone} />{said(owes.length > 1 && b.club) || (!only(b)?.due_on && "Several together")}</small></span><PayButton bill={everything(b)} word /></li>)}
      </ul>
    </Part>
  );
}

/** 10 PM rather than 10:00 PM, where the clock is read so. */
const short = (time: string) => wall(time).replace(/:00(?=\s?[AP]M)/, "");
/** When the club is open today, in its own words and by its own clock. */
function open(d: ClubDay, zone: string, now: number) {
  if (d.closed) return { main: "Closed today", why: d.why, rest: [] };
  const at = wallNow(now, zone), say = (h: ClubDay["hours"][number]) => (at < h.opens ? `Opens at ${short(h.opens)}` : at < h.closes || h.closes <= h.opens ? `Open until ${short(h.closes)}` : "Closed now");
  // The hours without an area are the club's own. Several a day mean that it closes in between.
  const own = d.hours.filter((h) => !h.area), first = own.find((h) => at < h.closes || h.closes <= h.opens) ?? own.at(-1);
  return { main: first && say(first), why: undefined, rest: d.hours.filter((h) => h.area).map((h) => [h.area!, say(h)] as const) };
}

function Top({ now }: { now: number }) {
  const club = useVisit().data!.club, day = useClubDay(club.id).data;
  return <p className="m-top"><span className="m-club"><Mark logo={useLook()?.logo} /><b>{isolated(club.name)}</b></span><span>{day && open(day, club.time_zone, now).main}</span></p>;
}

function Club({ now, hours }: { now: number; hours?: boolean }) {
  const club = useVisit().data!.club, asked = useClubDay(club.id), day = asked.data, call = day?.phone ?? club.phone, says = day && open(day, club.time_zone, now);
  const place = day?.address && `https://www.google.com/maps/dir/?api=1&destination=${encodeURIComponent(`${club.name}, ${day.address.replace(/\s*\n\s*/g, ", ")}`)}`;
  return (
    <Part title="The club today" asked={asked}>
      <dl className="m-dl">
        {hours && says?.main && <Fact name="Club">{says.main}</Fact>}
        {says?.why && <Fact name="Why">{says.why}</Fact>}
        {says?.rest.map(([area, text]) => <Fact key={area} name={area}>{text}</Fact>)}
        {place && <Fact name="Address"><a href={place} target="_blank" rel="noreferrer">{day!.address!.split("\n")[0]}</a></Fact>}
        {call && <Fact name="Phone"><a href={`tel:${call.replace(/[^+\d]/g, "")}`}>{phone(call)}</a></Fact>}
      </dl>
    </Part>
  );
}

/** The membership in three lines, where there is room for it. */
function Yours() {
  const all = useMemberships(), card = useBalance().data?.find((b) => b.pays_with)?.pays_with, m = all.data?.[0];
  if (all.data && !m) return null;
  return (
    <Part title="Your membership" asked={all}>
      <dl className="m-dl">
        {m && <Fact name={m.plan}>{m.price ? `${money(m.price.amount_minor, m.price.currency)} ${every[m.billing_cadence ?? ""] ?? ""}` : said(m.state)}</Fact>}
        {m?.next_payment && <Fact name="Next payment">{longDay(m.next_payment.on)}</Fact>}
        {m?.pays && card && <Fact name="Card">{card}</Fact>}
      </dl>
    </Part>
  );
}

/** What the member keeps coming to, with the next one of each. Without any the part is not there. */
function Usually() {
  const all = useUsual().data ?? [], requests = useRequests().data;
  if (!all.length) return null;
  return (
    <Part title="You usually take">
      <ul>
        {all.map((u) => {
          const at = clock(u.class.starts_at, u.time_zone), asked = requests?.some((r) => r.class_id === u.class.id);
          return (
            <li key={u.class.id}><Link className="m-row" to={`/my/classes/${u.class.id}?club=${u.club_id}`} state={{ c: u.class, club: { id: u.club_id, name: u.club, time_zone: u.time_zone } }}>
              <span className="m-at">{at.time}{at.half && <small><Aloud> </Aloud>{at.half}</small>}</span><Aloud />
              <span className="m-what"><b>{isolated(u.class.name)}</b><Aloud /><small>{said(shortDay(u.class.date, u.time_zone), u.class.room)}</small></span><Aloud />
              <span className="m-end">{asked ? <small>Checking</small> : <u>{u.class.state === "open" ? "Book" : "Waitlist"}</u>}</span>
            </Link></li>
          );
        })}
      </ul>
    </Part>
  );
}
