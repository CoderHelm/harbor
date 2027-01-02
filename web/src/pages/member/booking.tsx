import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { local } from "../../format";
import { useKept } from "../../kept";
import { Button, Dialog, Failed, LinkButton } from "../../ui";
import { type Booking, call, changed, dayAt, dayWord, hour, renew, say, useNames } from "./data";
import { Fact } from "./parts";

/** One booking, and giving it up. What that costs is said before, and stands in the button that does it. */
export function BookingSheet({ booking: b, cancel, onClose }: { booking: Booking; cancel?: boolean; onClose: () => void }) {
  const client = useQueryClient(), names = useNames();
  const [sure, setSure] = useState(Boolean(cancel));
  const late = b.state === "booked" && b.free_until !== null && Date.parse(b.free_until ?? "") <= Date.now() && Boolean(b.late_cost);
  const leave = useKept((_: void, key) => call<Booking>(`/bookings/${b.id}`, undefined, key, "DELETE"), () => {
    void renew(client);
    say(b.state === "waiting" ? "You left the waitlist." : "Booking cancelled.");
    onClose();
  }, () => void renew(client));
  const news = changed(b);
  const day = dayAt(b.starts_at, b.time_zone);
  const word = b.state === "waiting" ? "Leave waitlist" : "Cancel booking";
  return (
    <Dialog title={sure ? `${word}?` : b.name} onClose={onClose}>
      {news && <p className="m-news">{news}</p>}
      <dl>
        {sure && <Fact name="Class">{b.name}</Fact>}
        <Fact name="Time">{dayWord(day, b.time_zone)}, {hour(b.starts_at, b.time_zone)} to {hour(b.ends_at, b.time_zone)}</Fact>
        {!sure && b.room && <Fact name="Room">{b.room}</Fact>}
        {!sure && b.coach && <Fact name="Coach">{b.coach}</Fact>}
        {names.size > 1 && <Fact name="For">{names.get(b.person_id)}</Fact>}
        {b.state === "booked" && b.late_cost && !late && b.free_until && <Fact name="Free to cancel until">{dayWord(dayAt(b.free_until, b.time_zone), b.time_zone)}, {hour(b.free_until, b.time_zone)}</Fact>}
      </dl>
      {late && <p className="m-about">It is late to cancel this class. {local(b.late_cost!)}</p>}
      {leave.error && <Failed error={leave.error} />}
      <div className="m-foot">
        {sure ? <><Button onClick={onClose}>{b.state === "waiting" ? "Stay on the waitlist" : "Keep booking"}</Button><Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>{word}</Button></>
          : b.cancelled_by_club ? <LinkButton kind="main" to="/my/classes">Find another class</LinkButton> : b.can_cancel ? <Button onClick={() => setSure(true)}>{word}</Button> : <p className="quiet">To change this booking, please see the front desk.</p>}
      </div>
    </Dialog>
  );
}
