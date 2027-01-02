import { useQuery } from "@tanstack/react-query";
import { useDeferredValue, useMemo, useState } from "react";
import { Link } from "react-router";
import api, { Failure, type Key, type Schemas } from "../../api";
import { useToday } from "../../club";
import { count, date, many } from "../../format";
import { among } from "../../lists";
import { useMay } from "../../session";
import { Button, Choose, DateField, Dialog, Effect, Facts, Failed, Field, FormWait, Group, PickerField, Problem, Segments, TextButton, Tick } from "../../ui";
import { Days } from "./class-form";
import { ask, longDay, loose, match, notYet, shortDay, useChange, useLists, useSetup, weekdays, wrong } from "./data";
import { clock, dayOf, minutesOf, plainClock, sayTime, shift, span, timeOf, weekday } from "./plan";

type Closure = Schemas["Closure"];
type Result = Schemas["ClosureResult"];
type Way = Schemas["ClosureConflict"];
const fields = ["space_ids", "kind", "title", "weekdays", "at_time", "minutes", "starts_on", "from", "ends_on", "setup_minutes", "turnover_minutes", "reason"];
const digits = (text: string) => text.replace(/\D/g, "").slice(0, 3);
const DAY = 1440, NAMED = 6;
const updating = new Failure("Harbor is being updated. Try again in a few minutes.", 404);

export const roomsOf = (c: Closure, most = 3) => (c.rooms.length > most ? `${c.rooms.slice(0, most - 1).map((r) => r.name).join(", ")} and ${c.rooms.length - most + 1} more` : c.rooms.map((r) => r.name).join(", "));
export const timesOf = (c: Pick<Closure, "at_time" | "minutes">) => (c.at_time === "00:00" && c.minutes === DAY ? "All day" : `${sayTime(c.at_time)} to ${clock((minutesOf(`2030-01-01T${c.at_time}`) + c.minutes) % DAY)}`);
export const daysOf = (c: Closure) => (c.weekdays.length ? weekdays(c.weekdays) : longDay(c.starts_on));

/** Where to look at something that fills a room. */
const toIt = (w: Way) => (w.kind === "session" ? `/schedule?view=day&by=room&day=${dayOf(w.starts_local)}&class=${w.id}` : w.kind === "rental" ? `/closures/requests` : `/rooms?day=${dayOf(w.starts_local)}`);
const keptFree = (w: Way) => {
  const before = w.setup_minutes, after = w.turnover_minutes;
  return before && after ? `. The room is kept free for ${before} minutes before and ${after} after` : before || after ? `. The room is kept free for ${before || after} minutes ${before ? "before" : "after"}` : "";
};

/** What is in the way, each with the way to it. */
export function Ways({ ways, all }: { ways: Way[]; all: number }) {
  return (
    <ul className="gaps" aria-label="In the way">
      {ways.slice(0, NAMED).map((w) => <li key={w.id}><Link className="link" to={toIt(w)}>{w.name}</Link>, {w.space}, {shortDay(dayOf(w.starts_local))}, {span(w)}{w.people > 0 && w.kind === "session" && `, ${many(w.people, "person", "people")}`}{keptFree(w)}{w.cannot && <small>{w.cannot}</small>}</li>)}
      {all > NAMED && <li>And {count(all - NAMED)} more.</li>}
    </ul>
  );
}

const waysIn = (r: Result) => [r.classes && many(r.classes, "class", "classes"), r.bookings && many(r.bookings, "booking by a member", "bookings by members"), r.rentals && many(r.rentals, "rental"), r.others && many(r.others, "other closure")].filter((x): x is string => Boolean(x));
const inWords = new Intl.ListFormat("en", { type: "conjunction" });

