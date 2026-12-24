import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import api, { once } from "../../../api";
import { count, many } from "../../../format";
import { among, type Found } from "../../../lists";
import { Button, Dialog, Effect, Empty, Failed, Panel, PickerButton, Problem, Tick, toast } from "../../../ui";
import { ask, changeSession, fresh, type Instructor, longDay, type Setup, useChange } from "../data";
import { clockOf, dayOf, endOf, minutesOf, type Session, span, startOf, type Timetable } from "../plan";
import { couldTake, inTurn, nearDay, told, useOf } from "./plans";

type Who = { id: string; name: string; why: string };
type Open = { s: Session; /** The request that is open, and who cannot teach. */ cover?: { id: string; name: string }; /** Best first. */ list: Who[]; told: number };

const give = ({ s, cover }: Open, who: Who, key = once()) => cover
  ? ask(api.POST("/v1/cover/{id}/take", { params: { path: { id: cover.id } }, headers: key, body: { instructor_id: who.id } })).then(() => undefined)
  : changeSession(s, { staff: [{ instructor_id: who.id, role: "lead" }] }, key);
const found = (list: Who[]): Found[] => list.map((w) => ({ id: w.id, name: w.name, detail: w.why }));

/** Every class ahead that has nobody to teach it, with those who could. */
export function CoverPanel({ club, title, sessions, timetable: t, coaches, setup, writes, onOpen, onClose }: { club: string; title: string; sessions: Session[]; timetable: Timetable; coaches: Instructor[]; setup?: Setup; writes: boolean; onOpen: (s: Session) => void; onClose: () => void }) {
  const now = minutesOf(t.now_local), [all, setAll] = useState(false);
  const asked = useQuery({ queryKey: ["schedule", "covers", club], queryFn: () => ask(api.GET("/v1/cover", { params: { query: { club_id: club } } })) });
  const open = useMemo<Open[]>(() => {
    const its = sessions.filter((s) => s.state !== "cancelled" && startOf(s) > now && ((s.needs_coach && !s.staff.length) || s.staff.some((x) => x.cover_id))).toSorted((a, b) => startOf(a) - startOf(b)), used = useOf(t);
    return its.map((s) => {
      const cover = s.staff.find((x) => x.cover_id), request = asked.data?.find((c) => c.id === cover?.cover_id);
      const could = couldTake(s, t, used, coaches, setup?.activities.find((a) => a.id === s.activity_id)).filter((c) => !request || request.candidates.some((x) => x.id === c.id));
      // Whoever is proposed here is not proposed for another class at the same time.
      if (could[0]) used.set(could[0].id, [...(used.get(could[0].id) ?? []), { from: startOf(s), to: endOf(s) }]);
      return { s, cover: cover && { id: cover.cover_id!, name: cover.name }, list: could.map((c) => ({ id: c.id, name: c.name, why: reasons(c, s, t) })), told: told(s, now) };
    });
  }, [sessions, t, now, coaches, setup, asked.data]);
  const days = [...new Set(open.map((o) => dayOf(o.s.starts_local)))], can = open.filter((o) => o.list.length);
  return (
    <Panel title="Classes without a coach" about={`${title}, ${many(open.length, "class", "classes")}`} onClose={onClose} foot={writes && can.length > 1 && <Button onClick={() => setAll(true)}>Give all {count(can.length)} to the first suggestion</Button>}>
      {asked.error && <Failed error={asked.error} again={() => asked.refetch()} />}
      {!open.length && <Empty title="Every class has its coach" />}
      {writes && open.some((o) => o.told > 0) && <p className="cal-cover-says">Booked members are told who teaches.</p>}
      <div className="cal-cover">{days.map((d) => (
        <section key={d} aria-label={longDay(d)}><h3>{longDay(d)}</h3><ul>{open.filter((o) => dayOf(o.s.starts_local) === d).map((o) => <OneClass key={o.s.id} o={o} writes={writes} onOpen={() => onOpen(o.s)} />)}</ul></section>
      ))}</div>
      {all && <GiveAll open={open} today={dayOf(t.now_local)} onClose={() => setAll(false)} />}
    </Panel>
  );
}

/** Why somebody is proposed, in a few words. */
function reasons(c: Instructor, s: Session, t: Timetable) {
  const its = t.sessions.filter((x) => x.state !== "cancelled" && x.staff.some((w) => w.instructor_id === c.id)), same = its.filter((x) => x.activity_id === s.activity_id).length, that = its.filter((x) => x.on_date === s.on_date).length;
  return ["Free", same > 0 && `teaches it ${same === 1 ? "once" : same === 2 ? "twice" : `${same} times`} this week`, that > 0 ? "here that day" : "no class that day"].filter(Boolean).join(", ");
}

