import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useDeferredValue, useMemo, useState } from "react";
import api, { type Key, type Schemas } from "../../api";
import { date, many } from "../../format";
import { among, find } from "../../lists";
import { Button, DateField, Dialog, Effect, Failed, Field, FormWait, Group, Line, PickerField, Problem, Segments, Tick } from "../../ui";
import { ask, changeSession, dayName, inWords, loose, match, useChange, useInstructors, useLists, useSpan, weekdayName, weekdays, wrong } from "./data";
import { type Around, clash, dayOf, minutesOf, type Session, timeOf, weekday } from "./plan";
import { heardOf, TellCoaches } from "./tell";

export type Start = { local: string; space?: string | null; coach?: string; minutes?: number };
type Lists = ReturnType<typeof useLists>;

const fields = ["activity_id", "starts_local", "at_time", "minutes", "capacity", "space_id", "setup_minutes", "turnover_minutes", "staff", "weekdays", "starts_on", "ends_on"];
/** What a coach who is not qualified needs is asked where the server says so. */
const needsReason = (error: unknown) => Boolean(wrong(error, "staff"));

/** What the hour and the class are, so that the coaches who fit come first. */
type For = { activity: string; club: string; day: string | null; time: string; minutes: number; except?: string };

/** The coach and the room of a class. Who can teach it and is free stands first, and what is in the way is said beside a name. */
function Where({ lists, space, coach, onSpace, onCoach, reason, onReason, error, of: f }: { lists: Lists; space: string; coach: string; onSpace: (id: string) => void; onCoach: (id: string, asksReason: boolean) => void; reason: string; /** Set when this coach needs one. */ onReason?: (reason: string) => void; error: unknown; of: For }) {
  const rooms = useMemo(() => among(`rooms ${f.club}`, lists.spaces.map((r) => ({ id: r.id, name: r.name, detail: r.holds ? `Holds ${r.holds}` : null }))), [lists.spaces, f.club]);
  const coaches = find("coaches", { activity_id: f.activity, club_id: f.club, starts_local: f.day && f.time ? `${f.day}T${f.time}` : undefined, minutes: f.minutes, except_session_id: f.except });
  return (
    <>
      <PickerField label="Coach" empty="Nobody yet" find={coaches} value={coach ? [coach] : []} error={wrong(error, "staff")} onChange={([id = ""], rows) => onCoach(id, Boolean(rows.find((r) => r.id === id)?.asks_reason))} />
      {onReason && <Field label="Reason" placeholder="Why they may teach it" value={reason} onChange={(e) => onReason(e.target.value)} />}
      <PickerField label="Room" empty="No room" find={rooms} value={space ? [space] : []} error={wrong(error, "space_id")} onChange={([id = ""]) => onSpace(id)} />
    </>
  );
}

export function Days({ value, onChange, error, quiet }: { value: number[]; onChange: (days: number[]) => void; error?: string; /** The label stands beside it. */ quiet?: boolean }) {
  return (
    <fieldset className="weekdays">{!quiet && <legend>On</legend>}
      {[1, 2, 3, 4, 5, 6, 7].map((n) => <button type="button" key={n} aria-pressed={value.includes(n)} onClick={() => onChange(value.includes(n) ? value.filter((d) => d !== n) : [...value, n].sort())}><span aria-hidden>{weekdayName(n, true)}</span><span className="hidden">{weekdayName(n)}</span></button>)}
      {error && <p className="wrong">{error}</p>}
    </fieldset>
  );
}

/** When it starts and how long it takes, in one line. */
function Hours({ time, onTime, length, onLength, usual, error }: { time: string; onTime: (time: string) => void; length: string; onLength: (minutes: string) => void; usual: string; error: unknown }) {
  const said = wrong(error, "starts_local") ?? wrong(error, "at_time") ?? wrong(error, "minutes");
  return (
    <Line label="Time">
      <span className="at-hours"><input type="time" step={300} aria-label="Starts at" value={time} aria-invalid={said ? true : undefined} onChange={(e) => onTime(e.target.value)} /><span>for</span><input inputMode="numeric" aria-label="Minutes" placeholder={usual} value={length} onChange={(e) => onLength(e.target.value.replace(/\D/g, ""))} /><span>minutes</span></span>
      {said && <p className="wrong">{said}</p>}
    </Line>
  );
}

