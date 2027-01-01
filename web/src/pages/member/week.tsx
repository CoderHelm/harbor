import type { CSSProperties } from "react";
import { useLeaving } from "./asked";
import { type Booking, clock, dayAt, dayWord, hour, inLine, next, type Relative, said, shortDay, useFamily, useVisit, weekday } from "./data";
import { Aloud } from "./parts";

const DAYS = 7;

/** The next seven days as the lanes of a pool: one for each person, in their own color, with a rope between them. */
export function Lanes({ bookings, onOpen }: { bookings?: Booking[]; onOpen: (b: Booking) => void }) {
  const { people, ready } = useFamily(), zone = useVisit().data?.club.time_zone;
  // No day stands here before the clock of the club is known.
  if (!zone || !ready || !bookings) return <div className="m-lanes m-wait" role="status"><span className="hidden">Loading</span></div>;
  const today = dayAt(new Date(), zone), days = Array.from({ length: DAYS }, (_, n) => next(today, n));
  return (
    <div className="m-lanes">
      <div className="m-days-of" aria-hidden="true">{days.map((d) => <span key={d} className={d === today ? "m-now" : undefined}>{weekday(d)} <b>{Number(d.slice(8))}</b></span>)}</div>
      {people.map((p) => <Lane key={p.id} who={p} alone={people.length === 1} days={days} own={bookings.filter((b) => b.person_id === p.id)} onOpen={onOpen} />)}
    </div>
  );
}

function Lane({ who, alone, days, own, onOpen }: { who: Relative; alone: boolean; days: string[]; own: Booking[]; onOpen: (b: Booking) => void }) {
  const leaving = useLeaving(), shown = own.filter((b) => days.includes(dayAt(b.starts_at, b.time_zone)));
  return (
    <section className={`m-lane ${who.color}`} aria-label={who.name}>
      <h3 aria-hidden="true">{alone ? "" : who.you ? `${who.name}, you` : who.name}</h3>
      {shown.length === 0 && <p>Nothing booked</p>}
      <ul>
        {shown.map((b) => {
          const day = dayAt(b.starts_at, b.time_zone), at = clock(b.starts_at, b.time_zone);
          return (
            <li key={b.id} style={{ "--day": days.indexOf(day) + 1 } as CSSProperties}>
              <button type="button" className={b.cancelled_by_club ? "m-chip m-off" : b.state === "waiting" ? "m-chip m-in-line" : "m-chip"} onClick={() => onOpen(b)}>
                <Aloud>{who.name}, {shortDay(day, b.time_zone)}, </Aloud><span>{at.time}{at.half && <small><Aloud> </Aloud>{at.half}</small>}</span><Aloud /><em>{b.name}</em>
                {(b.cancelled_by_club || b.state === "waiting") && <Aloud>, {b.cancelled_by_club ? "cancelled by the club" : inLine(b)}</Aloud>}{leaving(b) && <Aloud>, checking your cancellation</Aloud>}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** What is ahead, day by day, in the color of whoever goes. */
export function Agenda({ bookings, named, onOpen }: { bookings: Booking[]; /** Whose each one is stands beside it. */ named?: boolean; onOpen: (b: Booking) => void }) {
  const days = new Map<string, Booking[]>();
  for (const b of bookings) {
    const day = dayAt(b.starts_at, b.time_zone);
    days.set(day, [...(days.get(day) ?? []), b]);
  }
  return <div className="m-agenda">{[...days].map(([day, all]) => <section key={day}><h3>{dayWord(day, all[0]!.time_zone)}</h3><ul>{all.map((b) => <One key={b.id} b={b} named={named} onOpen={() => onOpen(b)} />)}</ul></section>)}</div>;
}

function One({ b, named, onOpen }: { b: Booking; named?: boolean; onOpen: () => void }) {
  const { people } = useFamily(), who = people.find((p) => p.id === b.person_id), at = clock(b.starts_at, b.time_zone), line = inLine(b), leaving = useLeaving()(b), was = moved(b);
  return (
    <li>
      <button type="button" className={`m-booked ${who?.color ?? "m-p0"}${b.cancelled_by_club ? " m-off" : b.state === "waiting" ? " m-in-line" : ""}`} onClick={onOpen}>
        <span className="m-at">{at.time}{at.half && <small><Aloud> </Aloud>{at.half}</small>}</span><Aloud />
        <span className="m-what"><b>{b.name}</b><Aloud />{b.cancelled_by_club ? <small className="m-news">Cancelled by the club</small> : <>{leaving ? <small className="m-news">Checking your cancellation<Aloud /></small> : was && <small className="m-news">{was}<Aloud /></small>}<small>{line ? `${line}, we will tell you` : said(b.room, b.coach)}</small></>}</span>
        {named && people.length > 1 && <span className="m-whose"><Aloud>, for </Aloud>{who?.you ? "You" : who?.name}</span>}
      </button>
    </li>
  );
}

/** The time it was before the club moved it. */
export function moved(b: Booking) {
  if (!b.moved_from) return undefined;
  const was = dayAt(b.moved_from, b.time_zone);
  return `New time, it was ${said(was !== dayAt(b.starts_at, b.time_zone) && dayWord(was, b.time_zone), hour(b.moved_from, b.time_zone))}`;
}
