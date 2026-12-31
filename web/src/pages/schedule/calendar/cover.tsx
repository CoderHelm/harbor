import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import api, { Failure } from "../../../api";
import { count, many } from "../../../format";
import { Button, Dialog, Effect, Empty, Failed, Loading, Panel, PickerButton, Problem, Tick, toast } from "../../../ui";
import { ask, type Instructor, longDay, type Setup, useChange } from "../data";
import { clockOf, dayOf, type Session, span } from "../plan";
import { give, missing, nobody, others, type Row, suggested, useSettle, whyOf } from "../settle";
import { TellCoaches } from "../tell";
import { nearDay } from "./plans";

/** Every class ahead that has nobody to teach it, with those who could. */
export function CoverPanel({ club, title, from, to, sessions, today, coaches, setup, writes, onOpen, onClose }: { club: string; title: string; from: string; to: string; /** Those the calendar shows. */ sessions: Session[]; today: string; coaches: Instructor[]; setup?: Setup; writes: boolean; onOpen: (id: string) => void; onClose: () => void }) {
  const [all, setAll] = useState(false), [tell, setTell] = useState(true), ahead = to >= today;
  const q = useQuery({ queryKey: ["schedule", "uncovered", club, from, to], enabled: ahead, queryFn: () => ask(api.GET("/v1/schedule/uncovered", { params: { query: { club_id: club, from: from < today ? today : from, to } } })) });
  const shown = new Set(sessions.map((s) => s.id)), open = (q.data?.classes ?? []).filter((r) => shown.has(r.session_id));
  const days = [...new Set(open.map((r) => dayOf(r.starts_local)))], may = open.filter((r) => r.can && !r.only_ask), can = may.filter((r) => r.coaches.length);
  const absent = may.flatMap((r) => r.absent), not = [...new Set(absent.filter((x) => !x.signs_in).map((x) => x.name))];
  return (
    <Panel title="Classes without a coach" about={q.data ? `${title}, ${many(open.length, "class", "classes")}` : title} onClose={onClose} foot={writes && can.length > 1 && <Button onClick={() => setAll(true)}>Give all {count(can.length)} to the first suggestion</Button>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : ahead && !q.data ? <Loading rows={8} /> : !open.length && <Empty title="Every class has its coach" />}
      {writes && open.some((r) => r.people > 0) && <p className="cal-cover-says">Booked members are told who teaches.</p>}
      {writes && may.length > 0 && <TellCoaches heard={{ told: ["The new coach", ...(absent.some((x) => x.signs_in) ? ["the one who can't teach"] : [])], not }} checked={tell} onChange={setTell} />}
      <div className="cal-cover">{days.map((d) => (
        <section key={d} aria-label={longDay(d)}><h3>{longDay(d)}</h3><ul>{open.filter((r) => dayOf(r.starts_local) === d).map((r) => <OneClass key={r.session_id} r={r} coaches={coaches} setup={setup} writes={writes} tell={tell} onOpen={() => onOpen(r.session_id)} />)}</ul></section>
      ))}</div>
      {all && <GiveAll rows={open} coaches={coaches} setup={setup} today={today} tell={tell} onClose={() => setAll(false)} />}
    </Panel>
  );
}

function OneClass({ r, coaches, setup, writes, tell, onOpen }: { r: Row; coaches: Instructor[]; setup?: Setup; writes: boolean; tell: boolean; onOpen: () => void }) {
  const first = r.coaches[0], may = writes && r.can && !r.only_ask;
  const send = useChange((who: { id: string; name: string }, key) => give(r, who, tell, key), (made) => made);
  return (
    <li>
      <button type="button" className="link" onClick={onOpen}>{r.name}</button>
      <p>{span(r)}, {r.space ?? "No room"}, {count(r.booked)} booked</p>
      <p className="cal-cover-why">{missing(r)}{nobody(r) && " Nobody qualified is free."}{r.asked.length > 0 && ` Asked: ${r.asked.map((x) => x.name).join(", ")}.`}</p>
      {r.problem && <p className="cal-cover-why">{r.problem}</p>}
      {send.error && <Failed error={send.error} />}
      {(first || may) && <div className="cal-cover-who">
        <p>{first && <><b>{first.name}</b><span>{whyOf(first, r)}</span></>}</p>
        {may && first && <Button small busy={send.isPending} aria-label={`Give ${r.name} to ${first.name}`} onClick={() => send.mutate(first)}>Give</Button>}
        {may && <PickerButton label={`Another coach for ${r.name}`} words="Others" look="button plain small" find={others(r, coaches, setup)} value={[]} onChange={(_, found) => { if (found[0]) send.mutate(found[0]); }} />}
      </div>}
    </li>
  );
}