/** How long the room is kept free before and after it. Empty is what the room and the class type ask for. */
function Kept({ before, after, onBefore, onAfter, usual, error }: { before: string; after: string; onBefore: (minutes: string) => void; onAfter: (minutes: string) => void; usual: Around; error: unknown }) {
  const said = wrong(error, "setup_minutes") ?? wrong(error, "turnover_minutes"), digits = (text: string) => text.replace(/\D/g, "").slice(0, 3);
  return (
    <Line label="Keep the room free">
      <span className="at-hours"><input inputMode="numeric" aria-label="Minutes to set up" placeholder={String(usual.setup_minutes)} value={before} onChange={(e) => onBefore(digits(e.target.value))} /><span>minutes before and</span><input inputMode="numeric" aria-label="Minutes to clear" placeholder={String(usual.turnover_minutes)} value={after} onChange={(e) => onAfter(digits(e.target.value))} /><span>after</span></span>
      {said && <p className="wrong">{said}</p>}
    </Line>
  );
}
const or = (text: string, usual: number) => (text === "" ? usual : Number(text));
const otherwise = (minutes: number, usual: number) => (minutes === usual ? "" : String(minutes));

const staffOf = (coach: string, reason: string, others: Session["staff"] = []): Schemas["Assign"][] =>
  [...(coach ? [{ instructor_id: coach, role: "lead", reason: reason || null }] : []), ...others.filter((x) => x.instructor_id !== coach && x.role === "assistant").map((x) => ({ instructor_id: x.instructor_id, role: x.role }))];

