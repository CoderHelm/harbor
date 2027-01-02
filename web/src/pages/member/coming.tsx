import { useState } from "react";
import { useNavigate } from "react-router";
import { useLeaving } from "./asked";
import { BookingSheet } from "./booking";
import { type Booking, clock, dayAt, dayWord, inLine, type Relative, said, useBookings, useFamily } from "./data";
import { isolated } from "./isolated";
import { Aloud } from "./parts";
import { moved } from "./week";

/** Kai, Kai and Lena, or Kai, Lena and Milo. */
export const names = (all: string[]) => (all.length < 2 ? all.map(isolated).join("") : `${all.slice(0, -1).map(isolated).join(", ")} and ${isolated(all.at(-1)!)}`);
/** The same in a row: up to three names, since whose it is comes first for a parent. */
export const few = (all: string[]) => (all.length < 4 ? all.map(isolated).join(", ") : `${all.slice(0, 2).map(isolated).join(", ")} and ${all.length - 2} more`);

/** Everybody of the family in one class stands in one row. */
export type Going = { b: Booking; of: Booking[]; who: Relative[] };
export function together(bookings: Booking[], people: Relative[]): Going[] {
  const all = new Map<string, Booking[]>();
  for (const b of bookings) {
    // Places in line differ, so each of them is its own.
    const key = b.class_id && b.state === "booked" ? `${b.class_id} ${b.cancelled_by_club} ${b.moved_from}` : b.id;
    all.set(key, [...(all.get(key) ?? []), b]);
  }
  return [...all.values()].map((of) => ({ b: of[0]!, of, who: people.filter((p) => of.some((b) => b.person_id === p.id)) }));
}

/** One line of words to choose whose things are shown. Nobody without a family sees it. */
export function Names({ people, chosen, onChoose }: { people: Relative[]; chosen?: string; onChoose: (id?: string) => void }) {
  if (people.length < 2) return null;
  return <div className="m-names" role="group" aria-label="For whom">{[undefined, ...people].map((p) => <button key={p?.id ?? ""} type="button" aria-pressed={p?.id === chosen} onClick={() => onChoose(p?.id)}>{p?.name ?? "Everyone"}</button>)}</div>;
}

/** What is ahead, by day. `today` is the word for what is still to come today. */
export function Coming({ all, today = "Today", alone, top }: { all: Going[]; today?: string; /** Whose they are is said above already. */ alone?: boolean; /** The days are the parts of the page. */ top?: boolean }) {
  const { people } = useFamily(), leaving = useLeaving(), go = useNavigate(), list = useBookings().data?.bookings, [open, setOpen] = useState<Booking>();
  const days = new Map<string, Going[]>(), Head = top ? "h2" : "h3";
  for (const g of all) {
    const day = dayAt(g.b.starts_at, g.b.time_zone);
    days.set(day, [...(days.get(day) ?? []), g]);
  }
  const text = ({ b, of }: Going) => {
    if (b.cancelled_by_club) return <small className="m-red">Cancelled by the club</small>;
    if (of.some(leaving)) return <small>Checking your cancellation</small>;
    const line = inLine(b);
    return line ? <small className="m-amber">{line}</small> : moved(b) ? <small>{moved(b)}</small> : <small>{said(b.room, b.coach)}</small>;
  };
  return (
    <>
      {[...days].map(([day, its]) => {
        const word = dayWord(day, its[0]!.b.time_zone);
        return (
          <section key={day}>
            <Head className="m-day">{word === "Today" ? today : word}</Head>
            <ul>{its.map((g) => {
              const at = clock(g.b.starts_at, g.b.time_zone);
              return (
                <li key={g.b.id}><button type="button" className="m-row" onClick={() => (g.of.length > 1 ? go(`/my/classes/${g.b.class_id}?club=${g.b.club_id}`) : setOpen(g.b))}>
                  <span className="m-at">{at.time}{at.half && <small><Aloud> </Aloud>{at.half}</small>}</span><Aloud />
                  <span className="m-what"><b>{isolated(g.b.name)}</b><Aloud />{text(g)}</span>
                  {people.length > 1 && !alone && <span className="m-who"><Aloud>, for </Aloud>{few(g.who.map((w) => w.name))}</span>}
                </button></li>
              );
            })}</ul>
          </section>
        );
      })}
      {open && <BookingSheet booking={list?.find((b) => b.id === open.id) ?? open} onClose={() => setOpen(undefined)} />}
    </>
  );
}
