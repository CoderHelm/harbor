import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useKept } from "../../kept";
import { Button, Failed, LinkButton } from "../../ui";
import { isAsked, useLeaving } from "./asked";
import { keepDate } from "./calendar";
import { type Booking, call, dayAt, inLine, local, renew, said, say, shortDay, span, until, useClubs, useFamily } from "./data";
import { isolated } from "./isolated";
import { Fact, Sheet } from "./parts";
import { moved } from "./week";

/** Until when a place can be given up for free, and what it costs after that. Nothing once it is too late, or where it never costs anything. */
export function untilThen(b: Booking, zone: string) {
  if (b.state !== "booked" || !b.free_until || Date.parse(b.free_until) <= Date.now()) return undefined;
  // "Cancelling late costs" says by itself when it holds. The other sentence is about now, and here it is not late yet.
  const cost = b.late_cost && (b.late_cost.startsWith("Cancelling late") ? local(b.late_cost) : `After that, ${b.late_cost.charAt(0).toLowerCase()}${b.late_cost.slice(1)}`);
  return `Free to cancel until ${until(b.free_until, zone)}.${cost ? ` ${cost}` : ""}`;
}

/** One booking, and giving it up. What that costs is said before, and stands above the button that does it. */
export function BookingSheet({ booking: b, cancel, onClose }: { booking: Booking; cancel?: boolean; onClose: () => void }) {
  const client = useQueryClient(), leaving = useLeaving()(b), { people } = useFamily(), who = people.find((p) => p.id === b.person_id), club = useClubs().data?.find((c) => c.id === b.club_id);
  const [sure, setSure] = useState(Boolean(cancel)), zone = b.time_zone, waiting = b.state === "waiting";
  const late = b.state === "booked" && b.free_until !== null && Date.parse(b.free_until ?? "") <= Date.now() && Boolean(b.late_cost);
  const leave = useKept((_: void, key) => call<Booking>(`/bookings/${b.id}`, undefined, key, "DELETE"), () => {
    void renew(client);
    say(waiting ? "You left the waitlist." : "Booking cancelled.");
    onClose();
  }, (e) => { void renew(client); if (isAsked(e)) { say(e.message); onClose(); } });
  const day = shortDay(dayAt(b.starts_at, zone), zone), word = waiting ? "Leave waitlist" : "Cancel booking";
  // The sum alone goes into the button. Where it is no sum, such as a visit of a pack, the sentence says it.
  const sum = late ? local(b.late_cost!).match(/costs (.*)\.$/)?.[1] : undefined;
  const rule = !late && untilThen(b, zone);
  return (
    <Sheet title={sure ? `${word}?` : b.name} onClose={onClose}>
      <p className="m-lead">{sure && <>{isolated(b.name)}<br /></>}{day}, {span(b, zone)}</p>
      {b.cancelled_by_club ? <p className="m-red">The club cancelled this class. Nothing is charged for it.</p> : moved(b) && <p>{moved(b)}</p>}
      <dl className="m-dl">
        {people.length > 1 && <Fact name="For">{who?.name}</Fact>}
        {waiting && <Fact name="Place"><span className="m-amber">{inLine(b)}</span></Fact>}
        {!sure && b.room && <Fact name="Where">{b.room}</Fact>}
        {!sure && b.coach && <Fact name="Coach">{b.coach}</Fact>}
        {!sure && club && <Fact name="Club">{club.name}</Fact>}
        {sure && !waiting && <Fact name="Cost">{late ? sum ?? "See below" : "Nothing"}</Fact>}
      </dl>
      <div className="m-foot">
        {leave.error && !isAsked(leave.error) && <Failed error={leave.error} />}
        {sure && !leaving ? <><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>{sum ? `Cancel for ${sum}` : word}</Button>{late && <p>It is too late to cancel for free. {!sum && local(b.late_cost!)}</p>}<button type="button" className="m-word" onClick={onClose}>{waiting ? "Stay on the waitlist" : "Keep booking"}</button></>
          : b.cancelled_by_club ? <LinkButton kind="main" to="/my/classes" onClick={onClose}>Find another class</LinkButton>
            : <>{b.can_cancel && !leaving && <Button onClick={() => setSure(true)}>{word}</Button>}{leaving ? <p>The club is checking your cancellation. You do not need to ask again.</p> : b.can_cancel ? (rule || late) && <p>{rule || `It is too late to cancel for free. ${local(b.late_cost!)}`}</p> : <p>To change this booking, please see the front desk.</p>}{!waiting && <button type="button" className="m-word" onClick={() => keepDate(b, said(b.room, club?.name))}>Add to calendar</button>}</>}
      </div>
    </Sheet>
  );
}