/** Add a class, once or every week. */
export function ClassForm({ club, start, weekly: always, offering, onClose }: { club: string; start: Start; weekly?: boolean; offering?: Schemas["Offering"]; onClose: () => void }) {
  const lists = useLists(club);
  const [weekly, setWeekly] = useState(always ?? false);
  const [activity, setActivity] = useState(offering?.activity_id ?? "");
  const [day, setDay] = useState<string | null>(dayOf(start.local));
  const [time, setTime] = useState(timeOf(start.local));
  const [length, setLength] = useState(start.minutes ? String(start.minutes) : "");
  const [places, setPlaces] = useState("");
  const [space, setSpace] = useState(start.space ?? "");
  const [coach, setCoach] = useState(start.coach ?? "");
  const [reason, setReason] = useState(""), [asks, setAsks] = useState(false);
  const [before, setBefore] = useState(""), [after, setAfter] = useState("");
  const [on, setOn] = useState([weekday(dayOf(start.local))]);
  const [ends, setEnds] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const what = lists.activities.find((a) => a.id === activity);
  const here = what?.clubs.find((c) => c.club_id === club);
  const minutes = Number(length) || here?.minutes || what?.minutes || 60;
  const what_ = useMemo(() => among(`classes ${club}`, [...lists.groups].flatMap(([id, name]) => lists.activities.filter((a) => a.group_id === id).map((a) => ({ id: a.id, name: a.name, state: `${a.minutes} min`, group: name })))), [club, lists.groups, lists.activities]);
  const body = { activity_id: activity, club_id: club, space_id: space || null, minutes: Number(length) || null, capacity: Number(places) || null, offering_id: offering?.id ?? null, staff: staffOf(coach, reason), ...(space && before !== "" ? { setup_minutes: Number(before) } : {}), ...(space && after !== "" ? { turnover_minutes: Number(after) } : {}) };
  const pattern = { ...body, weekdays: on, at_time: time, starts_on: day ?? "", ends_on: ends, publishes: open, dry_run: true };
  const usual = lists.rooms.usual(activity, space), around = { setup_minutes: or(before, usual.setup_minutes), turnover_minutes: or(after, usual.turnover_minutes) };
  const ready = Boolean(activity && day && /^\d{2}:\d{2}$/.test(time));

  const span = useSpan(club, day ?? "", day ?? "");
  const hit = !weekly && ready && span.data ? clash(span.data, { id: "", ...around, staff: lists.coaches.map((c) => ({ instructor_id: c.id, name: c.name, role: "lead", away: false })) }, { start: minutesOf(`${day}T${time}`), minutes, space_id: space || null, staff: coach ? [coach] : [] }, lists.rooms) : null;
  const asked = useDeferredValue(JSON.stringify(pattern));
  const look = useQuery({ queryKey: ["schedule", "pattern-look", asked], enabled: weekly && ready && on.length > 0, queryFn: () => ask(api.POST("/v1/schedule/patterns", { body: JSON.parse(asked) as Schemas["NewPattern"] })), placeholderData: (before) => before, retry: false });
  const save = useChange<void, unknown>((_, key) => (weekly
    ? ask(api.POST("/v1/schedule/patterns", { headers: key, body: { ...pattern, dry_run: false } }))
    : ask(api.POST("/v1/schedule/sessions", { headers: key, body: { ...body, starts_local: `${day}T${time}`, publish: open } }))), () => { onClose(); return weekly ? `${what!.name} is on the schedule every week.` : `${what!.name} is on the schedule.`; });
  const error = save.error ?? (weekly ? look.error : null);
  return (
    <Dialog title={offering ? `Add to ${offering.name}` : "Add a class"} wide onClose={onClose}>
      {lists.error ? <Failed error={lists.error} again={lists.again} /> : !lists.ready ? <FormWait above groups={[["Class", "Repeats", "Day", "Time"], ["Coach", "Room", "Places"]]} /> : (
        <form className="form above" onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {loose(save.error, ...fields) && <Failed error={save.error} />}
          <Group>
            {!offering && <PickerField label="Class" empty="Choose a class" find={what_} value={activity ? [activity] : []} error={wrong(error, "activity_id")} onChange={([id = ""]) => setActivity(id)} />}
            {always === undefined && <Segments label="Repeats" value={weekly ? "weekly" : "once"} options={[{ value: "once", name: "Once" }, { value: "weekly", name: "Every week" }]} onChange={(v) => setWeekly(v === "weekly")} />}
            {weekly && <Days value={on} onChange={setOn} error={wrong(error, "weekdays")} />}
            <DateField label={weekly ? "First day" : "Day"} value={day} onChange={setDay} error={wrong(error, "starts_on")} />
            {weekly && <DateField label="Last day" value={ends} min={day ?? undefined} onChange={setEnds} error={wrong(error, "ends_on")} />}
            <Hours time={time} onTime={setTime} length={length} onLength={setLength} usual={what ? String(here?.minutes ?? what.minutes) : ""} error={error} />
          </Group>
          <Group>
            <Where lists={lists} space={space} coach={coach} onSpace={setSpace} onCoach={(id, why) => { setCoach(id); setReason(""); setAsks(why); }} reason={reason} onReason={asks || needsReason(error) ? setReason : undefined} error={error} of={{ activity, club, day, time, minutes }} />
            {space && <Kept before={before} after={after} onBefore={setBefore} onAfter={setAfter} usual={usual} error={error} />}
            {!offering && <Field label="Places" inputMode="numeric" className="short" placeholder={what ? String(here?.capacity ?? what.capacity) : ""} value={places} onChange={(e) => setPlaces(e.target.value.replace(/\D/g, ""))} error={wrong(error, "capacity")} />}
          </Group>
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
  const [reason, setReason] = useState(""), [asks, setAsks] = useState(false);
  const [note, setNote] = useState(s.note ?? "");
  const [before, setBefore] = useState<string>(), [after, setAfter] = useState<string>();
  // Until somebody writes in it, a field shows what the class has, and in another room what it takes along or finds there.
  const usual = lists.rooms.usual(s.activity_id, space), takes = lists.rooms.around(s, space || null);
  const around = { setup_minutes: before === undefined ? takes.setup_minutes : or(before, usual.setup_minutes), turnover_minutes: after === undefined ? takes.turnover_minutes : or(after, usual.turnover_minutes) };
  const kept = { ...(before !== undefined && around.setup_minutes !== takes.setup_minutes ? { setup_minutes: around.setup_minutes } : {}), ...(after !== undefined && around.turnover_minutes !== takes.turnover_minutes ? { turnover_minutes: around.turnover_minutes } : {}) };
  const [all, setAll] = useState(false), [tell, setTell] = useState(true);
  const patterns = useQuery({ queryKey: ["schedule", "patterns", s.club_id], enabled: Boolean(s.pattern_id), queryFn: () => ask(api.GET("/v1/schedule/patterns", { params: { query: { club_id: s.club_id } } })) });
  const pattern = patterns.data?.find((p) => p.id === s.pattern_id);
  const later = all && pattern;
  const span = useSpan(s.club_id, day ?? "", day ?? "");
  const staff = coach === (lead?.instructor_id ?? "") && !reason ? undefined : staffOf(coach, reason, s.staff);
  const everyone = useInstructors().data ?? [], had = later ? later.staff : s.staff, swapped = staff ? [...staff.filter((x) => !had.some((w) => w.instructor_id === x.instructor_id)), ...had.filter((w) => !staff.some((x) => x.instructor_id === w.instructor_id))] : [];
  const moves = `${day}T${time}` !== s.starts_local || Number(length) !== s.minutes || space !== (s.space_id ?? "");
  // Harbor doesn't write to coaches about a class that has begun.
  const heard = heardOf(later || new Date(s.starts_at) > new Date() ? (moves ? [...had, ...(staff ?? [])] : swapped) : [], everyone);
  const hit = !later && day && span.data ? clash(span.data, { ...s, ...around, staff: [...s.staff, ...lists.coaches.map((c) => ({ instructor_id: c.id, name: c.name, role: "lead", away: false }))] }, { start: minutesOf(`${day}T${time}`), minutes: Number(length) || s.minutes, space_id: space || null, staff: [...(coach ? [coach] : []), ...s.staff.filter((x) => x.role === "assistant").map((x) => x.instructor_id)] }, lists.rooms) : null;
  const change = useMemo((): Omit<Schemas["PatternChange"], "dry_run"> => ({
    from: s.on_date,
    ...(time !== timeOf(s.starts_local) ? { at_time: time } : {}), ...(Number(length) !== s.minutes ? { minutes: Number(length) } : {}), ...(!s.offering_id && Number(places) !== s.capacity ? { capacity: Number(places) } : {}),
    ...(space !== (s.space_id ?? "") ? { space_id: space } : {}), ...(staff ? { staff } : {}), ...kept,
    ...(day && pattern && day !== dayOf(s.starts_local) ? { weekdays: [...new Set(pattern.weekdays.map((w) => (w === weekday(s.on_date) ? weekday(day) : w)))].sort() } : {}),
  }), [s, time, length, places, space, staff, day, pattern, kept]);
  const asked = useDeferredValue(JSON.stringify(change));
  const send = (body: Schemas["PatternChange"], key?: Key) => ask(api.PATCH("/v1/schedule/patterns/{id}", { params: { path: { id: s.pattern_id! }, header: match(pattern!.version) }, headers: key, body }));
  const look = useQuery({ queryKey: ["schedule", "pattern-look", s.pattern_id, pattern?.version, asked], enabled: Boolean(later), queryFn: () => send({ ...(JSON.parse(asked) as typeof change), dry_run: true }), placeholderData: (before) => before, retry: false });
  const save = useChange<void, unknown>((_, key) => (later ? send({ ...change, ...(heard.told.length ? { tell_coaches: tell } : {}), dry_run: false }, key) : changeSession(s, {
    ...(`${day}T${time}` !== s.starts_local ? { starts_local: `${day}T${time}` } : {}), minutes: Number(length) || s.minutes, space_id: space, ...(s.offering_id ? {} : { capacity: Number(places) || s.capacity }), note, ...(staff ? { staff } : {}), ...kept, ...(heard.told.length ? { tell_coaches: tell } : {}),
  }, key)), () => { onClose(); return later ? `${s.name} is changed from ${date(s.on_date)} on.` : `${s.name} is changed.`; });
  const error = save.error ?? (later ? look.error : null);
  const told = !later && s.state === "published" && s.taken + s.waiting > 0 && (moves || staff);
  return (
    <Dialog title={`Change ${s.name}`} wide onClose={onClose}>
      {lists.error ? <Failed error={lists.error} again={lists.again} /> : !lists.ready ? <FormWait above groups={[["Class", "Repeats", "Day", "Time"], ["Coach", "Room", "Places"]]} /> : (
        <form className="form above" onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
          {loose(error, ...fields) && <Failed error={error} />}
          <Group>
            <DateField label="Day" value={day} onChange={setDay} />
            <Hours time={time} onTime={setTime} length={length} onLength={setLength} usual="" error={error} />
          </Group>
          <Group>
            <Where lists={lists} space={space} coach={coach} onSpace={setSpace} onCoach={(id, why) => { setCoach(id); setReason(""); setAsks(why); }} reason={reason} onReason={asks || needsReason(error) ? setReason : undefined} error={error} of={{ activity: s.activity_id, club: s.club_id, day, time, minutes: Number(length) || s.minutes, except: s.id }} />
            {space && <Kept before={before ?? otherwise(takes.setup_minutes, usual.setup_minutes)} after={after ?? otherwise(takes.turnover_minutes, usual.turnover_minutes)} onBefore={setBefore} onAfter={setAfter} usual={usual} error={error} />}
            {!s.offering_id && <Field label="Places" inputMode="numeric" className="short" value={places} onChange={(e) => setPlaces(e.target.value.replace(/\D/g, ""))} error={wrong(error, "capacity")} />}
          </Group>
          {hit && <p role="status"><Problem>{hit.says}.</Problem> {hit.next}</p>}
          {!later && <Field label="Note" optional hint="Everyone who may see the class can read it." value={note} onChange={(e) => setNote(e.target.value)} />}
          {s.pattern_id && <Which all={all} onChange={setAll} ready={Boolean(pattern)} />}
          {later && look.data && !look.error && <Effect><p>{many(look.data.changed, "class changes", "classes change")}{look.data.booked > 0 && `, with ${many(look.data.booked, "booking", "bookings")} in them`}. Weeks that were changed on their own stay as they are.</p><Gaps gaps={look.data.gaps} /></Effect>}
          {told && <Effect><p>{many(s.taken + s.waiting, "person is", "people are")} booked or waiting. They keep their places.</p></Effect>}
          <TellCoaches heard={heard} checked={tell} onChange={setTell} />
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