/** What it would do, and the choice about what is in the way. */
function Look({ r, rooms, goesOn, cancel, onCancel, reason, onReason, error }: { r: Result; rooms: number; goesOn: boolean; cancel: boolean; onCancel: (yes: boolean) => void; reason: string; onReason: (text: string) => void; error: unknown }) {
  const all = r.classes + r.bookings + r.rentals + r.others;
  return (
    <>
      <Effect>
        <p>{r.opened > 0 && `${many(r.opened, "date is", "dates are")} taken back. `}{r.closed || !r.opened ? `${many(r.closed, "date is", "dates are")} closed${goesOn && r.closed ? " now, and one more week each week" : ""}.` : ""}{rooms > 1 && " Each room is counted by itself."}</p>
        {r.missed > 0 && <><p className="problem">{many(r.missed, "date cannot", "dates cannot")} be closed yet. {all ? `In the way: ${inWords.format(waysIn(r))}.` : ""}</p><Ways ways={r.in_the_way} all={all} /></>}
      </Effect>
      {r.missed > 0 && (
        <fieldset className="which"><legend>What is in the way</legend>
          <label className="tick"><input type="radio" name="way" checked={!cancel} onChange={() => onCancel(false)} /><span>Leave it, and close around it<small>Harbor tries these dates again every day.</small></span></label>
          <label className="tick"><input type="radio" name="way" checked={cancel} disabled={!r.can_cancel} onChange={() => onCancel(true)} /><span>{r.can_cancel === all || !r.can_cancel ? "Cancel it" : `Cancel ${count(r.can_cancel)} of them`}<small>{!r.can_cancel ? "None of it can be cancelled from here." : r.people ? `${many(r.people, "person gets", "people get")} a message with your reason.` : "Nobody is booked in it."}</small></span></label>
        </fieldset>
      )}
      {cancel && r.can_cancel > 0 && <Field label="Reason" hint="Everybody who was booked can read it." value={reason} error={wrong(error, "reason")} onChange={(e) => onReason(e.target.value)} />}
    </>
  );
}

