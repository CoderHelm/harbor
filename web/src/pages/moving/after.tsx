import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { count, date, local, weekdayDate } from "../../format";
import { Area, Button, Dialog, Effect, Empty, Failed, LinkButton, List, Loading, Now, Problem, Section, TextButton } from "../../ui";
import { Incoming } from "./classes";
import { Again } from "./turn";
import { failure, type Move, other, useDo } from "./use";

type Day = Schemas["DayNow"];

/** The first weeks after the switch, and closing the move. */
export function After({ move: m }: { move: Move }) {
  const on = m.state === "switched" || m.state === "closed";
  const q = useQuery({ queryKey: ["move", m.id, "days"], queryFn: () => ask(api.GET("/v1/moves/{id}/days", { params: { path: { id: m.id } } })), enabled: on });
  const [about, setAbout] = useState<Day>();
  const [closing, setClosing] = useState(false);
  const look = useDo((note: string, key) => ask(api.PUT("/v1/moves/{id}/days/{day}", { params: { path: { id: m.id, day: about!.day } }, headers: key, body: { note } })), () => setAbout(undefined));
  const close = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/close", { params: { path: { id: m.id } }, headers: key, body: { reason } })), () => setClosing(false));
  if (!on) return <Empty title="Opens after the switch" action={<LinkButton to={`/move/club/${m.id}`}>See the steps</LinkButton>}>A look every day for a week, the first bills, and then you close the move.</Empty>;
  const step = m.steps.find((s) => s.key === "close")!;
  const text = (e: FormEvent<HTMLFormElement>, name: string) => { e.preventDefault(); return String(new FormData(e.currentTarget).get(name) ?? "").trim(); };
  const turn = m.turns.find((t) => t.what === "club" && t.state === "switched");
  return (
    <>
      {m.state === "closed" ? <Now title="This move is closed"><p>Harbor runs {m.name}. You can take everything out again under Move data, whenever you want.</p></Now> : (
        <Now title={step.in_the_way.length ? "Before you close the move" : "Everything is done"} action={<><Button kind={step.in_the_way.length ? undefined : "main"} onClick={() => setClosing(true)}>Close the move</Button>{turn && step.in_the_way.length > 0 && <LinkButton kind="main" to={`/move/club/${m.id}/switch/${turn.id}`}>Open the switch</LinkButton>}</>}>
          {step.in_the_way.length ? step.in_the_way.map((w) => <p key={w.message}>{local(w.message)}</p>) : <p>Close it when you no longer need the way back.</p>}
        </Now>
      )}
      {m.state === "switched" && m.turns.filter((t) => t.state === "back" && !t.rehearsal && t.what !== "classes").map((t) => <Again key={t.id} move={m} turn={t} />)}
      <Section title="Daily checks since the switch">
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
          <List headed label="Daily checks since the switch" first="Day" rows={q.data} id={(d) => d.day} name={(d) => weekdayDate(d.day)} sub={(d) => d.note} columns={[
            { name: "Staff signed in", right: true, cell: (d) => count(d.staff) },
            { name: "Changes made", right: true, cell: (d) => count(d.changes) },
            { name: "Still changed there", right: true, cell: (d) => (d.incoming ? <Problem>{count(d.incoming)}</Problem> : "0") },
            { name: "Reviewed by", phone: true, right: true, cell: (d) => (m.state === "switched" ? <TextButton onClick={() => setAbout(d)}>{d.looked_by ?? "Review"}<span className="hidden"> {date(d.day)}</span></TextButton> : d.looked_by) },
          ]} />
        )}
      </Section>
      <Incoming move={m} />
      {about && (
        <Dialog title={weekdayDate(about.day)} onClose={() => setAbout(undefined)}>
          <form onSubmit={(e) => look.mutate(text(e, "note"))}>
            <p>Ask the desk what was hard, and look at what still changed in your old system.</p>
            <Area label="What you saw" name="note" optional maxLength={500} defaultValue={about.note ?? ""} />
            {look.error && <Failed error={look.error} />}
            <div className="actions"><Button onClick={() => setAbout(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={look.isPending}>Mark as reviewed</Button></div>
          </form>
        </Dialog>
      )}
      {closing && (
        <Dialog title="Close the move" onClose={() => setClosing(false)}>
          <form onSubmit={(e) => close.mutate(text(e, "reason"))}>
            <Effect><p>There is no way back to your old system after this. You can still take everything out of Harbor at any time.</p></Effect>
            {step.in_the_way.map((w) => <p key={w.message}><Problem>{local(w.message)}</Problem></p>)}
            <Area label={step.in_the_way.length ? "Why it can close all the same" : "Note"} name="reason" optional={!step.in_the_way.length} required={step.in_the_way.length > 0} minLength={step.in_the_way.length ? 10 : undefined} error={failure(close.error, "reason")} />
            {other(close.error, "reason") !== undefined && <Failed error={close.error} />}
            <div className="actions"><Button onClick={() => setClosing(false)}>Cancel</Button><Button type="submit" kind="main" busy={close.isPending}>Close it</Button></div>
          </form>
        </Dialog>
      )}
    </>
  );
}
