import { useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useMay } from "../../session";
import { Button, Dialog, Failed, Field, TextButton } from "../../ui";
import { ClosurePanel } from "./closing";
import { ask, longDay, loose, useChange, useClosures, useSetup, weekdays, wrong } from "./data";
import { dayOf, span } from "./plan";

/** Time a room is closed or kept, as it stands. */
export const HoldForm = ({ hold, onClose }: { hold: Schemas["Hold"]; onClose: () => void }) => (hold.booking_id ? <Booked h={hold} id={hold.booking_id} onClose={onClose} /> : <Closed hold={hold} onClose={onClose} />);

/** A room that a member has booked. */
export function Booked({ h, id, onClose }: { h: Pick<Schemas["Hold"], "title" | "space" | "starts_local" | "minutes" | "person" | "person_id">; id: string; onClose: () => void }) {
  const [reason, setReason] = useState(""), [cancels, setCancels] = useState(false), books = useMay("bookings.write");
  const cancel = useChange((_: void, key) => ask(api.POST("/v1/space-bookings/{id}/cancel", { params: { path: { id } }, headers: key, body: { reason } })), () => { onClose(); return `Booking cancelled. ${h.space} is free again.`; });
  return (
    <Dialog title={h.title} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!cancel.isPending) cancel.mutate(); }} noValidate>
        {loose(cancel.error, "reason") && <Failed error={cancel.error} />}
        <p>{h.space}, {longDay(dayOf(h.starts_local))}, {span(h)}.</p>
        <p>Booked by {h.person && h.person_id ? <Link to={`/members/${h.person_id}`}>{h.person}</Link> : h.person ?? "a member"}.</p>
        {cancels && <Field label="Reason" hint="The member can read it." value={reason} error={wrong(cancel.error, "reason")} onChange={(e) => setReason(e.target.value)} autoFocus />}
        <footer>{cancels ? <Button onClick={() => setCancels(false)}>Keep booking</Button> : <Button onClick={onClose}>Close</Button>}{books && (cancels ? <Button key="yes" type="submit" kind="main" busy={cancel.isPending} disabled={!reason.trim()}>Cancel booking</Button> : <Button key="asks" onClick={() => setCancels(true)}>Cancel booking</Button>)}</footer>
      </form>
    </Dialog>
  );
}

function Closed({ hold: h, onClose }: { hold: Schemas["Hold"]; onClose: () => void }) {
  const [all, setAll] = useState(false);
  // A date of a closure leads to the whole of it, which is asked for at the club of its room.
  const club = useSetup().data?.spaces.find((s) => s.id === h.space_id)?.club_id ?? "", its = useClosures(h.closure_id ? club : "").data?.find((c) => c.id === h.closure_id);
  const free = useChange((_: void, key) => ask(api.POST("/v1/schedule/holds/{id}/remove", { params: { path: { id: h.id } }, headers: key })), () => { onClose(); return `${h.space} is free again.`; });
  const writes = useMay("schedule.write"), more = its && (its.weekdays.length > 0 || its.rooms.length > 1);
  if (all && its) return <ClosurePanel c={its} onClose={onClose} />;
  return (
    <Dialog title={h.title} onClose={onClose}>
      {free.error && <Failed error={free.error} />}
      <p>{h.space}, {longDay(dayOf(h.starts_local))}, {span(h)}. {h.kind_name}.</p>
      {more && <p>{its.weekdays.length ? `${weekdays(its.weekdays)}, every week` : "Closed once"}{its.rooms.length > 1 ? `, in ${its.rooms.length} rooms` : ""}. <TextButton onClick={() => setAll(true)}>See all of it</TextButton></p>}
      <div className="dialog-foot"><Button onClick={onClose}>Close</Button>{writes && <Button kind="main" busy={free.isPending} onClick={() => free.mutate()}>{more ? "Open this date again" : "Open the room again"}</Button>}</div>
    </Dialog>
  );
}
