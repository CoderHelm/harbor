import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { Schemas } from "../../api";
import { length } from "../../format";
import { useKept } from "../../kept";
import { Button, Dialog, Failed, toast } from "../../ui";
import { call, type Club, dayAt, dayWord, hour, next, renew, said, useChildren, useMe, useNames, useVisit, weekday } from "./data";
import { Fact, Nothing, Part, Row, Waits } from "./parts";
import "./spaces.css";

type Free = Schemas["FreeDay"];
type Space = Schemas["FreeSpace"];
type Time = Schemas["FreeTime"];
export type SpaceBooking = Schemas["SpaceBooking"];

/** What the member and the children have booked, soonest first. One that the club cancelled stays until its time is over. */
export const useSpaceBookings = () => useQuery({ queryKey: ["my", "space-bookings"], queryFn: () => call<SpaceBooking[]>("/space-bookings") });

/** A time the club wrote by its own clock. */
const at = (local: string) => hour(`${local}:00Z`, "UTC");
const plus = (local: string, minutes: number) => new Date(Date.parse(`${local}:00Z`) + minutes * 60_000).toISOString().slice(0, 16);

/** The courts and fields a club lets its members book, and when they are free. */
export function Spaces({ club: its }: { /** Leave out for the club of the member. */ club?: Club }) {
  const visit = useVisit().data, club = its ?? visit?.club, zone = club?.time_zone ?? "UTC", today = dayAt(new Date(), zone);
  const me = useMe().data, children = useChildren().data ?? [], bookings = useSpaceBookings().data ?? [], names = useNames();
  const people = [...(me ? [{ id: me.id, name: me.preferred_name || me.first_name }] : []), ...children.filter((c) => c.rights.includes("book_for")).map((c) => ({ id: c.id, name: c.first_name }))];
  const [chosen, setDay] = useState<string>(), [picked, setWho] = useState<string>(), [open, setOpen] = useState<{ space: Space; time: Time }>(), [own, setOwn] = useState<SpaceBooking>();
  const day = chosen && chosen > today ? chosen : today, who = people.find((p) => p.id === picked) ?? people[0];
  const q = useQuery({
    queryKey: ["my", "spaces", club?.id, day, who?.id], enabled: Boolean(club && who), refetchInterval: 60_000,
    queryFn: () => call<Free>(`/spaces?club_id=${club!.id}&day=${day}&person_id=${who!.id}`), placeholderData: (before) => (before?.club_id === club?.id && before?.day === day ? before : undefined),
  });
  const [last, setLast] = useState<string>();
  if (q.data?.last_day && q.data.last_day !== last) setLast(q.data.last_day);
  const days = Array.from({ length: 60 }, (_, n) => next(today, n)).filter((d) => d <= (last ?? next(today, 6)));
  const mine = new Set(bookings.filter((b) => b.club_id === club?.id && b.state === "booked").map((b) => b.starts_local.slice(0, 10)));
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Courts and fields</h1><span className="quiet">{club?.name}</span></header>
      {bookings.length > 0 && <Part title="Your bookings"><ul>{bookings.map((b) => <Row key={b.id} title={b.space} text={said(dayWord(b.starts_local.slice(0, 10), b.time_zone), at(b.starts_local), people.length > 1 && names.get(b.person_id), b.state === "cancelled_by_club" && "Cancelled by the club")} onOpen={() => setOwn(b)} />)}</ul></Part>}
      <div className="m-week" role="group" aria-label="Day">
        {days.map((d) => <button key={d} type="button" aria-pressed={d === day} onClick={() => setDay(d)} className={mine.has(d) ? "has" : undefined}><span>{weekday(d)}</span><b>{Number(d.slice(8))}</b>{mine.has(d) && <span className="hidden">, you have a booking</span>}</button>)}
      </div>
      {people.length > 1 && <div className="m-groups" role="group" aria-label="Who it is for">{people.map((p) => <button key={p.id} type="button" aria-pressed={p.id === who?.id} onClick={() => setWho(p.id)}>{p.name}</button>)}</div>}
      <h2 className="m-date">{dayWord(day, zone)}</h2>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Waits rows={4} tall />
        : !q.data.spaces.length ? <Nothing>There is nothing to book here.</Nothing>
          : <>{q.data.note && <p className="m-stopped">{q.data.note}</p>}{q.data.spaces.map((s) => (
            <section key={s.id} className="m-space" aria-label={s.name}>
              <header><h3>{s.name}</h3><small className="quiet">{s.kind}</small></header>
              {s.opens_on ? <p className="quiet">This day can be booked from {dayWord(s.opens_on, zone)}.</p> : !s.times.length ? <p className="quiet">Nothing free on this day.</p>
                : <div className="m-times">{s.times.map((t) => <button key={t.starts_local} type="button" disabled={Boolean(q.data!.note)} onClick={() => setOpen({ space: s, time: t })}>{at(t.starts_local)}</button>)}</div>}
            </section>
          ))}</>}
      {own && <SpaceBookingSheet booking={own} onClose={() => setOwn(undefined)} />}
      {open && club && who && <BookSheet key={open.space.id + open.time.starts_local} {...open} club={club} who={who} names={people.length > 1} onClose={() => setOpen(undefined)} />}
    </>
  );
}

