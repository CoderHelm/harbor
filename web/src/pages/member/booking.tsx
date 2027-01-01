import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { local } from "../../format";
import { useKept } from "../../kept";
import { Button, Failed, LinkButton } from "../../ui";
import { isAsked, useLeaving } from "./asked";
import { keepDate } from "./calendar";
import { type Booking, call, dayAt, dayWord, hour, inLine, renew, said, say, shortDay, span, useClubs, useFamily } from "./data";
import { Fact, Sheet } from "./parts";
import { moved } from "./week";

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
  const day = shortDay(dayAt(b.starts_at, zone), zone), word = waiting ? "Leave waitlist" : "Cancel booking", free = b.free_until && dayAt(b.free_until, zone);
  // The sum alone goes into the button. Where it is no sum, such as a visit of a pack, the sentence says it.
  const sum = late ? local(b.late_cost!).match(/costs (.*)\.$/)?.[1] : undefined;
  const rule = !late && b.state === "booked" && b.late_cost && free && `Free to cancel until ${hour(b.free_until!, zone)}${free === dayAt(b.starts_at, zone) ? "" : ` on ${dayWord(free, zone)}`}. ${local(b.late_cost)}`;
  return (
    <Sheet title={sure ? `${word}?` : b.name} photo={sure ? undefined : b.name} onClose={onClose}>
      <p className="m-when">{sure ? `${b.name}, ${["Today", "Tomorrow"].includes(day) ? day.toLowerCase() : day}` : day}, {span(b, zone)}</p>
      {b.cancelled_by_club ? <p className="m-news">The club cancelled this class. Nothing is charged for it.</p> : moved(b) && <p className="m-news">{moved(b)}</p>}
      <dl className="m-facts">
        {people.length > 1 && <Fact name="For">{who?.you ? "You" : who?.name}</Fact>}
        {waiting && <Fact name="Place">{inLine(b)}</Fact>}
        {!sure && b.room && <Fact name="Where">{b.room}</Fact>}
        {!sure && b.coach && <Fact name="Coach">{b.coach}</Fact>}
        {!sure && club && <Fact name="Club">{club.name}</Fact>}
      </dl>
      {late && b.can_cancel && <p className="m-costs">It is late to cancel this class. {sum ? `It costs ${sum}.` : local(b.late_cost!)}</p>}
      <div className="m-foot">
        {leave.error && !isAsked(leave.error) && <Failed error={leave.error} />}
        {sure && !leaving ? <><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>{sum ? `Cancel for ${sum}` : word}</Button><Button onClick={onClose}>{waiting ? "Stay on the waitlist" : "Keep booking"}</Button></>
          : b.cancelled_by_club ? <LinkButton kind="main" to="/my/classes" onClick={onClose}>Find another class</LinkButton>
            : <>{!waiting && <Button onClick={() => keepDate(b, said(b.room, club?.name))}>Add to my calendar</Button>}{b.can_cancel && !leaving && <Button onClick={() => setSure(true)}>{word}</Button>}</>}
        {leaving ? <p>The club is checking your cancellation. You do not need to ask again.</p> : !b.cancelled_by_club && (b.can_cancel ? rule && <p>{rule}</p> : <p>To change this booking, please see the front desk.</p>)}
      </div>
    </Sheet>
  );
}
