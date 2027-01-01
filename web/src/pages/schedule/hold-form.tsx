import { useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useMay } from "../../session";
import { Button, Choose, DateField, Dialog, Failed, Field, Loading } from "../../ui";
import { ask, longDay, loose, useChange, useLists, useSetup, wrong } from "./data";
import { Blocker } from "./parts";
import { dayOf, minutesOf, plainClock, span, timeOf } from "./plan";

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
  const free = useChange((_: void, key) => ask(api.POST("/v1/schedule/holds/{id}/remove", { params: { path: { id: h.id } }, headers: key })), () => { onClose(); return `${h.space} is free again.`; });
  const writes = useMay("schedule.write");
  return (
    <Dialog title={h.title} onClose={onClose}>
      {free.error && <Failed error={free.error} />}
      <p>{h.space}, {longDay(dayOf(h.starts_local))}, {span(h)}. {h.kind_name}.</p>
      <div className="dialog-foot"><Button onClick={onClose}>Close</Button>{writes && <Button kind="main" busy={free.isPending} onClick={() => free.mutate()}>Open the room again</Button>}</div>
    </Dialog>
  );
}

export function NewHold({ club, space: first, local, onClose }: { club: string; space?: string | null; local: string; onClose: () => void }) {
  const lists = useLists(club);
  const kinds = useSetup().data?.hold_kinds ?? [];
  const [space, setSpace] = useState(first ?? "");
  const [kind, setKind] = useState("upkeep");
  const [title, setTitle] = useState("");
  const [day, setDay] = useState<string | null>(dayOf(local));
  const [from, setFrom] = useState(timeOf(local));
  const [to, setTo] = useState(plainClock((minutesOf(local) % 1440) + 60));
  const [before, setBefore] = useState(""), [after, setAfter] = useState(""), digits = (text: string) => text.replace(/\D/g, "").slice(0, 3);
  // Somebody who works on the room itself needs nothing around it.
  const usual = kind === "upkeep" ? undefined : lists.rooms.needs.get(space), around = { ...(before === "" ? {} : { setup_minutes: Number(before) }), ...(after === "" ? {} : { turnover_minutes: Number(after) }) };
  const minutes = minutesOf(`2030-01-01T${to || "00:00"}`) - minutesOf(`2030-01-01T${from || "00:00"}`);
  const save = useChange((_: void, key) => ask(api.POST("/v1/schedule/holds", { headers: key, body: { space_id: space, kind, title: title.trim(), starts_local: `${day}T${from}`, minutes, ...around } })), () => { onClose(); return `${lists.rooms.get(space)} is closed then.`; });
  const own = ["space_id", "kind", "title", "minutes", "starts_local", "setup_minutes", "turnover_minutes"];
  return (
    <Dialog title="Close a room" onClose={onClose}>
      {!lists.ready ? <Loading rows={3} /> : (
        <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {loose(save.error, ...own) && <><Failed error={save.error} /><Blocker error={save.error} /></>}
          <div className="two">
            <Choose label="Room" value={space} error={wrong(save.error, "space_id")} onChange={(e) => setSpace(e.target.value)}><option value="">Choose a room</option>{lists.spaces.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
            <Choose label="For" value={kind} error={wrong(save.error, "kind")} onChange={(e) => setKind(e.target.value)}>{kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
          </div>
          <Field label="Purpose" value={title} placeholder="Deep clean" error={wrong(save.error, "title")} onChange={(e) => setTitle(e.target.value)} />
          <DateField label="Day" value={day} onChange={setDay} />
          <div className="two">
            <Field label="From" type="time" step={300} value={from} error={wrong(save.error, "starts_local")} onChange={(e) => setFrom(e.target.value)} />
            <Field label="Until" type="time" step={300} value={to} error={minutes <= 0 && from && to ? "The end is before the start." : wrong(save.error, "minutes")} onChange={(e) => setTo(e.target.value)} />
          </div>
          <div className="two">
            <Field label="Minutes to set up" optional inputMode="numeric" placeholder={String(usual?.setup_minutes ?? 0)} value={before} error={wrong(save.error, "setup_minutes")} onChange={(e) => setBefore(digits(e.target.value))} />
            <Field label="Minutes to clear" optional inputMode="numeric" placeholder={String(usual?.turnover_minutes ?? 0)} value={after} error={wrong(save.error, "turnover_minutes")} onChange={(e) => setAfter(digits(e.target.value))} />
          </div>
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!space || !day || !title.trim() || minutes <= 0}>Close room</Button></footer>
        </form>
      )}
    </Dialog>
  );
}