/** Close rooms, once or every week. With `closure` it is changed, every week from a day on. */
export function ClosureForm({ club, space, local, closure: c, onClose }: { club: string; space?: string | null; local: string; closure?: Closure; onClose: () => void }) {
  const lists = useLists(club), kinds = useSetup().data?.hold_kinds.filter((k) => k.code !== "member") ?? [], today = useToday(club);
  const [rooms, setRooms] = useState<string[]>(c ? c.rooms.map((r) => r.id) : space ? [space] : []);
  const [kind, setKind] = useState(c?.kind ?? "upkeep"), [title, setTitle] = useState(c?.title ?? "");
  const [weekly, setWeekly] = useState(Boolean(c?.weekdays.length)), [on, setOn] = useState(c?.weekdays.length ? c.weekdays : [weekday(dayOf(local))]);
  const [day, setDay] = useState<string | null>(c ? (c.weekdays.length && c.starts_on < today ? today : c.starts_on) : dayOf(local)), [last, setLast] = useState<string | null>(c?.weekdays.length ? c.ends_on ?? null : null);
  const starts = c?.at_time ?? timeOf(local), its = c?.minutes ?? 60;
  const [whole, setWhole] = useState(starts === "00:00" && its === DAY);
  const [from, setFrom] = useState(whole ? "09:00" : starts), [to, setTo] = useState(whole ? "10:00" : plainClock((minutesOf(`2030-01-01T${starts}`) + its) % DAY));
  const [before, setBefore] = useState(String(c?.setup_minutes ?? "")), [after, setAfter] = useState(String(c?.turnover_minutes ?? ""));
  const [cancel, setCancel] = useState(false), [reason, setReason] = useState("");

  const choices = useMemo(() => among(`rooms ${club}`, lists.spaces.map((s) => ({ id: s.id, name: s.name, detail: lists.spaces.find((f) => f.id === s.floor_id)?.name }))), [club, lists.spaces]);
  // Somebody who works on the room itself needs nothing around it. Of several rooms each has its own.
  const usual = kind === "upkeep" ? { setup_minutes: 0, turnover_minutes: 0 } : rooms.length === 1 ? lists.rooms.needs.get(rooms[0]!) : undefined;
  const lasts = (minutesOf(`2030-01-02T${to || "00:00"}`) - minutesOf(`2030-01-01T${from || "00:00"}`)) % DAY || DAY;
  // One that takes several days was not entered here, and keeps its length until somebody changes the time.
  const minutes = whole ? DAY : c && c.minutes > DAY && from === starts ? c.minutes : lasts;
  const body = {
    space_ids: rooms, kind, title: title.trim(), weekdays: weekly ? on : [], at_time: whole ? "00:00" : from, minutes,
    ...(before !== "" ? { setup_minutes: Number(before) } : c?.setup_minutes != null ? { setup_minutes: usual?.setup_minutes ?? 0 } : {}), ...(after !== "" ? { turnover_minutes: Number(after) } : c?.turnover_minutes != null ? { turnover_minutes: usual?.turnover_minutes ?? 0 } : {}),
  };
  const ready = Boolean(rooms.length && day && (whole || (/^\d{2}:\d{2}$/.test(from) && /^\d{2}:\d{2}$/.test(to))) && (!weekly || on.length));
  const send = (its: typeof body, more: { cancel: boolean; reason: string | null; dry_run: boolean }, key?: Key): Promise<Result> => (c
    ? ask(api.PATCH("/v1/schedule/closures/{id}", { params: { path: { id: c.id }, header: match(c.version) }, headers: key, body: { ...its, ...more, from: day!, ...(weekly ? { ends_on: last ?? "" } : {}) } }))
    : ask(api.POST("/v1/schedule/closures", { headers: key, body: { ...its, ...more, club_id: club, starts_on: day!, ends_on: weekly ? last : null } })));
  // The words of it change nothing in what would happen, so nobody waits for an answer while they write.
  const asked = useDeferredValue(JSON.stringify([{ ...body, title: c?.title ?? "Closed" }, day, weekly && last]));
  const look = useQuery({ queryKey: ["closure-look", club, c?.id, c?.version, asked], enabled: ready, queryFn: () => send((JSON.parse(asked) as [typeof body])[0], { cancel: false, reason: null, dry_run: true }), placeholderData: (was) => was, retry: false });
  const r = look.data, cancels = cancel && Boolean(r?.can_cancel);
  const save = useChange((_: void, key) => send(body, { cancel: cancels, reason: cancels ? reason.trim() : null, dry_run: false }, key), (r) => {
    onClose();
    if (r.job_id) return `${title.trim()} is saved. What is in the way is being cancelled, and you can follow it under Running work.`;
    return `${title.trim()} is saved. ${many(r.closure?.ahead ?? r.closed, "date is", "dates are")} closed.`;
  });
  const error = save.error ?? look.error, old = !c && notYet(error);
  // Nothing would be closed and nothing opened: then there is only something in the way.
  const idle = !c && r !== undefined && !r.closed && !cancels;
  return (
    <Dialog title={c ? `Change ${c.title}` : "Close a room"} wide onClose={onClose}>
      {lists.error ? <Failed error={lists.error} again={lists.again} /> : !lists.ready ? <FormWait above groups={[["Rooms", "For", "Purpose"], ["Repeats", "Day", "From", "Until"]]} /> : (
        <form className="form above" onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {(old || loose(error, ...fields)) && <Failed error={old ? updating : error} />}
          <Group>
            <PickerField label="Rooms" many empty="Choose rooms" find={choices} value={rooms} error={wrong(error, "space_ids")} onChange={setRooms} hint={rooms.length < lists.spaces.length && <TextButton onClick={() => setRooms(lists.spaces.map((s) => s.id))}>Choose all {count(lists.spaces.length)}</TextButton>} />
            <Choose label="For" value={kind} error={wrong(error, "kind")} onChange={(e) => setKind(e.target.value)}>{kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
            <Field label="Purpose" value={title} placeholder="Deep clean" error={wrong(error, "title")} onChange={(e) => setTitle(e.target.value)} />
          </Group>
          <Group>
            <Segments label="Repeats" value={weekly ? "weekly" : "once"} options={[{ value: "once", name: "Once" }, { value: "weekly", name: "Every week" }]} onChange={(v) => setWeekly(v === "weekly")} />
            {weekly && <Days value={on} onChange={setOn} error={wrong(error, "weekdays")} />}
            <DateField label={!weekly ? "Day" : c ? "Change from" : "First day"} value={day} onChange={setDay} error={wrong(error, "starts_on") ?? wrong(error, "from")} />
            {weekly && <DateField label="Last day" value={last} min={day ?? undefined} onChange={setLast} error={wrong(error, "ends_on")} />}
            <Tick label="All day" checked={whole} onChange={(e) => setWhole(e.target.checked)} />
            {!whole && (
              <div className="two">
                <Field label="From" type="time" step={300} value={from} error={wrong(error, "at_time")} onChange={(e) => setFrom(e.target.value)} />
                <Field label="Until" type="time" step={300} value={to} hint={from && to && to <= from ? "On the next day" : undefined} error={wrong(error, "minutes")} onChange={(e) => setTo(e.target.value)} />
              </div>
            )}
            <div className="two">
              <Field label="Minutes to set up" optional inputMode="numeric" placeholder={usual && String(usual.setup_minutes)} value={before} error={wrong(error, "setup_minutes")} onChange={(e) => setBefore(digits(e.target.value))} />
              <Field label="Minutes to clear" optional inputMode="numeric" placeholder={usual && String(usual.turnover_minutes)} value={after} error={wrong(error, "turnover_minutes")} onChange={(e) => setAfter(digits(e.target.value))} />
            </div>
          </Group>
          {ready && r && !look.error && <Look r={r} rooms={rooms.length} goesOn={weekly && !last} cancel={cancel} onCancel={setCancel} reason={reason} onReason={setReason} error={save.error} />}
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready || !title.trim() || idle || !r || look.isPlaceholderData || (cancels && !reason.trim())}>{c ? "Save changes" : rooms.length > 1 ? "Close rooms" : "Close room"}</Button></footer>
        </form>
      )}
    </Dialog>
  );
}

