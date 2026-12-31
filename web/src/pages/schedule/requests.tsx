import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useToday } from "../../club";
import { many } from "../../format";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { Button, Choose, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Page, PersonField, Problem, type Someone } from "../../ui";
import { ask, longDay, loose, useChange, useFirstClub, useLists, wrong } from "./data";
import { dayOf, shift, span } from "./plan";
import "../schedule.css";

type Rental = Schemas["Rental"];
const answers: Record<string, string> = { approved: "Approved", declined: "Declined", withdrawn: "Withdrawn" };
/** Those of the clubs that are chosen at the top. */
export function useRequests() {
  const { clubs } = useScope(), here = useMemo(() => new Set(clubs.map((c) => c.id)), [clubs]);
  return useQuery({ queryKey: ["schedule", "rentals"], queryFn: () => ask(api.GET("/v1/rentals")), select: (all) => all.filter((r) => here.has(r.club_id)) });
}

/** Who asks to rent a room. */
export function Requests() {
  const { id } = useFirstClub(), asks = useRequests(), today = useToday(id);
  const [adding, setAdding] = useState(false), books = useMay("bookings.write");
  return (
    <Page title="Requests to rent" actions={<><LinkButton to="/rentals">Rentals</LinkButton>{books && <Button kind="main" onClick={() => setAdding(true)}>Add a request</Button>}</>}>
      {asks.error ? <Failed error={asks.error} again={() => asks.refetch()} /> : !asks.data ? <Loading rows={5} /> : <Rows rows={asks.data} />}
      {adding && <AskForm club={id} day={shift(today, 7)} onClose={() => setAdding(false)} />}
    </Page>
  );
}

function Rows({ rows }: { rows: Rental[] }) {
  const [open, setOpen] = useState<Rental>(), several = useScope().clubs.length > 1;
  if (!rows.length) return <Empty title="No rental requests" />;
  return (
    <>
      <List label="Requests to rent" first="Who" rows={rows} id={(r) => r.id} name={(r) => r.person} sub={(r) => <>{r.purpose}<span className="on-phone">{longDay(dayOf(r.starts_local))}, {span(r)}</span><span className="on-phone">{r.space}</span></>} open={setOpen} columns={[
        { name: "Room", cell: (r) => <>{r.space}<small>{[several && r.club, r.people && many(r.people, "person", "people")].filter(Boolean).join(", ")}</small></> },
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
  const send = useChange((_: void, key) => ask(api.POST("/v1/rentals/{id}/answer", { params: { path: { id: r.id } }, headers: key, body: { state: "declined", answer: words || null } })), () => { onClose(); return "Request declined."; });
  const writes = useMay("schedule.write"), books = useMay("bookings.write");
  const waiting = r.state === "asked" && writes;
  return (
    <Dialog title={`${r.person}, ${r.space}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(); }} noValidate>
        {loose(send.error, "answer") && <Failed error={send.error} />}
        <p>{r.purpose}. {longDay(dayOf(r.starts_local))}, {span(r)}{r.people ? `, for ${many(r.people, "person", "people")}` : ""}.</p>
        <p><Link className="link" to={`/members/${r.person_id}`}>See {r.person}</Link></p>
        {!waiting && <p className="quiet">{answers[r.state] ?? "Not answered yet"}{r.answer && `. ${r.answer}`}</p>}
        {waiting && r.taken && <p><Problem>{r.space} is already taken then.</Problem> Decline and suggest another time, or move what is there first.</p>}
        {waiting && (no || r.taken) && <Field label="Reason for declining" hint="The person who asked can read this." value={words} error={wrong(send.error, "answer")} onChange={(e) => { setWords(e.target.value); setNo(true); }} />}
        <footer>{!waiting ? <Button onClick={onClose}>Close</Button> : no || r.taken ? <><Button onClick={() => (r.taken ? onClose() : setNo(false))}>Back</Button><Button type="submit" kind="main" busy={send.isPending} disabled={!words.trim()}>Decline</Button></> : <><Button onClick={() => setNo(true)}>Decline</Button>{books && <LinkButton kind="main" to={`/rentals/new?request=${r.id}`}>Approve</LinkButton>}</>}</footer>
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
  const save = useChange((_: void, key) => ask(api.POST("/v1/rentals", { headers: key, body: { person_id: who!.id, space_id: space, starts_local: `${day}T${time}`, minutes: Number(minutes), purpose, people: Number(people) || null } })), () => { onClose(); return "Request added. The room is reserved once it is approved."; });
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