function OneClass({ o, writes, onOpen }: { o: Open; writes: boolean; onOpen: () => void }) {
  const { s, cover, list } = o, first = list[0];
  const send = useChange((who: Who, key) => give(o, who, key), (now, who) => ({ says: `${who.name} teaches ${s.name}.`, undo: now && (async () => { await changeSession(now, { staff: [] }); }) }));
  return (
    <li>
      <button type="button" className="link" onClick={onOpen}>{s.name}</button>
      <p>{span(s)}, {s.space ?? "No room"}, {count(s.taken)} booked</p>
      <p className="cal-cover-why">{cover ? `${cover.name} cannot teach.` : "No coach."}{!first && " Nobody qualified is free."}</p>
      {send.error && <Failed error={send.error} />}
      {first && <div className="cal-cover-who">
        <p><b>{first.name}</b><span>{first.why}</span></p>
        {writes && <Button small busy={send.isPending} aria-label={`Give ${s.name} to ${first.name}`} onClick={() => send.mutate(first)}>Give</Button>}
        {writes && list.length > 1 && <PickerButton label={`Another coach for ${s.name}`} words="Others" look="button plain small" find={among(`cover ${s.id}`, found(list.slice(1)))} value={[]} onChange={(ids) => { const who = list.find((w) => w.id === ids[0]); if (who) send.mutate(who); }} />}
      </div>}
    </li>
  );
}

/** All of them in one step, looked at first. */
function GiveAll({ open, today, onClose }: { open: Open[]; today: string; onClose: () => void }) {
  const client = useQueryClient(), [out, setOut] = useState(new Set<string>()), [other, setOther] = useState(new Map<string, string>()), [saved, setSaved] = useState<number>(), [failed, setFailed] = useState(new Map<string, string>());
  // The list stays as it was looked at while the calendar behind it changes.
  const [its, setIts] = useState(open);
  const who = (o: Open) => o.list.find((w) => w.id === other.get(o.s.id)) ?? o.list[0];
  const ticked = its.filter((o) => who(o) && !out.has(o.s.id));
  const twice = (o: Open) => ticked.find((x) => x !== o && who(x)!.id === who(o)?.id && startOf(x.s) < endOf(o.s) && endOf(x.s) > startOf(o.s));
  const can = ticked.filter((o) => !twice(o)), people = can.reduce((n, o) => n + o.told, 0), busy = saved !== undefined;
  const save = async () => {
    const after: Session[] = [], bad = await inTurn(can, async (o) => { const made = await give(o, who(o)!); if (made) after.push(made); }, setSaved);
    fresh(client);
    setSaved(undefined);
    const good = can.length - bad.size;
    // A request that was taken cannot be opened again, so undo is only for classes that had nobody.
    if (good) toast(`${many(good, "class has", "classes have")} a coach.`, after.length === good ? async () => { for (const s of after) await changeSession(s, { staff: [] }); fresh(client); } : undefined);
    if (!bad.size) return onClose();
    setIts(its.filter((o) => bad.has(o.s.id)));
    setFailed(bad);
  };
  const row = (o: Open): ReactNode => {
    const w = who(o), also = !out.has(o.s.id) && w && twice(o), why = failed.get(o.s.id) ?? (w ? also ? `Teaches ${also.s.name} then.` : undefined : "Nobody qualified is free.");
    return (
      <tr key={o.s.id}>
        <td><Tick label={o.s.name} checked={Boolean(w) && !out.has(o.s.id)} disabled={busy || !w} onChange={(e) => { const on = e.target.checked; setOut((was) => { const next = new Set(was); if (on) next.delete(o.s.id); else next.add(o.s.id); return next; }); }} /></td>
        <td>{nearDay(dayOf(o.s.starts_local), today)}, {clockOf(o.s.starts_local)}</td>
        <td>{o.s.space ?? "No room"}</td>
        <td>{w && <PickerButton label={`Coach for ${o.s.name}`} words={w.name} look="button plain small" find={among(`all ${o.s.id}`, found(o.list))} value={[w.id]} onChange={(ids) => setOther((was) => new Map(was).set(o.s.id, ids[0]!))} />} {why ? <Problem>{why}</Problem> : <span className="quiet">{w!.why}</span>}</td>
        <td>{count(o.s.taken)}</td>
      </tr>
    );
  };
  const wrong = (o: Open) => Number(failed.has(o.s.id) || !who(o));
  return (
    <Dialog title={`A coach for ${many(its.length, "class", "classes")}`} wide onClose={() => { if (!busy) onClose(); }}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy && can.length) void save(); }}>
        {failed.size > 0 && <Failed error={new Error(`${many(failed.size, "class has", "classes have")} no coach yet. The others are saved.`)} />}
        <Effect title="Before you save"><p><b>{count(can.length)} of {many(its.length, "class", "classes")}</b> {can.length === 1 ? "gets" : "get"} a coach.</p><p>{people > 0 ? `${many(people, "member is", "members are")} told who teaches.` : "Nobody is booked, so nobody is told."}</p></Effect>
        <div className="cal-many" tabIndex={0} role="region" aria-label="Classes"><table>
          <thead><tr><th scope="col">Class</th><th scope="col">When</th><th scope="col">Room</th><th scope="col">Coach</th><th scope="col">Booked</th></tr></thead>
          <tbody>{its.toSorted((a, b) => wrong(b) - wrong(a)).map(row)}</tbody>
        </table></div>
        <footer><Button onClick={onClose} disabled={busy}>Leave them</Button><Button type="submit" kind="main" busy={busy} disabled={!can.length}>{busy ? `${saved + 1} of ${can.length}` : `Give ${many(can.length, "class", "classes")}`}</Button></footer>
      </form>
    </Dialog>
  );
}