/** A closure as it stands, with the dates it could not close. */
export function ClosurePanel({ c, onClose }: { c: Closure; onClose: () => void }) {
  const [step, setStep] = useState<"change" | "end">(), writes = useMay("schedule.write"), weekly = c.weekdays.length > 0;
  if (step === "change") return <ClosureForm club={c.club_id} closure={c} local={`${c.starts_on}T${c.at_time}`} onClose={onClose} />;
  if (step === "end") return <EndForm c={c} onBack={() => setStep(undefined)} onClose={onClose} />;
  return (
    <Dialog title={c.title} onClose={onClose}>
      <Facts rows={[
        ["Rooms", roomsOf(c, 12)], ["When", `${daysOf(c)}, ${timesOf(c)}`], ...(weekly ? [["Runs", `From ${date(c.starts_on)}${c.ends_on ? ` to ${date(c.ends_on)}` : ", no end"}`] as [string, string]] : []),
        ["For", c.kind_name], ...(weekly && c.next_on ? [["Next", longDay(c.next_on)] as [string, string]] : []), ["Closed from now on", many(c.ahead, "date")],
      ]} />
      {c.missed > 0 && <section className="after-facts"><p><Problem>{many(c.missed, "date", "dates")} could not be closed</Problem></p><p className="hint">{c.in_the_way.length ? "This is in the way. Harbor tries again every day." : "The rooms are free by now, and are closed tonight."}{writes && " To close them now or to cancel what is in the way, choose Change."}</p><Ways ways={c.in_the_way} all={c.in_the_way.length} /></section>}
      <div className="dialog-foot"><Button onClick={onClose}>Close</Button>{writes && <><Button onClick={() => setStep("end")}>{weekly ? "End it" : "Open again"}</Button><Button kind="main" onClick={() => setStep("change")}>Change</Button></>}</div>
    </Dialog>
  );
}

function EndForm({ c, onBack, onClose }: { c: Closure; onBack: () => void; onClose: () => void }) {
  const today = useToday(c.club_id), weekly = c.weekdays.length > 0;
  const [last, setLast] = useState<string | null>(weekly ? today : shift(c.starts_on, -1));
  const send = (dry: boolean, key?: Key) => ask(api.PATCH("/v1/schedule/closures/{id}", { params: { path: { id: c.id }, header: match(c.version) }, headers: key, body: { from: weekly ? today : c.starts_on, ends_on: last!, cancel: false, dry_run: dry } }));
  const look = useQuery({ queryKey: ["closure-end", c.id, c.version, last], enabled: Boolean(last), queryFn: () => send(true), retry: false });
  const save = useChange((_: void, key) => send(false, key), (r) => { onClose(); return `${many(r.opened, "date is", "dates are")} open again.`; });
  const error = save.error ?? look.error;
  return (
    <Dialog title={weekly ? `End ${c.title}` : `Open ${roomsOf(c)} again`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(error, "ends_on") && <Failed error={error} />}
        {weekly && <DateField label="Last day" value={last} onChange={setLast} error={wrong(error, "ends_on")} />}
        {look.data && <Effect><p>{look.data.opened ? `${many(look.data.opened, "date is", "dates are")} open again${c.rooms.length > 1 ? ", each room counted by itself" : ""}. People can book and plan there at once.` : "No date is opened."}</p></Effect>}
        <footer><Button onClick={onBack}>Back</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!last || !look.data}>{weekly ? "End it" : "Open again"}</Button></footer>
      </form>
    </Dialog>
  );
}
