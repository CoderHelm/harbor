import { useState } from "react";
import { Failed } from "../../ui";
import { Asked } from "./asked";
import { Coming, Names, together } from "./coming";
import { useBookings, useFamily } from "./data";
import { Back, Nothing, Waits } from "./parts";

/** Everything ahead, for the member and the children, day by day. */
export function Bookings() {
  const asked = useBookings(), { people, ready } = useFamily(), [whose, setWhose] = useState<string>();
  const all = together(asked.data?.bookings ?? [], people).filter((g) => !whose || g.who.some((w) => w.id === whose));
  return (
    <div className="m-alone">
      <Back to="/my">Home</Back>
      <h1 tabIndex={-1}>Bookings</h1>
      <Asked about="classes" />
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : !asked.data || !ready ? <Waits rows={6} /> : <><Names people={people} chosen={whose} onChoose={setWhose} />{all.length ? <Coming all={all} top /> : <Nothing>Nothing is booked.</Nothing>}</>}
    </div>
  );
}
