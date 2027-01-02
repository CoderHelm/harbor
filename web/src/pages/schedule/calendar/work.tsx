import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import api, { Failure, type Schemas } from "../../../api";
import { among } from "../../../lists";
import { count, many } from "../../../format";
import { useKeptEach } from "../../../kept";
import { Button, Choose, DateField, Dialog, Effect, Failed, Field, PickerButton, PickerField, Problem, Tick, toast } from "../../../ui";
import { ask, changeSession, fresh, longDay, putAhead, type useLists } from "../data";
import { counted, heardOf, TellCoaches } from "../tell";
import { type Clash, clash, clock, clockOf, dayOf, localOf, minutesOf, type Place, placeOf, type Session, startOf, type Timetable } from "../plan";
import { bodyOf, couldTake, type Going, inTheWay, inTurn, moved, nearDay, onceDone, qualified, told, undoing, useOf } from "./plans";

export type Doing = "move" | "copy" | "coach" | "room" | "cancel";
/** They are saved one after the other, so this many at once. */
const MOST = 100;
type Lists = ReturnType<typeof useLists>;
type Asking = { kind: "one"; s: Session; to: Place } | { kind: "many"; what: Doing; its: Session[]; by?: number };

const words = (start: number, minutes: number) => `${clock(start % 1440)} to ${clock((start % 1440) + minutes)}`;
const say = (e: unknown) => (e instanceof Error ? e.message : "Could not save the change.");
const teaching = (staff: string[], names: Map<string, string>) => staff.map((id) => ({ instructor_id: id, name: names.get(id) ?? "The coach", role: "lead", away: false }));

/** Saves what was done in the calendar. A change that touches people is looked at first, and what can be undone can be undone. */
export function useWork({ timetable, queryKey, lists, chosen, clear }: { timetable?: Timetable; queryKey: unknown[]; lists: Lists; chosen: Session[]; clear: () => void }) {
  const client = useQueryClient(), [asking, setAsking] = useState<Asking>();
  const names = useMemo(() => new Map(lists.coaches.map((c) => [c.id, c.name])), [lists.coaches]);
  const now = timetable ? minutesOf(timetable.now_local) : 0;
  const move = async (s: Session, to: Place, tell?: boolean) => {
    putAhead(client, queryKey, { ...s, starts_local: localOf(to.start), minutes: to.minutes, space_id: to.space_id, ...lists.rooms.around(s, to.space_id), space: to.space_id ? lists.rooms.get(to.space_id) : null, staff: to.staff.map((id) => s.staff.find((x) => x.instructor_id === id) ?? { instructor_id: id, name: names.get(id) ?? "", role: "lead", away: false }) });
    try {
      const after = await changeSession(s, { ...bodyOf(s, to), tell_coaches: tell });
      fresh(client);
      toast(`${s.name} is now ${longDay(dayOf(after.starts_local))}, ${words(startOf(after), after.minutes)}${after.space ? `, ${after.space}` : ""}.`, async () => { await changeSession(after, { ...undoing(after, s), tell_coaches: tell }); fresh(client); });
    } catch (e) {
      putAhead(client, queryKey, s);
      fresh(client);
      toast(`${s.name} was not moved. ${say(e)}`);
    }
  };
  const drop = (s: Session, to: Place) => {
    // One of several chosen takes the others along.
    if (chosen.length > 1 && chosen.some((x) => x.id === s.id)) { setAsking({ kind: "many", what: "move", its: chosen, by: to.start - startOf(s) }); return; }
    const hit = timetable && inTheWay(timetable, [{ s, to }], lists.rooms, names).get(s.id);
    if (hit) toast(`${s.name} was not moved. ${hit.says}. ${hit.next}`);
    else if (counted(s) && startOf(s) > now) setAsking({ kind: "one", s, to });
    else void move(s, to);
  };
  const check = (s: Session | undefined, to: Place) => (timetable ? clash(timetable, { id: s?.id ?? "", ...(s ? lists.rooms.around(s, to.space_id) : lists.rooms.usual("", to.space_id)), staff: teaching(to.staff, names) }, to, lists.rooms) : null);
  const dialogs: ReactNode = !asking || !timetable ? null : asking.kind === "one"
    ? <One {...asking} lists={lists} names={names} onClose={() => setAsking(undefined)} onSave={(tell) => { setAsking(undefined); void move(asking.s, asking.to, tell); }} />
    : <Many key={asking.what} {...asking} timetable={timetable} lists={lists} names={names} now={now} onClose={() => setAsking(undefined)} onDone={() => { setAsking(undefined); clear(); }} />;
  return { drop, check, dialogs, many: (what: Doing) => setAsking({ kind: "many", what, its: chosen }) };
}

