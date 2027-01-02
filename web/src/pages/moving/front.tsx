import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { useClock } from "../../club";
import { ago, count, local, many, money } from "../../format";
import { Button, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Now, Problem, Section, TextButton, Tick } from "../../ui";
import { match, type Move, useDo } from "./use";
import { Why } from "./why";

type Front = Schemas["ClubFront"];
type Differs = Schemas["DecidedDifferently"];
type Sent = Schemas["SentRequest"];

const states = (state: string, system: string) => ({ followed: `Edit in ${system}`, connected: `Sent to ${system}`, harbor: "Managed in Harbor" })[state];
const asked: Record<string, string> = {
  book: "Booking", cancel_booking: "Booking cancellation", show_up: "Attendance", write_visit: "Visit", give_card: "New entry card", end_card: "Entry card switched off", add_person: "New person", change_person: "Change to a person",
  pay: "Payment", join: "New membership", freeze: "Membership freeze", end_freeze: "End of a freeze", cancel_membership: "Membership cancellation",
};
const said: Record<string, string> = { booked: "Booked", waiting: "Waitlisted", refused: "Refused", free: "No fee", fee: "Fee", lose_session: "Session forfeited" };

const notSent = (why: string, system: string) =>
  ({
    not_known: `It is not known whether ${system} counts the question at the door as a visit`,
    not_asked: `Let in without a yes from ${system}`,
    no_door_id: `The door or desk has no ID from ${system}`,
    not_possible: `Harbor cannot record visits in ${system}`,
  })[why] ?? why;

