import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { onceFor } from "../../api";
import { count, many } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, DateField, Dialog, Empty, Failed, Field, Icon, Loading, Menu, Panel, PickerField, Problem, Tick, toast } from "../../ui";
import { ask, daySpan, fresh, longDay, loose, shortDay, useInstructors, useSetup, wrong } from "./data";
import { dayOf, span } from "./plan";
import { type Choice, nobody, others, type Row, suggested, useSettle, whyOf } from "./settle";
import { TellCoaches } from "./tell";
import "./calendar/calendar.css";

const words = (c: Choice) => (c.do === "assign" ? c.name : c.do === "ask" ? "Ask who is free" : c.do === "cancel" ? "Cancel the class" : "Leave it open");

/** Somebody cannot teach: when, which classes that leaves, and what happens with each of them. */
export function AwayPanel({ coach, day, onClose }: { coach: { id: string; name: string }; /** The first day to begin with. */ day: string; onClose: () => void }) {
  const client = useQueryClient(), coaches = useInstructors().data ?? [], setup = useSetup().data;
  const [first, setFirst] = useState<string | null>(day), [last, setLast] = useState<string | null>(day), [hours, setHours] = useState(false), [from, setFrom] = useState("09:00"), [to, setTo] = useState("17:00"), [reason, setReason] = useState("");
  const each = useKeptEach(), [left, setLeft] = useState<Row[]>(), [saving, setSaving] = useState(false), [error, setError] = useState<unknown>(), [other, setOther] = useState<Row>();
  const times = hours ? { from_time: from, to_time: to } : {}, good = Boolean(first && last && last >= first && (!hours || (from && to && (first !== last || from < to))));
  const q = useQuery({
    queryKey: ["schedule", "away", coach.id, first, last, hours && from, hours && to], enabled: good && !left && !saving, placeholderData: keepPreviousData,
    queryFn: () => ask(api.GET("/v1/instructors/{id}/away/preview", { params: { path: { id: coach.id }, query: { first_day: first!, last_day: last!, ...times } } })),
  });
  const s = useSettle(suggested, coaches), its = left ?? (good ? q.data?.classes : undefined) ?? [], going = s.going(its), open = its.length - going.length, cancels = going.some((r) => s.choice(r).do === "cancel"), people = going.filter((r) => s.choice(r).do !== "ask").reduce((n, r) => n + r.people, 0);
  const busy = saving || s.busy, fixed = busy || s.stuck, ready = left ? going.length > 0 || s.stuck : good && q.data !== undefined && !q.isPlaceholderData;
  const save = async () => {
    setSaving(true); setError(undefined);
    let made: string | undefined;
    try {
      // The absence comes first. It holds also when a class cannot be settled.
      if (!left) { made = (await each(coach.id, (key) => ask(api.POST("/v1/instructors/{id}/away", { params: { path: { id: coach.id } }, headers: key, body: { first_day: first!, last_day: last!, ...times, reason: reason || null } })))).away.id; setLeft(its); }
    } catch (e) { setError(e); setSaving(false); return; }
    const away = made;
    if (away && !going.length) {
      fresh(client);
      toast(`${coach.name} is marked as away.${its.length ? ` ${many(its.length, "class needs", "classes need")} someone else.` : ""}`, async () => { await ask(api.POST("/v1/instructor-away/{id}/end", { params: { path: { id: away } }, headers: onceFor(away, 1) })); fresh(client); });
      return onClose();
    }
    const now = await s.save(its);
    setSaving(false);
    if (now.done.length) toast(`${away ? `${coach.name} is marked as away. ` : ""}${many(now.done.length, "class is", "classes are")} settled.`);
    if (now.all) return onClose();
    setLeft(its.filter((r) => !now.done.includes(r)));
  };
  return (
    <Panel title={left ? `Classes of ${coach.name}` : `${coach.name} is away`} about={left ? `Marked as away. ${many(left.length, "class", "classes")} left` : first && last && good ? first === last ? longDay(first) : daySpan(first, last) : undefined} onClose={() => { if (!busy) onClose(); }}
      foot={<><Button kind="main" busy={busy} disabled={!ready || (cancels && !s.reason.trim())} onClick={() => void save()}>{s.busy ? s.words : s.stuck ? "Send again" : left ? `Settle ${many(going.length, "class", "classes")}` : going.length ? `Mark as away and settle ${count(going.length)}` : "Mark as away"}</Button>{open > 0 && <span className="quiet">{count(open)} without a coach</span>}</>}>
      <div className="away-form">
        {loose(error, "first_day", "last_day", "from_time", "to_time", "reason") ? <Failed error={error} /> : s.error ? <Failed error={s.error} /> : null}
        {!left && <>
          <div className="two"><DateField label="First day" value={first} error={wrong(error, "first_day")} onChange={(d) => { setFirst(d); if (d && (!last || last < d)) setLast(d); }} /><DateField label="Last day" value={last} error={wrong(error, "last_day")} min={first ?? undefined} onChange={setLast} /></div>
          <Tick label="Only part of the time" checked={hours} onChange={(e) => setHours(e.target.checked)} />
          {hours && <div className="two"><Field label={first && first !== last ? `From, on ${shortDay(first)}` : "From"} type="time" step={900} value={from} error={wrong(error, "from_time")} onChange={(e) => setFrom(e.target.value)} /><Field label={last && first !== last ? `Until, on ${shortDay(last)}` : "Until"} type="time" step={900} value={to} error={wrong(error, "to_time")} onChange={(e) => setTo(e.target.value)} /></div>}
          <Field label="Reason" optional hint="Seen by the coach and the schedule team." value={reason} error={wrong(error, "reason")} onChange={(e) => setReason(e.target.value)} />
        </>}
        {q.error && !left ? <Failed error={q.error} again={() => q.refetch()} /> : good && !left && !q.data ? <Loading rows={4} /> : null}
      </div>
      {q.data && good && !left && !its.length && <Empty title="No classes then" />}
      {its.length > 0 && <div className="cal-cover">
        {cancels && <Field label="Why classes are cancelled" hint="Members read it." value={s.reason} disabled={fixed} onChange={(e) => s.setReason(e.target.value)} />}
        {people > 0 && <Tick label={`Tell the ${many(people, "member", "members")} booked or waiting`} checked={s.tell} disabled={fixed} onChange={(e) => s.setTell(e.target.checked)} />}
        <TellCoaches heard={s.heard(its)} checked={s.tellCoaches} disabled={fixed} onChange={s.setTellCoaches} />
        <h3>{many(its.length, "class needs", "classes need")} someone else</h3>
        <ul>{its.map((r) => {
          const c = s.choice(r), also = s.twice(r, its), about = c.do === "assign" ? r.coaches.find((x) => x.id === c.id) : undefined, why = s.failed.get(r.session_id) ?? r.problem ?? (also ? `${words(c)} teaches ${also.name} then.` : undefined);
          return (
            <li key={r.session_id}>
              <b>{r.name}</b><p>{longDay(dayOf(r.starts_local))}, {span(r)}, {r.space ?? "No room"}, {count(r.booked)} booked</p>
              {r.can && <div className="away-choice">{fixed ? <b>{words(c)}</b> : <>
                <Menu label={`What happens with ${r.name}: ${words(c)}`} words={<>{words(c)}<Icon name="down" size={16} /></>} look="button plain small" end={false} items={[
                  ...(r.only_ask ? [] : r.coaches.map((x) => ({ name: x.name, note: whyOf(x, r), on: c.do === "assign" && c.id === x.id, do: () => s.choose(r, { do: "assign", id: x.id, name: x.name }) }))),
                  ...(r.only_ask ? [] : [{ name: "Another coach", do: () => setOther(r) }]),
                  ...(nobody(r) || r.cover_id ? [] : [{ name: "Ask who is free", note: "They see it under My day", line: true, on: c.do === "ask", do: () => s.choose(r, { do: "ask" }) }]),
                  ...(r.only_ask ? [] : [{ name: "Cancel the class", line: nobody(r) || Boolean(r.cover_id), on: c.do === "cancel", do: () => s.choose(r, { do: "cancel" }) }]), { name: "Leave it open", on: c.do === "leave", do: () => s.choose(r, { do: "leave" }) },
                ]} />
              </>}</div>}
              {why ? <Problem>{why}</Problem> : about ? <p>{whyOf(about, r)}</p> : nobody(r) && c.do === "leave" ? <p>Nobody qualified is free.</p> : null}
            </li>
          );
        })}</ul>
      </div>}
      {other && <Dialog title={`A coach for ${other.name}`} onClose={() => setOther(undefined)}><PickerField label="Coach" empty="Choose a coach" find={others(other, coaches, setup)} value={[]} onChange={(_, found) => { if (found[0]) { s.choose(other, { do: "assign", id: found[0].id, name: found[0].name }); setOther(undefined); } }} /></Dialog>}
      {!left && good && (q.data?.elsewhere ?? 0) > 0 && <p className="cal-cover-says">{many(q.data!.elsewhere, "more class", "more classes")} at clubs you cannot see.</p>}
    </Panel>
  );
}