function BookSheet({ space, time, club, who, names, onClose }: { space: Space; time: Time; club: Club; who: { id: string; name: string }; names: boolean; onClose: () => void }) {
  const client = useQueryClient(), [long, setLong] = useState(time.lengths[0]!), day = time.starts_local.slice(0, 10), until = time.cancel_until_local;
  const book = useKept((_: void, key) => call<SpaceBooking>("/space-bookings", { space_id: space.id, starts_local: time.starts_local, minutes: long, person_id: who.id }, key), (b) => {
    void renew(client);
    toast(`${b.space} is booked.`);
    onClose();
  }, () => void renew(client));
  return (
    <Dialog title={space.name} onClose={onClose}>
      <dl>
        <Fact name="Time">{dayWord(day, club.time_zone)}, {at(time.starts_local)} to {at(plus(time.starts_local, long))}</Fact>
        <Fact name="Club">{club.name}</Fact>
        {names && <Fact name="For">{who.name}</Fact>}
        {until && <Fact name="You can cancel until">{dayWord(until.slice(0, 10), club.time_zone)}, {at(until)}</Fact>}
      </dl>
      {!until && <p className="m-about">It is too late to cancel this one in your account. If you book it and cannot come, please call the club.</p>}
      {time.lengths.length > 1 && <fieldset className="m-who"><legend>How long</legend>{time.lengths.map((x) => <label key={x}><input type="radio" name="long" checked={x === long} onChange={() => setLong(x)} />{length(x)}</label>)}</fieldset>}
      {book.error && <Failed error={book.error} />}
      <div className="m-foot"><Button kind="main" busy={book.isPending} onClick={() => book.mutate()}>{names ? `Book for ${who.name}` : "Book"}</Button></div>
    </Dialog>
  );
}

/** One booking of a court or a field, and giving it up. */
export function SpaceBookingSheet({ booking: b, cancel, onClose }: { booking: SpaceBooking; cancel?: boolean; onClose: () => void }) {
  const client = useQueryClient(), names = useNames(), [sure, setSure] = useState(Boolean(cancel)), off = b.state === "cancelled_by_club";
  const leave = useKept((_: void, key) => call<SpaceBooking>(`/space-bookings/${b.id}`, undefined, key, "DELETE"), () => {
    void renew(client);
    toast("Booking cancelled.");
    onClose();
  }, () => void renew(client));
  return (
    <Dialog title={sure ? "Cancel booking?" : b.space} onClose={onClose}>
      <dl>
        {sure && <Fact name="Place">{b.space}</Fact>}
        <Fact name="Time">{dayWord(b.starts_local.slice(0, 10), b.time_zone)}, {at(b.starts_local)} to {at(plus(b.starts_local, b.minutes))}</Fact>
        {names.size > 1 && <Fact name="For">{names.get(b.person_id)}</Fact>}
        {off ? <Fact name="Cancelled by the club">{said(b.reason) || "Yes"}</Fact> : b.can_cancel && <Fact name={sure ? "Cost" : "You can cancel until"}>{sure ? "Nothing" : `${dayWord(b.cancel_until_local.slice(0, 10), b.time_zone)}, ${at(b.cancel_until_local)}`}</Fact>}
      </dl>
      {leave.error && <Failed error={leave.error} />}
      {!off && <div className="m-foot">
        {sure ? <><Button onClick={onClose}>Keep booking</Button><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>Cancel booking</Button></>
          : b.can_cancel ? <Button onClick={() => setSure(true)}>Cancel booking</Button> : <p className="quiet">To change this booking, please see the front desk.</p>}
      </div>}
    </Dialog>
  );
}