/** Before a class with people in it changes: what changes, and who is told. */
function One({ s, to, lists: { rooms, coaches }, names, onClose, onSave }: { s: Session; to: Place; lists: Lists; names: Map<string, string>; onClose: () => void; onSave: (tell?: boolean) => void }) {
  const [tell, setTell] = useState(true);
  const from = placeOf(s), when = (p: Place) => `${longDay(dayOf(localOf(p.start)))}, ${words(p.start, p.minutes)}`;
  const rows = [
    from.start !== to.start || from.minutes !== to.minutes ? ["Time", when(from), when(to)] : null,
    from.space_id !== to.space_id ? ["Room", s.space ?? "No room", rooms.get(to.space_id ?? "") ?? "No room"] : null,
    from.staff.join() !== to.staff.join() ? ["Coach", s.staff.map((x) => x.name).join(", ") || "No coach", to.staff.map((id) => names.get(id) ?? s.staff.find((x) => x.instructor_id === id)?.name).join(", ") || "No coach"] : null,
  ].filter((r) => r !== null);
  const on = (its: string[]) => its.map((id) => ({ instructor_id: id, name: names.get(id) ?? s.staff.find((x) => x.instructor_id === id)?.name }));
  const swapped = [...to.staff.filter((x) => !from.staff.includes(x)), ...from.staff.filter((x) => !to.staff.includes(x))];
  const heard = heardOf(on(rows.some(([what]) => what !== "Coach") ? [...from.staff, ...to.staff] : swapped), coaches);
  return (
    <Dialog title={`Change ${s.name}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); onSave(heard.told.length ? tell : undefined); }}>
        <table className="cal-change"><thead><tr><th scope="col"><span className="hidden">What</span></th><th scope="col">Now</th><th scope="col">New</th></tr></thead><tbody>{rows.map(([what, a, b]) => <tr key={what}><th scope="row">{what}</th><td>{a}</td><td><b>{b}</b></td></tr>)}</tbody></table>
        {s.taken + s.waiting > 0 && <p>{count(s.taken)} booked{s.waiting > 0 && ` and ${count(s.waiting)} waiting`}. They keep their spots and will be told.</p>}
        {s.pattern_id && <p className="quiet">Only this class changes. Other weeks stay the same.</p>}
        <TellCoaches heard={heard} checked={tell} onChange={setTell} />
        <footer><Button onClick={onClose}>Keep it as is</Button><Button type="submit" kind="main" data-first>Change class</Button></footer>
      </form>
    </Dialog>
  );
}

const titles: Record<Doing, (n: string) => string> = { move: (n) => `Move ${n}`, copy: (n) => `Copy ${n}`, coach: (n) => `Change the coach of ${n}`, room: (n) => `Change the room of ${n}`, cancel: (n) => `Cancel ${n}` };
const verbs: Record<Doing, string> = { move: "Move", copy: "Copy", coach: "Change", room: "Change", cancel: "Cancel" };
const done: Record<Doing, string> = { move: "moved", copy: "copied", coach: "changed", room: "changed", cancel: "cancelled" };
const steps = [-120, -90, -60, -45, -30, -15, 0, 15, 30, 45, 60, 90, 120];

/** Many at once: what is to happen, what is in the way of which, and who is told, before anything is saved. */
function Many({ what, its, by, timetable: t, lists, names, now, onClose, onDone }: { what: Doing; its: Session[]; by?: number; timetable: Timetable; lists: Lists; names: Map<string, string>; now: number; onClose: () => void; onDone: () => void }) {
  const client = useQueryClient(), each = useKeptEach();
  const first = minutesOf(`${its.map((s) => dayOf(s.starts_local)).sort()[0]!}T00:00`);
  const [day, setDay] = useState<string | null>(localOf(first + (what === "copy" ? 10_080 : 0)).slice(0, 10)), [later, setLater] = useState("0");
  const [who, setWho] = useState(""), [room, setRoom] = useState(""), [reason, setReason] = useState(""), [out, setOut] = useState(new Set<string>()), [tell, setTell] = useState(true);
  const [saved, setSaved] = useState<number>(), [failed, setFailed] = useState(new Map<string, string>()), [ways, setWays] = useState(new Map<string, Partial<Place>>());
  const offset = by ?? (day ? minutesOf(`${day}T00:00`) - first : 0) + Number(later);
  const going = useMemo<Going[]>(() => its.map((s) => {
    const p = placeOf(s);
    const to = what === "coach" ? (who ? { ...p, staff: [who, ...p.staff.slice(1).filter((x) => x !== who)] } : p) : what === "room" ? { ...p, space_id: room || p.space_id } : what === "cancel" ? p : { ...p, start: p.start + offset };
    return { s, to: { ...to, ...ways.get(s.id) } };
  }), [its, what, who, room, offset, ways]);
  /** Whoever could take the most of them stands first. */
  const whoCould = useMemo(() => {
    const could = new Map<string, number>(), used = what === "coach" ? useOf(t) : new Map();
    if (what === "coach") for (const s of its) for (const c of couldTake(s, t, used, lists.coaches, lists.setup?.activities.find((a) => a.id === s.activity_id))) could.set(c.id, (could.get(c.id) ?? 0) + 1);
    return among(`coaches ${its.map((s) => s.id).join()}`, lists.coaches.map((c) => ({ id: c.id, name: c.name, detail: could.has(c.id) ? `Free for ${could.get(c.id)} of ${its.length}` : "Not free or not qualified" })).sort((a, b) => (could.get(b.id) ?? 0) - (could.get(a.id) ?? 0) || a.name.localeCompare(b.name)));
  }, [what, its, t, lists.coaches, lists.setup]);
  const rooms = useMemo(() => among("rooms", lists.spaces.map((r) => ({ id: r.id, name: r.name }))), [lists.spaces]);
  const loaded = useMemo(() => new Set(t.sessions.map((s) => dayOf(s.starts_local))), [t]);
  const coach = lists.coaches.find((c) => c.id === who);
  const stops = useMemo(() => {
    const stop = new Map<string, string>(), hits = new Map<string, Clash>();
    // Copies are new classes beside the ones that are there.
    if (what === "copy") for (const g of going) { const hit = clash(t, { id: "", ...lists.rooms.around(g.s, g.to.space_id), staff: teaching(g.to.staff, names) }, g.to, lists.rooms); if (hit) hits.set(g.s.id, hit); }
    else if (what !== "cancel") for (const [id, hit] of inTheWay(t, going.filter((g) => !out.has(g.s.id) && g.s.state !== "cancelled"), lists.rooms, names)) hits.set(id, hit);
    for (const { s, to } of going) {
      const hit = hits.get(s.id);
      if (s.state === "cancelled" && what !== "copy") stop.set(s.id, "Already cancelled.");
      else if (startOf(s) <= now && what !== "copy") stop.set(s.id, "Already started or over.");
      else if (to.start <= now) stop.set(s.id, "This would be in the past.");
      else if (what === "coach" && !ways.has(s.id) && coach && !qualified(coach, lists.setup?.activities.find((a) => a.id === s.activity_id), s.club_id, s.on_date)) stop.set(s.id, `${coach.name} is not qualified for it.`);
      else if (hit) stop.set(s.id, `${hit.says}.`);
      else if (what !== "copy" && what !== "cancel" && !moved(s, to)) stop.set(s.id, "No change.");
    }
    return stop;
  }, [going, t, out, what, coach, lists, names, now, ways]);
  const ready = what === "coach" ? who !== "" : what === "room" ? room !== "" : what === "cancel" ? reason.trim() !== "" : offset !== 0 && Boolean(day), looks = ready || what === "cancel";
  const can = going.filter((g) => !stops.has(g.s.id) && !out.has(g.s.id)), people = what === "copy" ? 0 : can.reduce((n, g) => n + told(g.s, now), 0);
  const unseen = what !== "cancel" && can.some((g) => !loaded.has(dayOf(localOf(g.to.start)))), busy = saved !== undefined, n = many(its.length, "class", "classes");
  const today = dayOf(t.now_local);
  const heard = heardOf(what === "copy" || !ready ? [] : can.flatMap(({ s, to }) => {
    const others = to.staff.filter((id) => !s.staff.some((x) => x.instructor_id === id)).map((id) => ({ instructor_id: id, name: names.get(id) }));
    // Whoever stays on a class that only gets another coach has nothing to hear.
    return [...others, ...(what === "coach" && placeOf(s).start === to.start && placeOf(s).space_id === to.space_id ? s.staff.filter((x) => !to.staff.includes(x.instructor_id)) : s.staff)];
  }), lists.coaches);
  // One that was in the way keeps its place at the top once it has a way out.
  const onTop = (g: Going) => Number(stops.has(g.s.id) || ways.has(g.s.id));
  const target = (g: Going) => (what === "coach" ? names.get(who) : what === "room" ? lists.rooms.get(room) : `${nearDay(dayOf(localOf(g.to.start)), today)}, ${clock(g.to.start % 1440)}`);

  /** All that is saved at once is one set, so that each coach gets one message. */
  const send = async ({ s, to }: Going, hears: Pick<Schemas["SessionChange"], "tell_coaches" | "set">): Promise<Session | undefined> => {
    if (what === "cancel") { await each(s.id, (key) => ask(api.POST("/v1/schedule/sessions/{id}/cancel", { params: { path: { id: s.id } }, headers: key, body: { reason, ...hears } }))); return undefined; }
    if (what !== "copy") return changeSession(s, { ...bodyOf(s, to), ...hears });
    await each(s.id, (key) => ask(api.POST("/v1/schedule/sessions", { headers: key, body: {
      activity_id: s.activity_id, club_id: s.club_id, space_id: to.space_id, minutes: s.minutes, capacity: s.capacity, ...lists.rooms.around(s, to.space_id), waitlist_size: s.waitlist_size, title: s.title, note: s.note,
      staff: to.staff.map((id) => { const x = s.staff.find((w) => w.instructor_id === id); return { instructor_id: id, role: !x || x.role === "cover" ? "lead" : x.role, reason: x?.reason }; }), starts_local: localOf(to.start), publish: false,
    } })));
    return undefined;
  };
  const save = async () => {
    const after: { was: Session; now: Session }[] = [];
    const tells = heard.told.length > 0 && tell, setOf = () => { const id = crypto.randomUUID(); return (last: boolean) => (tells ? { tell_coaches: true, set: { id, more: !last } } : heard.told.length ? { tell_coaches: false } : {}); };
    const hears = setOf();
    setFailed(new Map());
    const bad = await inTurn(can, async (g) => { const made = await send(g, hears(g === can.at(-1))); if (made) after.push({ was: g.s, now: made }); }, setSaved);
    fresh(client);
    setSaved(undefined);
    const good = can.length - bad.size;
    if (good) toast(`${many(good, "class is", "classes are")} ${done[what]}.`, after.length ? async () => {
      let left = 0;
      const back = setOf();
      for (const x of after.toReversed()) { try { await changeSession(x.now, { ...undoing(x.now, x.was), ...back(x === after[0]) }); } catch { left++; } }
      fresh(client);
      if (left) throw new Error(`${many(left, "class", "classes")} could not be undone.`);
    } : undefined);
    if (bad.size) { setFailed(bad); setOut(new Set(its.filter((s) => !bad.has(s.id)).map((s) => s.id))); } else onDone();
  };
  if (its.length > MOST) return <Dialog title={titles[what](n)} onClose={onClose}><p>At most {MOST} classes can be changed at once. Choose fewer.</p><footer><Button onClick={onClose}>Close</Button></footer></Dialog>;
  return (
    <Dialog title={titles[what](n)} wide onClose={() => { if (!busy) onClose(); }}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy && ready && can.length) void save(); }}>
        {(what === "copy" || (what === "move" && by === undefined)) && <div className="two"><DateField label={its.length > 1 ? "First class on" : "Day"} value={day} onChange={setDay} /><Choose label="Time" value={later} onChange={(e) => setLater(e.target.value)}>{steps.map((m) => <option key={m} value={m}>{m === 0 ? "Same time" : `${Math.abs(m)} min ${m < 0 ? "earlier" : "later"}`}</option>)}</Choose></div>}
        {what === "coach" && <PickerField label="New coach" empty="Choose a coach" find={whoCould} value={who ? [who] : []} onChange={(ids) => setWho(ids[0] ?? "")} />}
        {what === "room" && <PickerField label="New room" empty="Choose a room" find={rooms} value={room ? [room] : []} onChange={(ids) => setRoom(ids[0] ?? "")} />}
        {what === "cancel" && <Field label="Reason" hint="People with a booking can read this." value={reason} onChange={(e) => setReason(e.target.value)} />}
        {failed.size > 0 && <Failed error={new Failure(`${many(failed.size, "class was", "classes were")} not changed. See the reason next to each one.`, 409)} />}
        {looks && <Effect title="Before you save">
          <p><b>{count(can.length)} of {n}</b> can be {done[what]}.{stops.size > 0 && ` ${count(stops.size)} cannot.`}</p>
          <p>{what === "copy" ? "Copies are not published, and nobody is booked in them." : people > 0 ? `${many(people, "person is", "people are")} booked or waiting. ${what === "cancel" ? "They lose their spots and will be told. Sessions used from a pack are returned." : "They keep their spots and will be told."}` : "Nobody is booked, so nobody is told."}</p>
          {unseen && <p>Some of the new days are not on the screen. Harbor checks them for conflicts as each class is saved.</p>}
        </Effect>}
        <div className="cal-many" tabIndex={0} role="region" aria-label="Classes"><table>
          <thead><tr><th scope="col">Class</th><th scope="col">Room</th><th scope="col">Now</th>{what !== "cancel" && <th scope="col">New</th>}<th scope="col">Booked</th></tr></thead>
          <tbody>{going.toSorted((a, b) => onTop(b) - onTop(a) || startOf(a.s) - startOf(b.s)).map((g) => {
            const other = ways.get(g.s.id), why = failed.get(g.s.id) ?? (looks ? stops.get(g.s.id) : undefined);
            return (
              <tr key={g.s.id}>
                <td><Tick label={g.s.name} checked={!out.has(g.s.id) && !stops.has(g.s.id)} disabled={busy || stops.has(g.s.id)} onChange={(e) => { const on = e.target.checked; setOut((was) => { const next = new Set(was); if (on) next.delete(g.s.id); else next.add(g.s.id); return next; }); }} /></td>
                <td>{g.s.space ?? "No room"}</td><td>{nearDay(dayOf(g.s.starts_local), today)}, {clockOf(g.s.starts_local)}</td>
                {what !== "cancel" && <td>{why ? <><Problem>{why}</Problem> {ready && startOf(g.s) > now && g.to.start > now && <WayOut g={g} going={going} t={t} lists={lists} names={names} onChoose={(p) => setWays((was) => new Map(was).set(g.s.id, { ...was.get(g.s.id), ...p }))} />}</> : ready ? [target(g), other?.space_id && lists.rooms.get(other.space_id), other?.staff && names.get(other.staff[0]!)].filter(Boolean).join(", ") : null}</td>}
                <td>{what === "cancel" && why ? <Problem>{why}</Problem> : <>{count(g.s.taken)}{g.s.waiting > 0 && `, ${g.s.waiting} waiting`}</>}</td>
              </tr>
            );
          })}</tbody>
        </table></div>
        <TellCoaches heard={heard} checked={tell} disabled={busy} onChange={setTell} />
        <footer><Button onClick={onClose} disabled={busy}>Cancel</Button><Button type="submit" kind="main" busy={busy} disabled={!ready || !can.length}>{busy ? `${saved + 1} of ${can.length}` : `${verbs[what]} ${many(can.length, "class", "classes")}`}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Another room or another coach for one that is in the way of something, where it stands. */
function WayOut({ g: { s, to }, going, t, lists, names, onChoose }: { g: Going; going: Going[]; t: Timetable; lists: Lists; names: Map<string, string>; onChoose: (p: Partial<Place>) => void }) {
  const [room, its] = useMemo(() => {
    const after = onceDone(t, going, lists.rooms, names), alone = (space: string | null) => ({ ...s, ...lists.rooms.around(s, space), staff: [] }), kind = lists.spaces.find((r) => r.id === s.space_id)?.kind;
    if (to.space_id && clash(after, alone(to.space_id), { ...to, staff: [] }, lists.rooms)) return [true, lists.spaces.filter((r) => r.state === "open" && !clash(after, alone(r.id), { ...to, staff: [], space_id: r.id }, lists.rooms)).sort((a, b) => Number(b.kind === kind) - Number(a.kind === kind)).map((r) => ({ id: r.id, name: r.name }))] as const;
    const at = localOf(to.start);
    return [false, couldTake({ ...s, starts_local: at, on_date: dayOf(at) }, after, useOf(after), lists.coaches, lists.setup?.activities.find((a) => a.id === s.activity_id)).filter((c) => !to.staff.includes(c.id)).map((c) => ({ id: c.id, name: c.name }))] as const;
  }, [s, to, going, t, lists.spaces, lists.coaches, lists.setup, lists.rooms, names]);
  if (!its.length) return null;
  return <PickerButton label={`${room ? "Another room" : "Another coach"} for ${s.name}`} words={room ? "Another room" : "Another coach"} look="button plain small" find={among(`way ${s.id} ${to.start} ${room}`, [...its])} value={[]} onChange={([id]) => { if (id) onChoose(room ? { space_id: id } : { staff: [id, ...to.staff.slice(1).filter((x) => x !== id)] }); }} />;
}
