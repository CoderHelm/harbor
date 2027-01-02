import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useParams } from "react-router";
import api, { type Schemas } from "../../api";
import { useToday } from "../../club";
import { many } from "../../format";
import { useMay, useToMembers } from "../../session";
import { Button, Choose, DateField, Dialog, Empty, Failed, Field, List, Loading, Page, PersonField, Problem, type Someone, Views } from "../../ui";
import { ClosureForm, ClosurePanel, daysOf, roomsOf, timesOf } from "./closing";
import { ask, longDay, loose, useChange, useClosures, useLists, useOneClub, useSpan, wrong } from "./data";
import { HoldForm } from "./hold-form";
import { Blocker } from "./parts";
import { dayOf, heldBy, shift, span } from "./plan";
import "../schedule.css";

type Rental = Schemas["Rental"];
type Hold = Schemas["Hold"];
const answers: Record<string, string> = { approved: "Approved", declined: "Declined", withdrawn: "Withdrawn" };

/** When rooms are closed or kept, and who asks to rent one. */
export function Closures() {
  const { "*": view = "" } = useParams();
  const { club, id } = useOneClub();
  const rentals = useQuery({ queryKey: ["schedule", "rentals", id], enabled: id !== "", queryFn: () => ask(api.GET("/v1/rentals", { params: { query: { club_id: id } } })) });
  const today = useToday(id);
  const [adding, setAdding] = useState(false);
  const waiting = rentals.data?.filter((r) => r.state === "asked").length;
  const asks = view === "requests", members = view === "members", online = useToMembers();
  const writes = useMay("schedule.write"), books = useMay("bookings.write");
  return (
    <Page title={asks ? "Requests to rent" : members ? "Booked by members" : "Closures"} about={asks ? undefined : members ? club && `Rooms at ${club.name} that members have booked in the next six weeks.` : club && `Rooms at ${club.name} that are closed or reserved.`} actions={!members && (asks ? books : writes) && <Button kind="main" onClick={() => setAdding(true)}>{asks ? "Add a request" : "Close a room"}</Button>}>
      <Views label="Closures" items={[{ to: "/closures", name: "Closed rooms", end: true }, ...(online ? [{ to: "/closures/members", name: "Booked by members" }] : []), { to: "/closures/requests", name: "Requests to rent", waits: { count: waiting ?? 0, words: "to answer" } }]} />
      {asks ? (rentals.error ? <Failed error={rentals.error} again={() => rentals.refetch()} /> : !rentals.data ? <Loading rows={5} /> : <Rentals rows={rentals.data} />) : members ? <Booked club={id} from={today} /> : <Closed club={id} from={today} onAdd={writes ? () => setAdding(true) : undefined} />}
      {adding && (asks ? <AskForm club={id} day={shift(today, 7)} onClose={() => setAdding(false)} /> : <ClosureForm club={id} local={`${today}T09:00`} onClose={() => setAdding(false)} />)}
    </Page>
  );
}

