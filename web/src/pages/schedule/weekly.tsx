import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { type Key, type Schemas } from "../../api";
import { useToday } from "../../club";
import { date, many } from "../../format";
import { Button, DateField, Dialog, Effect, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, SidePanel } from "../../ui";
import { ClassForm, Gaps } from "./class-form";
import { ask, loose, useChange, useInstructors, useLists, useOneClub, weekdays, wrong } from "./data";
import { heardOf, TellCoaches } from "./tell";
import { clock, minutesOf, sayTime, shift } from "./plan";
import "../schedule.css";

type Pattern = Schemas["Pattern"];
export const until = (at: string, minutes: number) => clock((minutesOf(`2030-01-01T${at}`) % 1440) + minutes);

/** The classes that come back every week, and the dates that could not be filled. */
export function Weekly() {
  const { club, id } = useOneClub();
  const lists = useLists(id);
  const q = useQuery({ queryKey: ["schedule", "patterns", id], enabled: id !== "", queryFn: () => ask(api.GET("/v1/schedule/patterns", { params: { query: { club_id: id } } })) });
  const [open, setOpen] = useState<string>();
  const [adding, setAdding] = useState(false);
  const rows = q.data ?? [], today = useToday(id);
  const shown = rows.find((p) => p.id === open);
  const gaps = rows.reduce((n, p) => n + p.gaps.length, 0);
  return (
    <Page title="Edit the usual week" about={q.data && rows.length > 0 && <>{many(rows.length, "class repeats", "classes repeat")} every week at {club?.name}.{gaps > 0 && ` ${many(gaps, "date needs", "dates need")} attention.`}</>} actions={<Button kind="main" onClick={() => setAdding(true)}>Add a weekly class</Button>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? <Empty title="No weekly classes yet" action={<Button onClick={() => setAdding(true)}>Add a weekly class</Button>}>Set the time of a class once, and Harbor adds it to the schedule every week.</Empty> : (
        <List label="Weekly classes" first="Class" rows={rows} id={(p) => p.id} name={(p) => p.name} sub={(p) => <>{lists.groups.get(p.group_id)}{(p.starts_on > today || p.ends_on) && <span className="on-phone">{p.starts_on > today ? `From ${date(p.starts_on)}` : `Until ${date(p.ends_on!)}`}</span>}<span className="on-phone">{p.space ?? "No room"}</span></>} open={(p) => setOpen(p.id)} current={open} columns={[
          { name: "When", phone: true, cell: (p) => <><span className="wraps">{weekdays(p.weekdays)}</span><small>{sayTime(p.at_time)} to {until(p.at_time, p.minutes)}</small></> },
          { name: "Coach", cell: (p) => (p.staff.length ? p.staff.map((s) => s.name).join(", ") : p.needs_coach && <Problem>No coach</Problem>) },
          { name: "Room", cell: (p) => p.space ?? "No room" },
          { name: "Runs", cell: (p) => <>{p.starts_on > today ? `From ${date(p.starts_on)}` : p.ends_on ? `Until ${date(p.ends_on)}` : "No end"}{p.starts_on > today && p.ends_on && <small>Until {date(p.ends_on)}</small>}{p.gaps.length > 0 && <small><Problem>{many(p.gaps.length, "date", "dates")} to look at</Problem></small>}</> },
        ]} />
      )}
      {shown && <PatternPanel key={shown.id} p={shown} onClose={() => setOpen(undefined)} />}
      {adding && club && <ClassForm club={id} weekly start={{ local: `${today}T18:00` }} onClose={() => setAdding(false)} />}
    </Page>
  );
}

function PatternPanel({ p, onClose }: { p: Pattern; onClose: () => void }) {
  const [ending, setEnding] = useState(false), today = useToday(p.club_id);
  return (
    <SidePanel title={p.name} about={`${weekdays(p.weekdays)}, ${sayTime(p.at_time)} to ${until(p.at_time, p.minutes)}`} onClose={onClose} foot={p.makes && <><Button onClick={() => setEnding(true)}>End weekly class</Button><LinkButton kind="main" to={`/schedule?day=${p.starts_on > today ? p.starts_on : today}&view=week`}>Open in the calendar</LinkButton></>}>
      <Facts rows={[
        ["Coach", p.staff.length ? p.staff.map((s) => s.name).join(", ") : p.needs_coach && <Problem>No coach</Problem>], ["Room", p.space ?? "No room"], ["Places", p.capacity],
        ["Runs", `From ${date(p.starts_on)}${p.ends_on ? ` to ${date(p.ends_on)}` : ", no end"}`],
        ["Planned until", p.made_through && date(p.made_through)],
        p.makes ? ["New weeks are published", p.publishes ? "Right away" : "When you publish them"] : ["New weeks", "Come from the other system"],
      ]} />
      <div className="after-facts"><Gaps gaps={p.gaps} /></div>
      {p.makes && <p className="hint">To change the time, room or coach, open one of its classes in the calendar and choose This one and all that follow.</p>}
      {ending && <EndForm p={p} onClose={() => setEnding(false)} onDone={onClose} />}
    </SidePanel>
  );
}

function EndForm({ p, onClose, onDone }: { p: Pattern; onClose: () => void; onDone: () => void }) {
  const [last, setLast] = useState<string | null>(shift(useToday(p.club_id), 7));
  const [reason, setReason] = useState(""), [tell, setTell] = useState(true);
  const coaches = useInstructors().data ?? [];
  const send = (dry: boolean, key?: Key) => ask(api.POST("/v1/schedule/patterns/{id}/end", { params: { path: { id: p.id } }, headers: key, body: { last_day: last!, reason: reason || "Ended", dry_run: dry, ...(!dry && heard.told.length ? { tell_coaches: tell } : {}) } }));
  const look = useQuery({ queryKey: ["schedule", "pattern-end", p.id, p.version, last], enabled: Boolean(last), queryFn: () => send(true), retry: false });
  const heard = heardOf(look.data?.cancelled ? p.staff : [], coaches);
  const save = useChange((_: void, key) => send(false, key), (r) => { onClose(); onDone(); return `${p.name} ends. ${many(r.cancelled, "class is", "classes are")} cancelled.`; });
  return (
    <Dialog title={`End ${p.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error ?? look.error, "last_day", "reason") && <Failed error={save.error ?? look.error} />}
        <DateField label="Last day" value={last} onChange={setLast} error={wrong(save.error ?? look.error, "last_day")} />
        <Field label="Reason" hint="People with a booking can read this." value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        {look.data && <Effect><p>{look.data.cancelled ? `${many(look.data.cancelled, "class", "classes")} after that day ${look.data.cancelled === 1 ? "is" : "are"} cancelled${look.data.booked ? `, with ${many(look.data.booked, "booking")} in them` : ""}.` : "No class is cancelled."}</p></Effect>}
        <TellCoaches heard={heard} checked={tell} onChange={setTell} />
        <footer><Button onClick={onClose}>Keep it</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!last || !reason.trim()}>End weekly class</Button></footer>
      </form>
    </Dialog>
  );
}
