import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { type Schemas } from "../../api";
import { length, many } from "../../format";
import { Button, Choose, Dialog, Effect, Failed, Field, Loading, Tick } from "../../ui";
import { ask, loose, type Setup, useChange, wrong } from "./data";
import { clock, minutesOf, plainClock } from "./plan";

type Space = Setup["spaces"][number];
type Online = Schemas["Online"];
const digits = (text: string) => text.replace(/\D/g, "");
const LENGTHS = [30, 45, 60, 90, 120, 180], EVERY = [5, 10, 15, 20, 30, 60];
const usual: Online = { members: false, from_minute: 480, until_minute: 1320, every_minutes: 30, lengths: [60], days_ahead: 7, most_ahead: 2, most_a_day: 1, cancel_minutes: 120 };

const useOnline = (id: string) => useQuery({ queryKey: ["schedule", "online", id], queryFn: () => ask(api.GET("/v1/spaces/{id}/online", { params: { path: { id } } })) });

/** Whether members can book a room, in the form of that room. */
export function OnlineLine({ r, onOpen }: { r: Space; onOpen: (id: string) => void }) {
  const o = useOnline(r.id).data?.online;
  return <p>{o?.members ? `Members can book it from ${clock(o.from_minute)} until ${clock(o.until_minute % 1440)}. ` : null}<button type="button" className="link" onClick={() => onOpen(r.id)}>{o?.members ? "Change how members book it" : "Let members book it"}</button></p>;
}

/** How members book a room by themselves. */
export function OnlineForm({ r, onClose }: { r: Space; onClose: () => void }) {
  const q = useOnline(r.id);
  return (
    <Dialog title={`Booking of ${r.name} by members`} wide onClose={onClose}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : <Settings r={r} was={q.data.online ?? undefined} ahead={q.data.ahead} onClose={onClose} />}
    </Dialog>
  );
}

function Settings({ r, was, ahead, onClose }: { r: Space; was?: Online; ahead: number; onClose: () => void }) {
  const w = was ?? usual;
  const [on, setOn] = useState(true), [lengths, setLengths] = useState(w.lengths);
  const [f, setF] = useState({ from: plainClock(w.from_minute), until: plainClock(w.until_minute % 1440), every: w.every_minutes, days: String(w.days_ahead), ahead: String(w.most_ahead), day: String(w.most_a_day), cancel: String(w.cancel_minutes / 60) });
  const set = (change: Partial<typeof f>) => setF({ ...f, ...change }), at = (time: string) => minutesOf(`2030-01-01T${time || "00:00"}`) - minutesOf("2030-01-01T00:00");
  const body: Online = {
    members: on, from_minute: at(f.from), until_minute: at(f.until) || 1440, every_minutes: f.every, lengths: [...lengths].sort((a, b) => a - b),
    days_ahead: Number(f.days), most_ahead: Number(f.ahead), most_a_day: Number(f.day), cancel_minutes: Math.round(Number(f.cancel) * 60),
  };
  const save = useChange((_: void, key) => ask(api.PUT("/v1/spaces/{id}/online", { params: { path: { id: r.id } }, headers: key, body })), () => { onClose(); return on ? `Members can book ${r.name}.` : `Members can no longer book ${r.name}.`; });
  const own = ["from_minute", "until_minute", "every_minutes", "lengths", "days_ahead", "most_ahead", "most_a_day", "cancel_minutes"], n = (field: "days" | "ahead" | "day") => ({ inputMode: "numeric" as const, value: f[field], onChange: (e: { target: { value: string } }) => set({ [field]: digits(e.target.value).slice(0, 3) }) });
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
      {loose(save.error, ...(on ? own : [])) && <Failed error={save.error} />}
      <Tick label="Members can book it in their account" checked={on} onChange={(e) => setOn(e.target.checked)} />
      {on && <>
        <p>Members book it free of charge. They see when it is free, and never who has it.</p>
        <div className="two">
          <Field label="From" type="time" step={300} value={f.from} error={wrong(save.error, "from_minute")} onChange={(e) => set({ from: e.target.value })} />
          <Field label="Until" type="time" step={300} value={f.until} error={wrong(save.error, "until_minute")} onChange={(e) => set({ until: e.target.value })} />
        </div>
        <fieldset className="which"><legend>How long a booking can be</legend>{[...new Set([...LENGTHS, ...w.lengths])].sort((a, b) => a - b).map((x) => <Tick key={x} label={length(x)} checked={lengths.includes(x)} onChange={(e) => setLengths(e.target.checked ? [...lengths, x] : lengths.filter((l) => l !== x))} />)}{wrong(save.error, "lengths") && <p className="problem">{wrong(save.error, "lengths")}</p>}</fieldset>
        <div className="two">
          <Choose label="A booking can start every" value={String(f.every)} error={wrong(save.error, "every_minutes")} onChange={(e) => set({ every: Number(e.target.value) })}>{EVERY.map((x) => <option key={x} value={x}>{length(x)}</option>)}</Choose>
          <Field label="Days ahead" hint="How early it can be booked." {...n("days")} error={wrong(save.error, "days_ahead")} />
          <Field label="Bookings ahead for one person" hint="In all rooms of the club together." {...n("ahead")} error={wrong(save.error, "most_ahead")} />
          <Field label="Bookings on one day for one person" hint="In all rooms of the club together." {...n("day")} error={wrong(save.error, "most_a_day")} />
          <Field label="Members can cancel until, hours before" hint="After that only the club can." inputMode="decimal" value={f.cancel} error={wrong(save.error, "cancel_minutes")} onChange={(e) => set({ cancel: e.target.value.replace(/[^\d.]/g, "") })} />
        </div>
      </>}
      {ahead > 0 && <Effect title="Booked already"><p>{many(ahead, "booking")} by members {ahead === 1 ? "is" : "are"} ahead. {ahead === 1 ? "It stays as it is." : "They stay as they are."}</p></Effect>}
      <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={on && (!lengths.length || !f.from || !f.until)}>Save changes</Button></footer>
    </form>
  );
}
