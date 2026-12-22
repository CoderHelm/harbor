import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { type Schemas } from "../../api";
import { date, many, today as todayHere } from "../../format";
import { Button, DateField, Dialog, Effect, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, SidePanel } from "../../ui";
import { ClassForm, Gaps } from "./class-form";
import { ask, loose, useChange, useLists, useOneClub, weekdays, wrong } from "./data";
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
  const rows = q.data ?? [], today = todayHere();
  const shown = rows.find((p) => p.id === open);
  const gaps = rows.reduce((n, p) => n + p.gaps.length, 0);
  return (
    <Page title="Weekly classes" about={q.data && rows.length > 0 && <>{many(rows.length, "class comes", "classes come")} back every week at {club?.name}.{gaps > 0 && ` ${many(gaps, "date needs", "dates need")} a look.`}</>} actions={<Button kind="main" onClick={() => setAdding(true)}>Add a weekly class</Button>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? <Empty title="Nothing comes back every week yet" action={<Button onClick={() => setAdding(true)}>Add a weekly class</Button>}>Say once when a class takes place, and Harbor adds it to the schedule each week.</Empty> : (
        <List label="Weekly classes" first="Class" rows={rows} id={(p) => p.id} name={(p) => p.name} sub={(p) => <>{lists.groups.get(p.group_id)}{(p.starts_on > today || p.ends_on) && <span className="on-phone">{p.starts_on > today ? `From ${date(p.starts_on)}` : `Until ${date(p.ends_on!)}`}</span>}<span className="on-phone">{p.space ?? "No room"}</span></>} open={(p) => setOpen(p.id)} current={open} columns={[
          { name: "When", phone: true, cell: (p) => <><span className="wraps">{weekdays(p.weekdays)}</span><small>{sayTime(p.at_time)} to {until(p.at_time, p.minutes)}</small></> },
          { name: "Coach", cell: (p) => (p.staff.length ? p.staff.map((s) => s.name).join(", ") : p.needs_coach && <Problem>No coach</Problem>) },
          { name: "Room", cell: (p) => p.space ?? "No room" },
          { name: "Runs", cell: (p) => <>{p.starts_on > today ? `From ${date(p.starts_on)}` : p.ends_on ? `Until ${date(p.ends_on)}` : "No end"}{p.starts_on > today && p.ends_on && <small>Until {date(p.ends_on)}</small>}{p.gaps.length > 0 && <small><Problem>{many(p.gaps.length, "date", "dates")} to look at</Problem></small>}</> },
        ]} />
      )}
      {shown && <PatternPanel key={shown.id} p={shown} onClose={() => setOpen(undefined)} />}
      {adding && club && <ClassForm club={id} weekly start={{ local: `${new Date().toISOString().slice(0, 10)}T18:00` }} onClose={() => setAdding(false)} />}
    </Page>
  );
}

function PatternPanel({ p, onClose }: { p: Pattern; onClose: () => void }) {
  const [ending, setEnding] = useState(false);
  return (
    <SidePanel title={p.name} about={`${weekdays(p.weekdays)}, ${sayTime(p.at_time)} to ${until(p.at_time, p.minutes)}`} onClose={onClose} foot={p.makes && <><Button onClick={() => setEnding(true)}>End it</Button><LinkButton kind="main" to={`/schedule?day=${p.starts_on > new Date().toISOString().slice(0, 10) ? p.starts_on : new Date().toISOString().slice(0, 10)}&view=week`}>See the week</LinkButton></>}>
      <Facts rows={[
        ["Coach", p.staff.length ? p.staff.map((s) => s.name).join(", ") : p.needs_coach && <Problem>No coach</Problem>], ["Room", p.space ?? "No room"], ["Places", p.capacity],
        ["Runs", `From ${date(p.starts_on)}${p.ends_on ? ` to ${date(p.ends_on)}` : ", no end"}`],
        ["Made through", p.made_through && date(p.made_through)],
        ["New weeks", !p.makes ? "Come from the other system" : p.publishes ? "People see them at once" : "Wait until you publish them"],
      ]} />
      <div className="after-facts"><Gaps gaps={p.gaps} /></div>
      {p.makes && <p className="hint">To change the time, the room or the coach, open one of its classes in the timetable and choose all that follow.</p>}
      {ending && <EndForm p={p} onClose={() => setEnding(false)} onDone={onClose} />}
    </SidePanel>
  );
}

function EndForm({ p, onClose, onDone }: { p: Pattern; onClose: () => void; onDone: () => void }) {
  const [last, setLast] = useState<string | null>(shift(new Date().toISOString().slice(0, 10), 7));
  const [reason, setReason] = useState("");
  const send = (dry: boolean, headers?: { "idempotency-key": string }) => ask(api.POST("/v1/schedule/patterns/{id}/end", { params: { path: { id: p.id } }, headers, body: { last_day: last!, reason: reason || "Ended", dry_run: dry } }));
  const look = useQuery({ queryKey: ["schedule", "pattern-end", p.id, p.version, last], enabled: Boolean(last), queryFn: () => send(true), retry: false });
  const save = useChange((_: void, key) => send(false, key), (r) => { onClose(); onDone(); return `${p.name} ends. ${many(r.cancelled, "class is", "classes are")} cancelled.`; });
  return (
    <Dialog title={`End ${p.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error ?? look.error, "last_day", "reason") && <Failed error={save.error ?? look.error} />}
        <DateField label="Last day" value={last} onChange={setLast} error={wrong(save.error ?? look.error, "last_day")} />
        <Field label="Reason" hint="People who are booked can read it." value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        {look.data && <Effect><p>{look.data.cancelled ? `${many(look.data.cancelled, "class", "classes")} after that day ${look.data.cancelled === 1 ? "is" : "are"} cancelled${look.data.booked ? `, with ${many(look.data.booked, "booking")} in them` : ""}.` : "No class is cancelled."}</p></Effect>}
        <footer><Button onClick={onClose}>Keep it</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!last || !reason.trim()}>End it</Button></footer>
      </form>
    </Dialog>
  );
}
