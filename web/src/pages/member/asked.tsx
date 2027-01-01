import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { Failure, type Schemas } from "../../api";
import { Button } from "../../ui";
import { type Booking, call, dayAt, dayWord, hour, renew, requested, said, say, useBookings, useFamily, useNow } from "./data";
import { Nothing, Part, Row } from "./parts";

type Request = Schemas["MyRequest"];

/** After this long somebody has to ask the club, so that nobody comes for a place they do not have. */
const LATE = 120_000;
const words: Record<string, string> = { book: "Booking", cancel_booking: "Cancellation", freeze: "Freeze", cancel_membership: "End of membership" };
const ofClass = (r: Request) => r.what === "book" || r.what === "cancel_booking";
/** How it ended, when the club said yes. */
function yes(r: Request) {
  const name = r.name ?? "It";
  if (r.what === "book") return r.booking?.state === "waiting" ? `On the waitlist for ${name}.` : `${name} is booked.`;
  return r.what === "cancel_booking" ? `${name} is cancelled.` : r.what === "freeze" ? `The freeze of ${name} is saved.` : `The last day of ${name} is saved.`;
}

/** What the member asked for and the club has not answered yet. It is read more often while something is open. */
export const useRequests = () => useQuery({ queryKey: ["my", "requests"], queryFn: () => call<Request[]>("/requests"), refetchInterval: (q) => (q.state.data?.length || requested.size ? 5_000 : false) });
/** Whether this booking was given up and the club has not answered yet. */
export const useLeaving = () => { const open = useRequests().data; return (b: Booking) => open?.some((r) => r.what === "cancel_booking" && r.result_id === b.id) ?? false; };
/** What the club said no to. It stays until the member has read it. */
const REFUSED = ["refused", "my"];
const useRefused = () => useQuery<Request[]>({ queryKey: REFUSED, queryFn: () => [], staleTime: Infinity, gcTime: Infinity });

/** Whether this is no failure: the club was asked and has not answered yet. The form closes, and the request shows in its list. */
export const isAsked = (e: unknown): e is Failure => e instanceof Failure && e.status === 202 && e.kind !== "refused";

/** Says how a request ended, on whatever page the member is by then. It is there once, above all pages. */
export function Answers() {
  const client = useQueryClient(), { data: open, dataUpdatedAt } = useRequests();
  useEffect(() => {
    if (!open) return;
    for (const r of open) requested.set(r.id, r);
    for (const r of [...requested.values()].filter((r) => !open.some((o) => o.id === r.id))) {
      requested.delete(r.id);
      call<Request>(`/requests/${r.id}`).then((now) => {
        if (now.state === "refused") client.setQueryData<Request[]>(REFUSED, (all = []) => [...all.filter((o) => o.id !== now.id), now]);
        else if (now.state === "done") say(yes(now));
        // The list was older than the request, so it is looked for again.
        else { requested.set(now.id, now); return; }
        void renew(client);
      }, (e) => { if (!(e instanceof Failure && e.status === 404)) requested.set(r.id, r); });
    }
  }, [open, dataUpdatedAt, client]);
  return null;
}

/** The requests of a page: those about classes, those about the membership, or all. Nothing when there are none. */
export function Asked({ about }: { about?: "classes" | "membership" }) {
  const client = useQueryClient(), { people } = useFamily(), bookings = useBookings().data?.bookings, now = useNow();
  const here = (r: Request) => !about || ofClass(r) === (about === "classes");
  const open = useRequests().data?.filter(here) ?? [], refused = useRefused().data?.filter(here) ?? [];
  if (!open.length && !refused.length) return null;
  const late = (r: Request) => now - Date.parse(r.asked_at) > LATE;
  const who = (r: Request) => { const p = people.length > 1 && ofClass(r) && people.find((x) => x.id === r.person_id); return p ? ` for ${p.you ? "you" : p.name}` : ""; };
  const day = (at: string, zone: string) => { const d = dayWord(dayAt(at, zone), zone); return `${["Today", "Tomorrow"].includes(d) ? d.toLowerCase() : d} at ${hour(at, zone)}`; };
  const facts = (r: Request) => said(`${words[r.what]}${who(r)}`, r.starts_at && r.time_zone && day(r.starts_at, r.time_zone));
  const has = (r: Request) => bookings?.find((b) => b.id === r.result_id || (r.what === "book" && b.class_id === r.class_id && b.person_id === r.person_id));
  // What the no means for them. Only a booking that is still in their list still stands.
  const title = (r: Request) => (r.what === "book" ? (has(r) ? "Booked already" : "Not booked") : r.what === "cancel_booking" ? "Not cancelled" : "Not changed");
  const stands = (r: Request) => { const b = r.what === "cancel_booking" && has(r); return b ? (b.state === "waiting" ? " You are still on the waitlist." : " Your booking still stands.") : ""; };
  const read = (r: Request) => client.setQueryData<Request[]>(REFUSED, (all = []) => all.filter((o) => o.id !== r.id));
  const name = (r: Request) => r.name ?? words[r.what];
  return (
    <>
      {[...new Set(refused.map(title))].map((t) => (
        <Part key={t} title={t}>
          <div role="alert"><ul className="m-needs">{refused.filter((r) => title(r) === t).map((r) => <li key={r.id}><div><b>{name(r)}</b><small className="m-news">{r.detail}{stands(r)}</small><small>{facts(r)}</small></div><Button small aria-label={`OK, hide ${name(r)}`} onClick={() => read(r)}>OK</Button></li>)}</ul></div>
        </Part>
      ))}
      {open.length > 0 && (
        <Part title="Being checked by the club">
          <ul className="m-list">{open.map((r) => <Row key={r.id} title={name(r)} text={<>{facts(r)}{late(r) && <strong className="m-news m-late">The club has not answered yet. Please see the front desk{r.starts_at && Date.parse(r.starts_at) > now ? " before you come" : ""}.</strong>}</>} end={<span className="m-tag m-checking">Checking</span>} />)}</ul>
          {!open.some(late) && <Nothing>You do not need to ask again.</Nothing>}
        </Part>
      )}
    </>
  );
}
