import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, onceFor, type Schemas } from "../../api";
import { Button, Dialog, Failed, Loading, TextButton, toast } from "../../ui";
import { inWords } from "../schedule/data";
import { clockOf, minutesOf } from "../schedule/plan";
import { CancelBooking } from "../schedule/session";
import { todayThere, useChange } from "./common";
import { Reasons } from "./reasons";
import { SignBefore } from "./sign-before";

type Session = Schemas["ClassSession"];
type Card = Schemas["DeskCard"];

/** The classes of today that have not begun. */
export function useSoon(club: Schemas["Club"]) {
  const day = todayThere(club.time_zone);
  const day_ = useQuery({ queryKey: ["schedule", "desk", club.id, day], refetchInterval: 30_000, queryFn: () => ask(api.GET("/v1/schedule", { params: { query: { club_id: club.id, from: day, to: day } } })) });
  const now = day_.data ? minutesOf(day_.data.now_local.slice(0, 16)) : 0;
  return { error: day_.error, again: day_.refetch, soon: day_.data?.sessions.filter((s) => s.state === "published" && minutesOf(s.starts_local) >= now).toSorted((a, b) => a.starts_local.localeCompare(b.starts_local)) };
}

const left = (s: Session) => (s.taken < s.capacity ? `${s.capacity - s.taken} left` : s.waiting > 0 ? `Full, ${s.waiting} waiting` : "Full");

/** The next classes, with one press to book the person who stands here. */
export function NextClasses({ club, card, most, onFresh }: { club: Schemas["Club"]; card?: Card; /** How many are shown. */ most: number; onFresh: () => void }) {
  const { soon, error, again } = useSoon(club);
  const [asking, setAsking] = useState<{ s: Session; standing: Schemas["Standing"] }>();
  const [cancelling, setCancelling] = useState<Schemas["PersonBooking"]>();
  const cancel = useChange((id: string, key) => ask(api.POST("/v1/bookings/{id}/cancel", { params: { path: { id } }, headers: key, body: { waive: null } })), { fresh: ["schedule", "floor"], done: onFresh });
  const book = useChange(({ s, reason, wait }: { s: Session; reason?: string; wait: boolean }, key) => ask(api.POST("/v1/bookings", { headers: key, body: { session_id: s.id, person_id: card!.person_id, or_wait: wait, reason: reason ?? null } })), {
    fresh: ["schedule", "floor"],
    done: (b, { s }) => {
      setAsking(undefined);
      onFresh();
      toast(`${b.first_name} is ${b.state === "waiting" ? "on the wait list for" : "booked for"} ${s.name}, ${clockOf(s.starts_local)}.`, async () => { await ask(api.POST("/v1/bookings/{id}/cancel", { params: { path: { id: b.id } }, headers: onceFor(b.id, 1), body: { waive: null } })); onFresh(); });
    },
  });
  const check = useChange((s: Session) => ask(api.GET("/v1/bookings/check", { params: { query: { session_id: s.id, person_id: card!.person_id } } })), {
    done: (standing, s) => { if (standing.refusals.length) setAsking({ s, standing }); else book.go({ s, wait: standing.places_left <= 0 }); },
  });
  const drop = useChange((_: { booking: string }) => ask(api.GET("/v1/people/{id}/bookings", { params: { path: { id: card!.person_id } } })), { done: (all, { booking }) => setCancelling(all.upcoming.find((b) => b.id === booking)) });
  const failed = check.error ?? book.error ?? drop.error ?? cancel.error, busy = check.busy || book.busy || drop.busy;
  const hard = asking?.standing.refusals.some((r) => !r.staff_may);
  return (
    <section className="desk-classes" aria-label="Next classes">
      <h2>Next classes</h2>
      {error && <Failed error={error} again={() => again()} />}
      {failed && !asking && <Failed error={failed} />}
      {!soon && !error && <Loading rows={2} />}
      {soon && !soon.length && <p className="quiet">No more classes today.</p>}
      <ul>
        {soon?.slice(0, most).map((s) => {
          const its = card?.classes.find((c) => c.session_id === s.id), full = s.taken >= s.capacity, closed = full && s.waiting >= s.waitlist_size;
          return (
            <li key={s.id}>
              <time>{clockOf(s.starts_local)}</time><strong>{s.title ?? s.name}</strong>
              <span>{[s.space, s.staff[0]?.name].filter(Boolean).join(", ")}</span><span>{its ? <b>{its.state === "waiting" ? "On the wait list" : its.state === "attended" ? "Checked in" : "Booked"}</b> : left(s)}</span>
              {card && (its ? its.state !== "attended" && <TextButton aria-label={`Cancel ${s.name}, ${clockOf(s.starts_local)}`} disabled={busy} onClick={() => drop.go({ booking: its.booking_id })}>Cancel</TextButton>
                : !closed && <TextButton aria-label={`${full ? "Wait list for" : "Book"} ${s.name}, ${clockOf(s.starts_local)}`} disabled={busy} onClick={() => check.go(s)}>{full ? "Wait list" : "Book"}</TextButton>)}
            </li>
          );
        })}
      </ul>
      {asking && (hard ? (
        <Dialog title={`${card!.first_name} cannot be booked`} onClose={() => setAsking(undefined)}>
          {asking.standing.refusals.map((r) => <p key={r.code}>{inWords(r.text)}</p>)}
          <footer><Button data-first onClick={() => setAsking(undefined)}>Close</Button></footer>
        </Dialog>
      ) : (
        <Reasons
          title={`Book ${asking.s.name} anyway?`} does="Book anyway" choices={["Agreed with the coach", "Requested by the coach", "Trial class"]} busy={book.busy} error={book.error}
          onClose={() => { setAsking(undefined); book.clear(); }} onDo={(reason) => book.go({ s: asking.s, reason, wait: asking.standing.places_left <= 0 })}
        >
          {asking.standing.refusals.map((r) => <p key={r.code}>{inWords(r.text)}</p>)}
          {asking.standing.refusals.some((r) => r.code === "document") && <SignBefore person={card!.person_id} club={club.id} before={{ activity_id: asking.s.activity_id, day: asking.s.on_date }} />}
        </Reasons>
      ))}
      {cancelling && <CancelBooking p={{ id: cancelling.id, first_name: card!.first_name }} s={cancelling} late={cancelling.state === "booked" && new Date(cancelling.free_until) <= new Date()} onClose={() => { setCancelling(undefined); onFresh(); }} />}
    </section>
  );
}