/** All of them in one step, looked at first. */
function GiveAll({ rows, coaches, setup, today, tell, onClose }: { rows: Row[]; coaches: Instructor[]; setup?: Setup; today: string; tell: boolean; onClose: () => void }) {
  // The list stays as it was looked at while the calendar behind it changes.
  const [its, setIts] = useState(rows), s = useSettle((r) => (r.only_ask ? { do: "leave" } : suggested(r)), coaches, tell), can = s.going(its), people = can.reduce((n, r) => n + r.people, 0), fixed = s.busy || s.stuck;
  const save = async () => {
    const made = await s.save(its);
    if (made.done.length) toast(`${many(made.done.length, "class has", "classes have")} a coach.`, made.undo);
    if (made.all) return onClose();
    setIts(its.filter((r) => !made.done.includes(r)));
  };
  const row = (r: Row): ReactNode => {
    const c = s.choice(r), who = c.do === "assign" ? c : undefined, also = s.twice(r, its), about = r.coaches.find((x) => x.id === who?.id), why = s.failed.get(r.session_id) ?? r.problem ?? (also ? `Teaches ${also.name} then.` : nobody(r) && !who ? "Nobody qualified is free." : undefined);
    return (
      <tr key={r.session_id}>
        <td><Tick label={r.name} checked={Boolean(who)} disabled={fixed || !r.can || (!who && !r.coaches.length)} onChange={(e) => s.choose(r, e.target.checked ? suggested(r) : { do: "leave" })} /></td>
        <td>{nearDay(dayOf(r.starts_local), today)}, {clockOf(r.starts_local)}</td>
        <td>{r.space ?? "No room"}</td>
        <td>{fixed ? who?.name : r.can && !r.only_ask && <PickerButton label={`Coach for ${r.name}`} words={who?.name ?? "Choose"} look="button plain small" find={others(r, coaches, setup)} value={who ? [who.id] : []} onChange={(_, found) => { if (found[0]) s.choose(r, { do: "assign", id: found[0].id, name: found[0].name }); }} />} {why ? <Problem>{why}</Problem> : about && <span className="quiet">{whyOf(about, r)}</span>}</td>
        <td>{count(r.booked)}</td>
      </tr>
    );
  };
  const wrong = (r: Row) => Number(s.failed.has(r.session_id) || !r.can || nobody(r));
  return (
    <Dialog title={`A coach for ${many(its.length, "class", "classes")}`} wide onClose={() => { if (!s.busy) onClose(); }}>
      <form onSubmit={(e) => { e.preventDefault(); if (!s.busy && (can.length || s.stuck)) void save(); }}>
        {s.error ? <Failed error={s.error} /> : s.failed.size > 0 && <Failed error={new Failure(`${many(s.failed.size, "class was", "classes were")} left as before. Each says why.`, 409)} />}
        <Effect title="Before you save"><p><b>{count(can.length)} of {many(its.length, "class", "classes")}</b> {can.length === 1 ? "gets" : "get"} a coach.</p>{people === 0 && <p>Nobody is booked, so nobody is told.</p>}</Effect>
        {people > 0 && <Tick label={`Tell the ${many(people, "member", "members")} booked or waiting who teaches`} checked={s.tell} disabled={fixed} onChange={(e) => s.setTell(e.target.checked)} />}
        <TellCoaches heard={s.heard(its)} checked={s.tellCoaches} disabled={fixed} onChange={s.setTellCoaches} />
        <div className="cal-many" tabIndex={0} role="region" aria-label="Classes"><table>
          <thead><tr><th scope="col">Class</th><th scope="col">When</th><th scope="col">Room</th><th scope="col">Coach</th><th scope="col">Booked</th></tr></thead>
          <tbody>{its.toSorted((a, b) => wrong(b) - wrong(a)).map(row)}</tbody>
        </table></div>
        <footer><Button onClick={onClose} disabled={s.busy}>{s.stuck ? "Close" : "Leave them"}</Button><Button type="submit" kind="main" busy={s.busy} disabled={!can.length && !s.stuck}>{s.busy ? s.words : s.stuck ? "Send again" : `Give ${many(can.length, "class", "classes")}`}</Button></footer>
      </form>
    </Dialog>
  );
}
