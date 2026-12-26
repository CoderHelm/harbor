import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../../api";
import { remember } from "../../../club";
import { useMay } from "../../../session";
import { Button, Failed } from "../../../ui";

type Person = Schemas["Person"];

/** Somebody the calendar is opened for: `for` in the address, from the page of a member. It opens at their home club when none is chosen, and `at` is the club that was turned to since. */
export function useGuest() {
  const [query, setQuery] = useSearchParams(), go = useNavigate();
  const id = (useMay("bookings.write") && query.get("for")) || undefined;
  const q = useQuery({ queryKey: ["person", id], enabled: id !== undefined, queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id: id! } } })) });
  const put = (next: Record<string, string | undefined>) => setQuery((was) => { for (const [name, value] of Object.entries(next)) if (value) was.set(name, value); else was.delete(name); return was; }, { replace: true });
  return {
    id, person: id ? q.data : undefined, error: id ? q.error : null, again: q.refetch, waits: id !== undefined && q.isPending,
    club: id ? query.get("at") ?? q.data?.home_club_id ?? undefined : undefined,
    turn: (club: string) => { if (id) put({ at: club }); },
    stop: (club: string) => { remember(club); put({ for: undefined, at: undefined }); },
    done: () => go(`/members/${id}/bookings`),
  };
}
export type Guest = ReturnType<typeof useGuest>;

export function GuestLine({ guest, club }: { guest: Guest; club: string }) {
  const p: Person | undefined = guest.person;
  return (
    <div className="tool-row cal-guest">
      {guest.error ? <Failed error={guest.error} again={guest.again} /> : <p role="status">{p && <>Booking for <b>{p.first_name} {p.last_name}</b></>}</p>}
      <Button small onClick={() => guest.stop(club)}>{p ? `Stop booking for ${p.first_name}` : "Stop booking"}</Button>
    </div>
  );
}