/** Rooms that members have booked. */
function Booked({ club, from }: { club: string; from: string }) {
  const q = useSpan(club, from, shift(from, 41));
  const [open, setOpen] = useState<Hold>();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  const its = q.data.holds.filter((h) => h.booking_id);
  if (!its.length) return <Empty title="Nothing is booked by members" />;
  return (
    <>
      <List label="Booked by members" first="Who" rows={its} id={(h) => h.id} name={heldBy} sub={(h) => <span className="on-phone">{h.space}</span>} open={setOpen} columns={[
        { name: "Room", cell: (h) => h.space }, { name: "When", phone: true, cell: (h) => <>{longDay(dayOf(h.starts_local))}<small>{span(h)}</small></> },
      ]} />
      {open && <HoldForm hold={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** One line for each closure, however many rooms and dates it has, and one for each room that is kept by itself. */
function Closed({ club, from, onAdd }: { club: string; from: string; onAdd?: () => void }) {
  const q = useSpan(club, from, shift(from, 41)), all = useClosures(club);
  const [open, setOpen] = useState<string>();
  const error = q.error ?? all.error;
  if (error) return <Failed error={error} again={() => { void q.refetch(); void all.refetch(); }} />;
  if (!q.data || !all.data) return <Loading rows={5} />;
  const named = new Set(all.data.map((c) => c.id));
  const rows = [
    ...all.data.map((c) => ({ id: c.id, title: c.title, kind: c.kind_name, rooms: roomsOf(c), day: c.next_on ?? c.starts_on, when: daysOf(c), times: timesOf(c), missed: c.missed, c, h: undefined })),
    ...q.data.holds.filter((h) => !h.booking_id && !named.has(h.closure_id ?? "")).map((h) => ({ id: h.id, title: h.title, kind: h.kind_name, rooms: h.space, day: dayOf(h.starts_local), when: longDay(dayOf(h.starts_local)), times: span(h), missed: 0, c: undefined, h })),
  ].toSorted((a, b) => a.day.localeCompare(b.day));
  if (!rows.length) return <Empty title="No room is closed" action={onAdd && <Button onClick={onAdd}>Close a room</Button>}>Every room is open.</Empty>;
  const shown = rows.find((r) => r.id === open);
  return (
    <>
      <List label="Closed rooms" first="What for" rows={rows} id={(r) => r.id} name={(r) => r.title} sub={(r) => <>{r.kind}<span className="on-phone">{r.rooms}</span>{r.missed > 0 && <span className="on-phone"><Problem>{many(r.missed, "date", "dates")} not closed</Problem></span>}</>} open={(r) => setOpen(r.id)} columns={[
        { name: "Rooms", cell: (r) => r.rooms }, { name: "When", phone: true, cell: (r) => <><span className="wraps">{r.when}</span><small>{r.times}</small></> },
        { name: "Next", cell: (r) => <>{r.c?.weekdays.length && r.c.next_on ? longDay(r.c.next_on) : null}{r.missed > 0 && <small><Problem>{many(r.missed, "date", "dates")} not closed</Problem></small>}</> },
      ]} />
      {shown?.h && <HoldForm hold={shown.h} onClose={() => setOpen(undefined)} />}
      {shown?.c && <ClosurePanel c={shown.c} onClose={() => setOpen(undefined)} />}
    </>
  );
}

function Rentals({ rows }: { rows: Rental[] }) {
  const [open, setOpen] = useState<Rental>();
  if (!rows.length) return <Empty title="No rental requests" />;
  return (
    <>
      <List label="Requests to rent" first="Who" rows={rows} id={(r) => r.id} name={(r) => r.person} sub={(r) => <>{r.purpose}<span className="on-phone">{longDay(dayOf(r.starts_local))}, {span(r)}</span><span className="on-phone">{r.space}</span></>} open={setOpen} columns={[
        { name: "Room", cell: (r) => <>{r.space}{r.people && <small>{many(r.people, "person", "people")}</small>}</> },
        { name: "When", cell: (r) => <>{longDay(dayOf(r.starts_local))}<small>{span(r)}</small></> },
        { name: "Answer", phone: true, cell: (r) => (r.state !== "asked" ? answers[r.state] : r.taken ? <Problem>Room is taken</Problem> : "Waiting for an answer") },
      ]} />
      {open && <Answer r={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

function Answer({ r, onClose }: { r: Rental; onClose: () => void }) {
  const [words, setWords] = useState("");
  const [no, setNo] = useState(false);
  const send = useChange((state: string, key) => ask(api.POST("/v1/rentals/{id}/answer", { params: { path: { id: r.id } }, headers: key, body: { state, answer: words || null } })), (_, state) => { onClose(); return state === "approved" ? `${r.space} is reserved for ${r.person}.` : "Request declined."; });
  const writes = useMay("schedule.write");
  const waiting = r.state === "asked" && writes;
  return (
    <Dialog title={`${r.person}, ${r.space}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(no ? "declined" : "approved"); }} noValidate>
        {loose(send.error, "answer") && <><Failed error={send.error} /><Blocker error={send.error} /></>}
        <p>{r.purpose}. {longDay(dayOf(r.starts_local))}, {span(r)}{r.people ? `, for ${many(r.people, "person", "people")}` : ""}.</p>
        <p><Link className="link" to={`/members/${r.person_id}`}>See {r.person}</Link></p>
        {!waiting && <p className="quiet">{answers[r.state] ?? "Not answered yet"}{r.answer && `. ${r.answer}`}</p>}
        {waiting && r.taken && <p><Problem>{r.space} is already taken then.</Problem> Decline and suggest another time, or move what is there first.</p>}
        {waiting && (no || r.taken) && <Field label="Reason for declining" hint="The person who asked can read this." value={words} error={wrong(send.error, "answer")} onChange={(e) => { setWords(e.target.value); setNo(true); }} />}
        <footer>{!waiting ? <Button onClick={onClose}>Close</Button> : no || r.taken ? <><Button onClick={() => (r.taken ? onClose() : setNo(false))}>Back</Button><Button type="submit" kind="main" busy={send.isPending} disabled={!words.trim()}>Decline</Button></> : <><Button onClick={() => setNo(true)}>Decline</Button><Button type="submit" kind="main" busy={send.isPending}>Approve</Button></>}</footer>
      </form>
    </Dialog>
  );
}

function AskForm({ club, day: first, onClose }: { club: string; day: string; onClose: () => void }) {
  const lists = useLists(club);
  const [who, setWho] = useState<Someone | null>(null);
  const [space, setSpace] = useState("");
  const [day, setDay] = useState<string | null>(first);
  const [time, setTime] = useState("18:00");
  const [minutes, setMinutes] = useState("60");
  const [purpose, setPurpose] = useState("");
  const [people, setPeople] = useState("");
  const save = useChange((_: void, key) => ask(api.POST("/v1/rentals", { headers: key, body: { person_id: who!.id, space_id: space, starts_local: `${day}T${time}`, minutes: Number(minutes), purpose, people: Number(people) || null } })), () => { onClose(); return "Request added. The room is reserved once you approve it."; });
  const own = ["person_id", "space_id", "starts_local", "minutes", "purpose", "people"];
  return (
    <Dialog title="Add a request" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, ...own) && <Failed error={save.error} />}
        <PersonField label="Requested by" value={who} onChange={setWho} error={wrong(save.error, "person_id")} />
        <Field label="Purpose" value={purpose} error={wrong(save.error, "purpose")} onChange={(e) => setPurpose(e.target.value)} />
        <div className="two">
          <Choose label="Room" value={space} error={wrong(save.error, "space_id")} onChange={(e) => setSpace(e.target.value)}><option value="">Choose a room</option>{lists.spaces.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
          <Field label="People" optional inputMode="numeric" value={people} error={wrong(save.error, "people")} onChange={(e) => setPeople(e.target.value.replace(/\D/g, ""))} />
        </div>
        <DateField label="Day" value={day} onChange={setDay} />
        <div className="two">
          <Field label="Starts at" type="time" step={300} value={time} error={wrong(save.error, "starts_local")} onChange={(e) => setTime(e.target.value)} />
          <Field label="Minutes" inputMode="numeric" value={minutes} error={wrong(save.error, "minutes")} onChange={(e) => setMinutes(e.target.value.replace(/\D/g, ""))} />
        </div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!who || !space || !day || !purpose.trim() || !Number(minutes)}>Add request</Button></footer>
      </form>
    </Dialog>
  );
}
