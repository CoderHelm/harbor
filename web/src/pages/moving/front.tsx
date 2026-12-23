import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { ago, count, local, many, moment, money } from "../../format";
import { Button, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Now, Problem, Section, TextButton, Tick } from "../../ui";
import { match, type Move, useDo } from "./use";
import { Why } from "./why";

type Front = Schemas["ClubFront"];
type Differs = Schemas["DecidedDifferently"];
type Sent = Schemas["SentRequest"];

const states: Record<string, string> = { followed: "Changed there", connected: "Harbor passes it on", harbor: "Harbor decides" };
const asked: Record<string, string> = {
  book: "Book a class", cancel_booking: "Cancel a booking", show_up: "Mark who came", write_visit: "Write down a visit", add_person: "Add a person", change_person: "Change a person",
  pay: "Take a payment", join: "Sell a membership", freeze: "Freeze a membership", end_freeze: "End a freeze", cancel_membership: "Cancel a membership",
};
const said: Record<string, string> = { booked: "A place", waiting: "The waitlist", refused: "No", free: "Free", fee: "A fee", lose_session: "The session is lost" };

/** Harbor in front of the system a club has today: what it passes on, what nobody knows the end of, and what is in the way of the switch. */
export function InFront({ move: m }: { move: Move }) {
  const club = m.club_id ?? "";
  const q = useQuery({ queryKey: ["move", m.id, "front"], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/clubs/{id}/front", { params: { path: { id: club } } })), refetchInterval: 15_000 });
  const [choosing, setChoosing] = useState(false);
  if (!club || (q.error instanceof Failure && q.error.status === 404)) {
    return <Empty title="Harbor cannot work in front of this system">It can only follow it: changes are made there and arrive here. {q.error instanceof Failure ? q.error.message : "Load the files of this club first."}</Empty>;
  }
  if (!q.data) return q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={6} />;
  const f = q.data, on = f.areas.filter((a) => a.state === "connected");
  const ran = Boolean(f.turn_id);
  return (
    <>
      <Now
        label="Where it stands" title={ran ? "Harbor decides" : on.length ? `You work in Harbor, and ${f.system} decides` : `Changes are made in ${f.system}`}
        action={ran ? <LinkButton to={`/move/club/${m.id}/switch/${f.turn_id}`}>Go back</LinkButton> : <LinkButton kind={f.in_the_way.length ? undefined : "main"} to={`/move/club/${m.id}/switch`}>Switch</LinkButton>}
      >
        {f.holding_until ? <p role="status">A switch is under way. What people ask for now waits a moment and goes on by itself.</p>
          : ran ? <p>{f.money_since ? "Harbor has billed or taken money since. Going back is still possible, with a list of what to enter there." : "Harbor has not billed or taken any money yet, so going back is one press."}</p>
            : <p>{f.in_the_way.length ? "Not ready to switch yet." : "Nothing is in the way of a switch."}{f.copy_as_of && ` What Harbor has is from ${moment(f.copy_as_of)}.`}</p>}
        {!ran && f.copy_old && <p><Problem>The last update is older than you allow.</Problem></p>}
      </Now>
      {!ran && f.in_the_way.length > 0 && <Section title="Still missing for the switch"><List label="Still missing for the switch" first="What" rows={f.in_the_way} id={(w) => `${w.what} ${w.detail}`} name={(w) => w.what} sub={(w) => local(w.detail)} columns={[]} /></Section>}
      <Section title={ran ? "Who decides" : "What Harbor passes on"} aside={!ran && <TextButton onClick={() => setChoosing(true)}>Change</TextButton>}>
        <List label={ran ? "Who decides" : "What Harbor passes on"} first="Data" rows={f.areas} id={(a) => a.area} name={(a) => a.name} sub={(a) => a.why_not} columns={[{ name: "Status", phone: true, right: true, cell: (a) => states[a.state] }]} />
      </Section>
      {!ran && <Section title={`What nobody knows about ${f.system}`}>{f.unknown.map((u) => <p key={u}>{u}</p>)}</Section>}
      <Requests club={club} />
      <Compared club={club} />
      {choosing && <Choose club={club} front={f} onClose={() => setChoosing(false)} />}
    </>
  );
}

function Choose({ club, front: f, onClose }: { club: string; front: Front; onClose: () => void }) {
  const save = useDo((body: Schemas["ClubFrontChoice"], key) => ask(api.PUT("/v1/clubs/{id}/front", { params: { path: { id: club }, header: { "If-Match": `"${f.version}"` } }, headers: { ...key, ...match(f.version) }, body })), onClose);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    save.mutate({
      areas: form.getAll("area").map(String),
      doors: { door_ms: Math.round(Number(form.get("seconds")) * 1000), fresh_minutes: f.doors.fresh_minutes, copy_hours: Number(form.get("hours")), without_answer: form.get("copy") ? "copy" : "desk" },
    });
  };
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  return (
    <Dialog title="What Harbor passes on" onClose={onClose}>
      <form onSubmit={submit}>
        <p>Staff and members do these in Harbor. {f.system} decides, and Harbor shows its answer.</p>
        <fieldset className="ticks"><legend>Passed on</legend>{f.areas.filter((a) => a.state !== "harbor" && !a.why_not).map((a) => <Tick key={a.area} name="area" value={a.area} defaultChecked={a.state === "connected"} label={a.name} />)}</fieldset>
        <Field label="Seconds a door waits for an answer" name="seconds" type="number" min={0.2} max={3} step={0.1} required defaultValue={f.doors.door_ms / 1000} error={wrong("door_ms")} />
        <Tick name="copy" defaultChecked={f.doors.without_answer === "copy"} label="Without an answer, open the door by what Harbor has" />
        <Field label="Hours that may be old" name="hours" type="number" min={1} max={336} required defaultValue={f.doors.copy_hours} error={wrong("copy_hours")} hint="Older than this it opens no door." />
        {save.error !== null && !wrong("door_ms") && !wrong("copy_hours") && <Failed error={save.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
      </form>
    </Dialog>
  );
}

/** What nobody knows the end of, and what was refused while whoever asked had gone. */
function Requests({ club }: { club: string }) {
  const q = useQuery({ queryKey: ["move", "requests", club], queryFn: () => ask(api.GET("/v1/requests", { params: { query: { club_id: club, open: true } } })), refetchInterval: 15_000 });
  const [about, setAbout] = useState<Sent>();
  const told = useDo((id: string, key) => ask(api.POST("/v1/requests/{id}/told", { params: { path: { id } }, headers: key })));
  const [done, setDone] = useState(false);
  const settle = useDo((note: string, key) => ask(api.POST("/v1/requests/{id}/settle", { params: { path: { id: about!.id } }, headers: key, body: { done, note } })), () => setAbout(undefined));
  return (
    <Section title="Needs somebody">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : !q.data.length ? <p className="quiet">Every request has ended, and whoever asked knows how.</p> : (
        <List label="Needs somebody" first="Request" rows={q.data} id={(r) => r.id} name={(r) => <>{asked[r.what] ?? r.what}{r.person && `, ${r.person}`}</>} sub={(r) => r.by_hand ?? r.detail} columns={[
          { name: "Asked", cell: (r) => <>{ago(r.asked_at)}<small>{r.asked_by}</small></> },
          { name: "Status", phone: true, right: true, cell: (r) => (r.state === "refused" ? <Problem>Not done</Problem> : r.state === "done" ? "Done there" : "Checking") },
          ...(q.data.some((r) => r.state === "refused" || r.by_hand) ? [{ name: "What to do", quiet: true, right: true, cell: (r: Sent) => (r.state === "refused" ? <TextButton onClick={() => told.mutate(r.id)}>They know now</TextButton> : r.by_hand && <TextButton onClick={() => { setDone(false); setAbout(r); }}>Say how it ended</TextButton>) }] : []),
        ]} />
      )}
      {told.error !== null && <Failed error={told.error} />}
      {about && (
        <Why title="How did it end?" label="What you saw there" does={done ? "It was done" : "It was not done"} busy={settle.isPending} error={settle.error} onClose={() => setAbout(undefined)} onSay={(note) => settle.mutate(note)}>
          <p>{asked[about.what] ?? about.what}{about.person && `, ${about.person}`}. {about.by_hand}</p>
          <Tick checked={done} onChange={(e) => setDone(e.target.checked)} label="It is there" />
        </Why>
      )}
    </Section>
  );
}

/** Where Harbor would have said something else. */
function Compared({ club }: { club: string }) {
  const q = useQuery({ queryKey: ["move", "compared", club], queryFn: () => ask(api.GET("/v1/clubs/{id}/front/compared", { params: { path: { id: club } } })) });
  const [about, setAbout] = useState<Differs>();
  const look = useDo((note: string, key) => ask(api.POST("/v1/clubs/{id}/front/compared/{request}/look", { params: { path: { id: club, request: about!.id } }, headers: key, body: { note } })), () => setAbout(undefined));
  return (
    <Section title="What Harbor would have said">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : (
        <>
          <p>{q.data.compared ? `The same for ${count(q.data.agreed)} of ${count(q.data.compared)} answers about bookings.` : "Harbor compares every booking that it passes on, and what it costs to cancel late or not to come. There are none yet."} Doors and the prices of memberships are not compared.</p>
          {q.data.cost_not_said > 0 && <p><Problem>For {many(q.data.cost_not_said, "late cancel or missed class", "late cancels and missed classes")} the other system did not say what it cost.</Problem> Harbor would have charged {money(q.data.cost_not_said_minor, q.data.currency)}. Look some of them up there before you switch.</p>}
          {q.data.open.length > 0 && (
            <List label="What Harbor would have said" first="Booking" rows={q.data.open} id={(d) => d.id} name={(d) => d.person ?? "Somebody"} sub={(d) => ago(d.asked_at)} columns={[
              { name: "There", cell: (d) => <>{said[d.there]}{d.there_minor != null && `, ${money(d.there_minor, q.data.currency)}`}<small>{d.there_words}</small></> },
              { name: "Harbor", phone: true, cell: (d) => <>{said[d.harbor]}{d.harbor_minor != null && `, ${money(d.harbor_minor, q.data.currency)}`}<small>{d.harbor_words}</small></> },
              { name: "Looked at", quiet: true, right: true, cell: (d) => <TextButton onClick={() => setAbout(d)}>Say why<span className="hidden">, {d.person}</span></TextButton> },
            ]} />
          )}
        </>
      )}
      {about && <Why title="Why do they differ?" does="Save" busy={look.isPending} error={look.error} onClose={() => setAbout(undefined)} onSay={(note) => look.mutate(note)} />}
    </Section>
  );
}
