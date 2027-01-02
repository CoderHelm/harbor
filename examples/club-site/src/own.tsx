import { useBook, useBookings, useClub, useSchedule, useSignIn } from "@harborforclubs/react";

/** The same week drawn entirely by the club's own code. Only the hooks are Harbor's. */
export function Own() {
  const { club } = useClub();
  const week = useSchedule(club?.id);
  const { signedIn, signIn } = useSignIn();
  const mine = useBookings().data ?? [];
  const book = useBook();
  if (week.error) return <p role="alert">{week.error.detail}</p>;
  if (!week.data) return <p>One moment</p>;
  const { classes, time_zone } = week.data;
  const when = new Intl.DateTimeFormat("en-US", { weekday: "long", hour: "2-digit", minute: "2-digit", hour12: false, timeZone: time_zone });
  return (
    <>
      <h1>Room for you this week</h1>
      <p className="lead">Classes at {club?.name} with more than five places left.</p>
      {book.error && <p role="alert">{book.error.detail}</p>}
      <ul className="own">
        {classes
          .filter((c) => c.state === "open" && c.places_left > 5)
          .map((c) => {
            const booked = mine.some((b) => b.class_id === c.id);
            return (
              <li key={c.id}>
                <span>{when.format(new Date(c.starts_at))}</span>
                <b>{c.name}</b>
                <button disabled={booked || book.busy} aria-label={`Take a place in ${c.name}, ${when.format(new Date(c.starts_at))}`} onClick={() => (signedIn ? void book.run({ class_id: c.id }) : void signIn())}>
                  {booked ? "You are in" : "Take a place"}
                </button>
              </li>
            );
          })}
      </ul>
    </>
  );
}
