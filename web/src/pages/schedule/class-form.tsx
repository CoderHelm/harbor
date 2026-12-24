import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useDeferredValue, useMemo, useState } from "react";
import api, { type Schemas } from "../../api";
import { date, many } from "../../format";
import { Button, Choose, DateField, Dialog, Effect, Failed, Field, Loading, Problem, Tick } from "../../ui";
import { ask, changeSession, dayName, inWords, loose, match, useChange, useLists, useSpan, weekdayName, weekdays, wrong } from "./data";
import { clash, dayOf, minutesOf, type Session, timeOf, weekday } from "./plan";

export type Start = { local: string; space?: string | null; coach?: string };
type Lists = ReturnType<typeof useLists>;

const fields = ["activity_id", "starts_local", "at_time", "minutes", "capacity", "space_id", "staff", "weekdays", "starts_on", "ends_on"];
/** What a coach who is not qualified needs is asked where the server says so. */
const needsReason = (error: unknown) => Boolean(wrong(error, "staff"));

/** The coach and the room of a class, with what is in the way of either said before anything is saved. */
function Where({ lists, space, coach, onSpace, onCoach, error }: { lists: Lists; space: string; coach: string; onSpace: (id: string) => void; onCoach: (id: string) => void; error: unknown }) {
  return (
    <div className="two">
      <Choose label="Room" value={space} error={wrong(error, "space_id")} onChange={(e) => onSpace(e.target.value)}><option value="">No room</option>{lists.spaces.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
      <Choose label="Coach" value={coach} error={wrong(error, "staff")} onChange={(e) => onCoach(e.target.value)}><option value="">Nobody yet</option>{lists.coaches.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
    </div>
  );
}

export function Days({ value, onChange, error }: { value: number[]; onChange: (days: number[]) => void; error?: string }) {
  return (
    <fieldset className="weekdays"><legend>On</legend>
      {[1, 2, 3, 4, 5, 6, 7].map((n) => <button type="button" key={n} aria-pressed={value.includes(n)} aria-label={weekdayName(n)} onClick={() => onChange(value.includes(n) ? value.filter((d) => d !== n) : [...value, n].sort())}>{weekdayName(n, true)}</button>)}
      {error && <p className="wrong">{error}</p>}
    </fieldset>
  );
}

const staffOf = (coach: string, reason: string, others: Session["staff"] = []): Schemas["Assign"][] =>
  [...(coach ? [{ instructor_id: coach, role: "lead", reason: reason || null }] : []), ...others.filter((x) => x.instructor_id !== coach && x.role !== "lead").map((x) => ({ instructor_id: x.instructor_id, role: x.role }))];

/** Add a class, once or every week. */
export function ClassForm({ club, start, weekly: always, offering, onClose }: { club: string; start: Start; weekly?: boolean; offering?: Schemas["Offering"]; onClose: () => void }) {
  const lists = useLists(club);
  const [weekly, setWeekly] = useState(always ?? false);
  const [activity, setActivity] = useState(offering?.activity_id ?? "");
  const [day, setDay] = useState<string | null>(dayOf(start.local));
  const [time, setTime] = useState(timeOf(start.local));
  const [length, setLength] = useState("");
  const [places, setPlaces] = useState("");
  const [space, setSpace] = useState(start.space ?? "");
  const [coach, setCoach] = useState(start.coach ?? "");
  const [reason, setReason] = useState("");
  const [on, setOn] = useState([weekday(dayOf(start.local))]);
  const [ends, setEnds] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const what = lists.activities.find((a) => a.id === activity);
  const here = what?.clubs.find((c) => c.club_id === club);
  const minutes = Number(length) || here?.minutes || what?.minutes || 60;
  const body = { activity_id: activity, club_id: club, space_id: space || null, minutes: Number(length) || null, capacity: Number(places) || null, offering_id: offering?.id ?? null, staff: staffOf(coach, reason) };
  const pattern = { ...body, weekdays: on, at_time: time, starts_on: day ?? "", ends_on: ends, publishes: open, dry_run: true };
  const ready = Boolean(activity && day && /^\d{2}:\d{2}$/.test(time));

  const span = useSpan(club, day ?? "", day ?? "");
  const hit = !weekly && ready && span.data ? clash(span.data, { id: "", turnover_minutes: here?.turnover_minutes ?? what?.turnover_minutes ?? 0, staff: lists.coaches.map((c) => ({ instructor_id: c.id, name: c.name, role: "lead", away: false })) }, { start: minutesOf(`${day}T${time}`), minutes, space_id: space || null, staff: coach ? [coach] : [] }, lists.rooms) : null;
  const asked = useDeferredValue(JSON.stringify(pattern));
  const look = useQuery({ queryKey: ["schedule", "pattern-look", asked], enabled: weekly && ready && on.length > 0, queryFn: () => ask(api.POST("/v1/schedule/patterns", { body: JSON.parse(asked) as Schemas["NewPattern"] })), placeholderData: (before) => before, retry: false });
  const save = useChange<void, unknown>((_, key) => (weekly
    ? ask(api.POST("/v1/schedule/patterns", { headers: key, body: { ...pattern, dry_run: false } }))
    : ask(api.POST("/v1/schedule/sessions", { headers: key, body: { ...body, starts_local: `${day}T${time}`, publish: open } }))), () => { onClose(); return weekly ? `${what!.name} is on the schedule every week.` : `${what!.name} is on the schedule.`; });
  const error = save.error ?? (weekly ? look.error : null);
  return (
    <Dialog title={offering ? `Add to ${offering.name}` : "Add a class"} wide onClose={onClose}>
      {lists.error ? <Failed error={lists.error} again={lists.again} /> : !lists.ready ? <Loading rows={4} /> : (
        <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {loose(save.error, ...fields) && <Failed error={save.error} />}
          {!offering && <Choose label="Class" value={activity} error={wrong(error, "activity_id")} onChange={(e) => setActivity(e.target.value)}><option value="">Choose what it is</option>{[...lists.groups].map(([id, name]) => { const its = lists.activities.filter((a) => a.group_id === id); return its.length > 0 && <optgroup key={id} label={name}>{its.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</optgroup>; })}</Choose>}
          {always === undefined && <Tick label="Every week" checked={weekly} onChange={(e) => setWeekly(e.target.checked)} />}
          {weekly && <Days value={on} onChange={setOn} error={wrong(error, "weekdays")} />}
          <div className="two">
            <DateField label={weekly ? "First day" : "Day"} value={day} onChange={setDay} error={wrong(error, "starts_on")} />
            {weekly ? <DateField label="Last day" optional value={ends} min={day ?? undefined} onChange={setEnds} error={wrong(error, "ends_on")} /> : null}
            <Field label="Starts at" type="time" step={300} value={time} onChange={(e) => setTime(e.target.value)} error={wrong(error, "starts_local") ?? wrong(error, "at_time")} />
            <Field label="Minutes" inputMode="numeric" placeholder={what ? String(here?.minutes ?? what.minutes) : ""} value={length} onChange={(e) => setLength(e.target.value.replace(/\D/g, ""))} error={wrong(error, "minutes")} />
            {!offering && <Field label="Places" inputMode="numeric" placeholder={what ? String(here?.capacity ?? what.capacity) : ""} value={places} onChange={(e) => setPlaces(e.target.value.replace(/\D/g, ""))} error={wrong(error, "capacity")} />}
          </div>
          <Where lists={lists} space={space} coach={coach} onSpace={setSpace} onCoach={(id) => { setCoach(id); setReason(""); }} error={error} />
          {(needsReason(error) || reason) && <Field label="Let them teach it because" value={reason} onChange={(e) => setReason(e.target.value)} />}
          {hit && <p role="status"><Problem>{hit.says}.</Problem> {hit.next}</p>}
          <Tick label={weekly ? "People can see and book each one at once" : "People can see and book it at once"} checked={open} onChange={(e) => setOpen(e.target.checked)} />
          {weekly && ready && on.length > 0 && !look.error && look.data && (
            <Effect>
              <p>{weekdays(on)} at {time}. {many(look.data.made.length, "class is", "classes are")} made now, up to {look.data.made.length ? date(look.data.made.at(-1)!) : "no date"}{ends ? "" : ", and one more week each week"}.</p>
              <Gaps gaps={look.data.gaps} />
            </Effect>
          )}
          {weekly && look.error && loose(look.error, ...fields) ? <Failed error={look.error} /> : null}
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready || hit !== null || (weekly && !on.length)}>{weekly ? "Add every week" : "Add class"}</Button></footer>
        </form>
      )}
    </Dialog>
  );
}

/** Dates that could not be filled as asked, with the reason beside each. */
export function Gaps({ gaps }: { gaps: Schemas["Gap"][] }) {
  if (!gaps.length) return null;
  return <><p className="problem">{many(gaps.length, "date needs", "dates need")} a look</p><ul className="gaps">{gaps.slice(0, 6).map((g) => <li key={g.on_date + g.why}>{dayName(g.on_date, true)}, {date(g.on_date)}: {inWords(g.why)}</li>)}{gaps.length > 6 && <li>And {gaps.length - 6} more.</li>}</ul></>;
}

/** Change one class, or it and the ones that follow. */
export function ChangeForm({ s, onClose }: { s: Session; onClose: () => void }) {
  const lists = useLists(s.club_id);
  const lead = s.staff.find((x) => x.role === "lead") ?? s.staff.find((x) => x.role !== "assistant");
  const [day, setDay] = useState<string | null>(dayOf(s.starts_local));
  const [time, setTime] = useState(timeOf(s.starts_local));
  const [length, setLength] = useState(String(s.minutes));
  const [places, setPlaces] = useState(String(s.capacity));
  const [space, setSpace] = useState(s.space_id ?? "");
  const [coach, setCoach] = useState(lead?.instructor_id ?? "");
  const [reason, setReason] = useState("");
  const [note, setNote] = useState(s.note ?? "");
  const [all, setAll] = useState(false);
  const patterns = useQuery({ queryKey: ["schedule", "patterns", s.club_id], enabled: Boolean(s.pattern_id), queryFn: () => ask(api.GET("/v1/schedule/patterns", { params: { query: { club_id: s.club_id } } })) });
  const pattern = patterns.data?.find((p) => p.id === s.pattern_id);
  const later = all && pattern;
  const span = useSpan(s.club_id, day ?? "", day ?? "");
  const staff = coach === (lead?.instructor_id ?? "") && !reason ? undefined : staffOf(coach, reason, s.staff);
  const hit = !later && day && span.data ? clash(span.data, { ...s, staff: [...s.staff, ...lists.coaches.map((c) => ({ instructor_id: c.id, name: c.name, role: "lead", away: false }))] }, { start: minutesOf(`${day}T${time}`), minutes: Number(length) || s.minutes, space_id: space || null, staff: [...(coach ? [coach] : []), ...s.staff.filter((x) => x.role === "assistant").map((x) => x.instructor_id)] }, lists.rooms) : null;
  const change = useMemo((): Omit<Schemas["PatternChange"], "dry_run"> => ({
    from: s.on_date,
    ...(time !== timeOf(s.starts_local) ? { at_time: time } : {}), ...(Number(length) !== s.minutes ? { minutes: Number(length) } : {}), ...(!s.offering_id && Number(places) !== s.capacity ? { capacity: Number(places) } : {}),
    ...(space !== (s.space_id ?? "") ? { space_id: space } : {}), ...(staff ? { staff } : {}),
    ...(day && pattern && day !== dayOf(s.starts_local) ? { weekdays: [...new Set(pattern.weekdays.map((w) => (w === weekday(s.on_date) ? weekday(day) : w)))].sort() } : {}),
  }), [s, time, length, places, space, staff, day, pattern]);
  const asked = useDeferredValue(JSON.stringify(change));
  const send = (body: Schemas["PatternChange"], headers?: { "idempotency-key": string }) => ask(api.PATCH("/v1/schedule/patterns/{id}", { params: { path: { id: s.pattern_id! }, header: match(pattern!.version) }, headers, body }));
  const look = useQuery({ queryKey: ["schedule", "pattern-look", s.pattern_id, pattern?.version, asked], enabled: Boolean(later), queryFn: () => send({ ...(JSON.parse(asked) as typeof change), dry_run: true }), placeholderData: (before) => before, retry: false });
  const save = useChange<void, unknown>((_, key) => (later ? send({ ...change, dry_run: false }, key) : changeSession(s, {
    ...(`${day}T${time}` !== s.starts_local ? { starts_local: `${day}T${time}` } : {}), minutes: Number(length) || s.minutes, space_id: space, ...(s.offering_id ? {} : { capacity: Number(places) || s.capacity }), note, ...(staff ? { staff } : {}),
  }, key)), () => { onClose(); return later ? `${s.name} is changed from ${date(s.on_date)} on.` : `${s.name} is changed.`; });
  const error = save.error ?? (later ? look.error : null);
  const told = !later && s.state === "published" && s.taken + s.waiting > 0 && (`${day}T${time}` !== s.starts_local || Number(length) !== s.minutes || space !== (s.space_id ?? "") || staff);
  return (
    <Dialog title={`Change ${s.name}`} wide onClose={onClose}>
      {lists.error ? <Failed error={lists.error} again={lists.again} /> : !lists.ready ? <Loading rows={4} /> : (
        <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {loose(error, ...fields) && <Failed error={error} />}
          <div className="two">
            <DateField label="Day" value={day} onChange={setDay} />
            <Field label="Starts at" type="time" step={300} value={time} onChange={(e) => setTime(e.target.value)} error={wrong(error, "starts_local") ?? wrong(error, "at_time")} />
            <Field label="Minutes" inputMode="numeric" value={length} onChange={(e) => setLength(e.target.value.replace(/\D/g, ""))} error={wrong(error, "minutes")} />
            {!s.offering_id && <Field label="Places" inputMode="numeric" value={places} onChange={(e) => setPlaces(e.target.value.replace(/\D/g, ""))} error={wrong(error, "capacity")} />}
          </div>
          <Where lists={lists} space={space} coach={coach} onSpace={setSpace} onCoach={(id) => { setCoach(id); setReason(""); }} error={error} />
          {(needsReason(error) || reason) && <Field label="Let them teach it because" value={reason} onChange={(e) => setReason(e.target.value)} />}
          {hit && <p role="status"><Problem>{hit.says}.</Problem> {hit.next}</p>}
          {!later && <Field label="Note" optional hint="Everyone who may see the class can read it." value={note} onChange={(e) => setNote(e.target.value)} />}
          {s.pattern_id && <Which all={all} onChange={setAll} ready={Boolean(pattern)} />}
          {later && look.data && !look.error && <Effect><p>{many(look.data.changed, "class changes", "classes change")}{look.data.booked > 0 && `, with ${many(look.data.booked, "booking", "bookings")} in them`}. Weeks that were changed on their own stay as they are.</p><Gaps gaps={look.data.gaps} /></Effect>}
          {told && <Effect><p>{many(s.taken + s.waiting, "person is", "people are")} booked or waiting. They keep their places.</p></Effect>}
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!day || hit !== null}>Save changes</Button></footer>
        </form>
      )}
    </Dialog>
  );
}

function Which({ all, onChange, ready }: { all: boolean; onChange: (all: boolean) => void; ready: boolean }): ReactNode {
  return (
    <fieldset className="which"><legend>Change</legend>
      <label className="tick"><input type="radio" name="which" checked={!all} onChange={() => onChange(false)} />Only this class</label>
      <label className="tick"><input type="radio" name="which" checked={all} disabled={!ready} onChange={() => onChange(true)} />This one and all that follow</label>
    </fieldset>
  );
}
