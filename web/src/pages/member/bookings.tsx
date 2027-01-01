import { useState } from "react";
import { Failed, LinkButton } from "../../ui";
import { Asked } from "./asked";
import { BookingSheet } from "./booking";
import { type Booking, useBookings } from "./data";
import { Nothing, Waits } from "./parts";
import { Agenda, Lanes } from "./week";

/** Everything ahead, for the member and the children: the week at a glance, then day by day. */
export function Bookings() {
  const asked = useBookings(), all = asked.data?.bookings;
  const [open, setOpen] = useState<Booking>();
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Bookings</h1><LinkButton small to="/my/classes">Book a class</LinkButton></header>
      <Asked about="classes" />
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : (
        <>
          <h2 className="hidden">The next seven days</h2>
          <Lanes bookings={all} onOpen={setOpen} />
          <h2 className="hidden">Day by day</h2>
          {!all ? <Waits rows={4} /> : all.length ? <Agenda bookings={all} named onOpen={setOpen} /> : <Nothing>Nothing is booked. Choose a class, and it stands here.</Nothing>}
        </>
      )}
      {open && <BookingSheet booking={all?.find((b) => b.id === open.id) ?? open} onClose={() => setOpen(undefined)} />}
    </>
  );
}