/** The connection to the system a club has today: what Harbor sends there, which results are not confirmed, and what is open before the switch. */
export function InFront({ move: m }: { move: Move }) {
  const club = m.club_id ?? "";
  const { moment } = useClock();
  const q = useQuery({ queryKey: ["move", m.id, "front"], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/clubs/{id}/front", { params: { path: { id: club } } })), refetchInterval: 15_000 });
  const [choosing, setChoosing] = useState(false);
  if (!club || (q.error instanceof Failure && q.error.status === 404)) {
    return <Empty title="Connection not available">Make changes in your current system, and import them into Harbor. {q.error instanceof Failure ? q.error.message : "Load the files of this club first."}</Empty>;
  }
  if (!q.data) return q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={6} />;
  const f = q.data, on = f.areas.filter((a) => a.state === "connected");
  const ran = Boolean(f.turn_id), noId = f.places.filter((p) => !p.id_there);
  return (
    <>
      <Now
        label="Connection status" title={ran ? "Harbor is the system of record" : on.length ? `Connected to ${f.system}` : `Imports from ${f.system}`}
        action={ran ? <LinkButton to={`/move/club/${m.id}/switch/${f.turn_id}`}>Go back</LinkButton> : <LinkButton kind={f.in_the_way.length ? undefined : "main"} to={`/move/club/${m.id}/switch`}>Switch</LinkButton>}
      >
        {f.holding_until ? <p role="status">Switch in progress. New requests are held for a moment and then processed automatically. Requests about money are refused until the switch is finished.</p>
          : ran ? <p>{f.money_since ? "Harbor has billed or taken money since the switch. You can still go back, with a list of what to enter there." : "Harbor has not billed or taken any money yet. You can go back in one step."}</p>
            : <p>{f.system} is the system of record.{f.copy_as_of && ` Last updated ${moment(f.copy_as_of, club)}.`}{!f.in_the_way.length && " No open items before the switch."}</p>}
        {!ran && noId.length > 0 && <p><Problem>{noId.length === 1 ? `${noId[0]!.name} has` : `${noId.length} doors and desks have`} no ID from {f.system}.</Problem></p>}
        {!ran && f.copy_old && <p><Problem>The last update is older than the limit you set.</Problem></p>}
      </Now>
      <Requests club={club} />
      {!ran && f.in_the_way.length > 0 && <Section title="Before you can switch"><List label="Before you can switch" first="Open item" rows={f.in_the_way} id={(w) => `${w.what} ${w.detail}`} name={(w) => w.what} sub={(w) => local(w.detail)} columns={[]} /></Section>}
      <Section title={ran ? "System of record" : "Connected data"} aside={!ran && <TextButton onClick={() => setChoosing(true)}>Change</TextButton>}>
        <List label={ran ? "System of record" : "Connected data"} first="Data" rows={f.areas} id={(a) => a.area} name={(a) => a.name} sub={(a) => a.why_not} columns={[{ name: "Status", phone: true, right: true, cell: (a) => states(a.state, f.system) }]} />
      </Section>
      {!ran && f.places.length > 0 && (
        <Section title="Doors and desks" aside={<TextButton onClick={() => setChoosing(true)}>Change</TextButton>}>
          {f.needs_ids && noId.length > 0 && <p>{f.system} says who can come in only for a door or desk whose ID it knows. Until a desk has one, Harbor lets nobody in there by itself{noId.some((p) => p.kind === "desk") && !on.some((a) => a.area === "access") ? ", and entry cannot be connected" : ""}. A door without one {f.doors.gates_without_id ? "uses the data in Harbor" : "stays closed"}.</p>}
          <List label="Doors and desks" first="Name" rows={f.places} id={(p) => p.point_id} name={(p) => p.name} columns={[{ name: `ID in ${f.system}`, phone: true, right: true, cell: (p) => p.id_there ?? <Problem>No ID</Problem> }]} />
        </Section>
      )}
      {f.visits_not_sent.length > 0 && (
        <Section title="Visits not sent">
          <List label="Visits not sent" first="Reason" rows={f.visits_not_sent} id={(v) => v.why} name={(v) => notSent(v.why, f.system)} sub={(v) => `Since ${moment(v.since, club)}`} columns={[{ name: "Visits", phone: true, right: true, cell: (v) => count(v.count) }]} />
        </Section>
      )}
      {!ran && f.unknown.length > 0 && <Section title="Limitations">{f.unknown.map((u) => <p key={u}>{u}</p>)}</Section>}
      <Compared club={club} system={f.system} />
      {choosing && <Choose club={club} front={f} onClose={() => setChoosing(false)} />}
    </>
  );
}

function Choose({ club, front: f, onClose }: { club: string; front: Front; onClose: () => void }) {
  const save = useDo((body: Schemas["ClubFrontChoice"], key) => sure(() => api.PUT("/v1/clubs/{id}/front", { params: { path: { id: club }, header: { "If-Match": `"${f.version}"` } }, headers: { ...key, ...match(f.version) }, body })), onClose);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    save.mutate({
      areas: form.getAll("area").map(String),
      doors: { door_ms: Math.round(Number(form.get("seconds")) * 1000), fresh_minutes: f.doors.fresh_minutes, copy_hours: Number(form.get("hours")), without_answer: form.get("copy") ? "copy" : "desk", gates_without_id: Boolean(form.get("gates")) },
      opens_by_rules: Boolean(form.get("opens")),
      places: f.places.map((p) => ({ point_id: p.point_id, id_there: String(form.get(p.point_id) ?? "") })),
    });
  };
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  return (
    <Dialog title="Connected data" onClose={onClose}>
      <form onSubmit={submit}>
        <p>Staff and members make these changes in Harbor. Harbor sends them to {f.system}, which stays the system of record, and shows its response.</p>
        <fieldset className="ticks"><legend>Sent to {f.system}</legend>{f.areas.filter((a) => a.state !== "harbor" && !a.why_not).map((a) => <Tick key={a.area} name="area" value={a.area} defaultChecked={a.state === "connected"} label={a.name} />)}</fieldset>
        <Tick name="opens" defaultChecked={f.opens_by_rules} label="Use the booking rules in Harbor to show when booking opens" />
        <p className="quiet">{f.system} says that a class is not open yet only when someone tries to book it. Set the days and hours under Settings, Booking rules. {f.system} can still refuse a booking.</p>
        <Field label="Door timeout in seconds" name="seconds" type="number" min={0.2} max={3} step={0.1} required defaultValue={f.doors.door_ms / 1000} error={wrong("door_ms")} />
        <Tick name="copy" defaultChecked={f.doors.without_answer === "copy"} label="If there is no response, use the data in Harbor" />
        <p className="quiet">Somebody whose membership was frozen or ended in {f.system} since the last import could then come in. Each entry without a response is in the activity log. If this is off, staff decide.</p>
        <Tick name="gates" defaultChecked={f.doors.gates_without_id} label={`Open doors that have no ID from ${f.system}, using the data in Harbor`} />
        <p className="quiet">The same could happen here, and nobody is at the door to look. An administrator can turn on these two.</p>
        <Field label="Maximum age of the data in hours" name="hours" type="number" min={1} max={336} required defaultValue={f.doors.copy_hours} error={wrong("copy_hours")} hint="Older data does not open a door." />
        {f.places.map((p) => <Field key={p.point_id} label={`ID of ${p.name} in ${f.system}`} name={p.point_id} defaultValue={p.id_there ?? ""} autoComplete="off" error={wrong("places")} />)}
        {save.error !== null && !wrong("door_ms") && !wrong("copy_hours") && <Failed error={save.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
      </form>
    </Dialog>
  );
}

/** What a membership still costs while nobody has ended it in the other system. */
const stillThere = (r: Sent) => {
  const next = r.next_charge_minor == null ? "Its charges continue there." : `Next charge there: ${money(r.next_charge_minor, r.currency)}${r.next_charge_on ? ` on ${local(r.next_charge_on)}` : ""}.`;
  return `End this membership in the other system. ${next}`;
};

/** Requests without a confirmed result, refusals that the person who asked has not seen, and memberships still to be ended in the other system. */
function Requests({ club }: { club: string }) {
  const q = useQuery({ queryKey: ["move", "requests", club], queryFn: () => ask(api.GET("/v1/requests", { params: { query: { club_id: club, open: true } } })), refetchInterval: 15_000 });
  const [about, setAbout] = useState<Sent>();
  const told = useDo((id: string, key) => ask(api.POST("/v1/requests/{id}/told", { params: { path: { id } }, headers: key })));
  const [done, setDone] = useState(false);
  const settle = useDo((note: string, key) => ask(api.POST("/v1/requests/{id}/settle", { params: { path: { id: about!.id } }, headers: key, body: { done, note } })), () => setAbout(undefined));
  if (!q.error && !q.data?.length) return null;
  return (
    <Section title="Needs attention">
      {!q.data ? <Failed error={q.error} again={() => q.refetch()} /> : (
        <List label="Needs attention" first="Request" rows={q.data} id={(r) => r.id} name={(r) => <>{asked[r.what] ?? r.what}{r.person && `, ${r.person}`}</>} sub={(r) => (r.to_end_there ? stillThere(r) : r.by_hand ?? r.detail)} columns={[
          { name: "Requested", cell: (r) => <>{ago(r.asked_at)}<small>{r.asked_by}</small></> },
          { name: "Status", phone: true, right: true, cell: (r) => (r.to_end_there ? <Problem>Not ended yet</Problem> : r.state === "refused" ? <Problem>Not done</Problem> : r.state === "done" ? "Completed" : "Checking") },
          ...(q.data.some((r) => r.state === "refused" || r.by_hand) ? [{ name: "Action", quiet: true, right: true, cell: (r: Sent) => (r.to_end_there ? <TextButton onClick={() => { setDone(true); setAbout(r); }}>Record result</TextButton> : r.state === "refused" ? <TextButton onClick={() => told.mutate(r.id)}>Mark as informed</TextButton> : r.by_hand && <TextButton onClick={() => { setDone(false); setAbout(r); }}>Record result</TextButton>) }] : []),
        ]} />
      )}
      {told.error !== null && <Failed error={told.error} />}
      {about && (
        <Why title="Record result" label="What the other system shows" does={done ? "Record as completed" : "Record as not done"} busy={settle.isPending} error={settle.error} onClose={() => setAbout(undefined)} onSay={(note) => settle.mutate(note)}>
          <p>{asked[about.what] ?? about.what}{about.person && `, ${about.person}`}. {about.to_end_there ? stillThere(about) : about.by_hand}</p>
          <Tick checked={done} onChange={(e) => setDone(e.target.checked)} label={about.to_end_there ? "It has a last day there. Leave this off when the member stays." : "It was completed there"} />
        </Why>
      )}
    </Section>
  );
}

const same = (agreed: number, compared: number) =>
  compared === 1 ? `Harbor's rules gave ${agreed ? "the same" : "a different"} result for the 1 booking or fee compared so far.` : `Harbor's rules gave the same result for ${count(agreed)} of ${count(compared)} bookings and fees.`;

/** Where Harbor's own rules gave a different result. */
function Compared({ club, system }: { club: string; system: string }) {
  const q = useQuery({ queryKey: ["move", "compared", club], queryFn: () => ask(api.GET("/v1/clubs/{id}/front/compared", { params: { path: { id: club } } })) });
  const [about, setAbout] = useState<Differs>();
  const look = useDo((note: string, key) => ask(api.POST("/v1/clubs/{id}/front/compared/{request}/look", { params: { path: { id: club, request: about!.id } }, headers: key, body: { note } })), () => setAbout(undefined));
  return (
    <Section title="Rule comparison">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : (
        <>
          <p>{q.data.compared ? same(q.data.agreed, q.data.compared) : "No bookings compared yet."} Doors and membership prices are not compared.</p>
          {q.data.cost_not_said > 0 && <p><Problem>For {many(q.data.cost_not_said, "late cancel or missed class", "late cancels and missed classes")} {system} did not report the fee.</Problem> Harbor would have charged {money(q.data.cost_not_said_minor, q.data.currency)}. Check some of them there before you switch.</p>}
          {q.data.open.length > 0 && (
            <List label="Rule comparison" first="Booking" rows={q.data.open} id={(d) => d.id} name={(d) => d.person ?? "Name not known"} sub={(d) => ago(d.asked_at)} columns={[
              { name: system, cell: (d) => <>{said[d.there]}{d.there_minor != null && `, ${money(d.there_minor, q.data.currency)}`}<small>{d.there_words}</small></> },
              { name: "Harbor", phone: true, cell: (d) => <>{said[d.harbor]}{d.harbor_minor != null && `, ${money(d.harbor_minor, q.data.currency)}`}<small>{d.harbor_words}</small></> },
              { name: "Review", quiet: true, right: true, cell: (d) => <TextButton onClick={() => setAbout(d)}>Add reason<span className="hidden">, {d.person}</span></TextButton> },
            ]} />
          )}
        </>
      )}
      {about && <Why title="Reason for the difference" label="Reason" does="Save" busy={look.isPending} error={look.error} onClose={() => setAbout(undefined)} onSay={(note) => look.mutate(note)} />}
    </Section>
  );
}
