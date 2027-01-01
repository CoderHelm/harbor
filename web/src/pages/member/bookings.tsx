import { useState } from "react";
import { Failed, LinkButton } from "../../ui";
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
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : (
        <>
          <Lanes bookings={all} onOpen={setOpen} />
          {!all ? <Waits rows={4} /> : all.length ? <Agenda bookings={all} named onOpen={setOpen} /> : <Nothing>Nothing is booked. Choose a class, and it stands here.</Nothing>}
        </>
      )}
      {open && <BookingSheet booking={all?.find((b) => b.id === open.id) ?? open} onClose={() => setOpen(undefined)} />}
    </>
  );
}
