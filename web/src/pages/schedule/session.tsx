import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { useZone } from "../../club";
import { count, many } from "../../format";
import { useMay } from "../../session";
import { Area, Button, Choose, Dialog, Facts, Failed, Field, Loading, Menu, PersonField, Problem, Section, Panel, type Someone, TextButton, toast } from "../../ui";
import { ChangeForm } from "./class-form";
import { ask, clubMoment, fresh, inWords, kept, longDay, type Place, useChange, useInstructors, wrong } from "./data";
import type { Guest } from "./calendar/guest";
import { dayOf, edges, span } from "./plan";
import { SignBefore } from "../desk/sign-before";
import { heardOf, TellCoaches } from "./tell";

type Detail = Schemas["SessionDetail"];
const roles: Record<string, string> = { assistant: "assists", cover: "covers" };
const said: Record<string, string> = { attended: "Here", no_show: "Did not come" };

/** One class beside the timetable: who teaches it, who comes, and everything that can be done with it. */
export function SessionPanel({ id, own, guest, onClose }: { id: string; /** The class is looked for to book this person. */ guest?: Pick<Guest, "id" | "person" | "done">; /** It is taught by whoever looks at it. */ own?: boolean; onClose: () => void }) {
  const q = useQuery({ queryKey: ["schedule", "session", id], queryFn: async () => kept(await ask(api.GET("/v1/schedule/sessions/{id}", { params: { path: { id } } }))) });
  const [doing, setDoing] = useState<"change" | "cancel" | "cover" | "book">();
  const who = guest?.person, writes = useMay("schedule.write") && !guest?.id, looks = useMay("schedule.read");
  const s = q.data, zone = useZone(s?.club_id);
  if (!s) return <Panel title="Class" onClose={onClose}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={5} />}</Panel>;
  const over = new Date(s.ends_at) <= new Date(), live = s.state !== "cancelled";
  return (
    <Panel
      title={s.name} about={`${longDay(dayOf(s.starts_local))}, ${span(s)}`} onClose={onClose}
      foot={who ? <BookThem s={s} who={who} over={over} onBook={() => setDoing("book")} /> : writes && live && !over && <><Button onClick={() => setDoing("cancel")}>Cancel class</Button><Button onClick={() => setDoing("change")}>Change</Button>{s.state === "planned" && <PublishOne s={s} />}</>}
    >
      <Facts rows={[
        ["Coach", s.staff.length ? <>{s.staff.map((x) => <span className="line" key={x.instructor_id}>{looks ? <Link className="link" to={`/coaches/${x.instructor_id}`}>{x.name}</Link> : x.name}{roles[x.role] && ` ${roles[x.role]}`}{x.cover_id && <small><Problem>Needs cover</Problem></small>}{x.reason && <small>No current qualification. {x.reason}</small>}</span>)}{writes && live && !over && s.staff.some((x) => !x.cover_id) && <TextButton onClick={() => setDoing("cover")}>Ask for cover</TextButton>}</> : live && s.needs_coach ? <><Problem>No coach</Problem>{writes && !over && <small><TextButton onClick={() => setDoing("change")}>Choose a coach</TextButton></small>}</> : null],
        ["Room", <>{s.space ?? "No room"}{live && s.space && edges(s, "this class").map((e) => <small key={e.key}>{e.says}.</small>)}</>],
        ["Status", s.state === "cancelled" ? <>Cancelled<small>{s.cancel_reason}</small></> : s.state === "planned" ? <>Planned<small>Only staff can see it.</small></> : "Published"],
        ["Free to cancel", live && s.state === "published" && !over && zone && `Until ${clubMoment(s.free_until, zone)}`],
        ["Note", s.note],
      ]} />
      {live && <People s={s} own={own} guest={guest?.id !== undefined} over={over} zone={zone} />}
      {doing === "change" && <ChangeForm s={s} onClose={() => setDoing(undefined)} />}
      {doing === "book" && who && <BookForm s={s} whom={{ id: who.id, name: `${who.first_name} ${who.last_name}` }} first={who.first_name} onClose={() => setDoing(undefined)} onBooked={guest!.done} />}
      {doing === "cancel" && <CancelForm s={s} onClose={() => setDoing(undefined)} />}
      {doing === "cover" && <CoverForm s={s} onClose={() => setDoing(undefined)} />}
    </Panel>
  );
}

function BookThem({ s, who, over, onBook }: { s: Detail; who: Schemas["Person"]; over: boolean; onBook: () => void }) {
  const has = s.roster.some((p) => p.person_id === who.id) ? "is booked" : s.waitlist.some((p) => p.person_id === who.id) ? "is on the waitlist" : undefined;
  const not = s.state === "cancelled" ? "This class is cancelled." : over ? "This class is over." : has ? `${who.first_name} ${has}.` : s.state === "planned" ? "This class is not published." : s.offering_id ? "This class is booked with its whole program." : undefined;
  return not ? <p className="quiet">{not}</p> : <Button kind="main" onClick={onBook}>Book {who.first_name}</Button>;
}

function PublishOne({ s }: { s: Detail }) {
  const send = useChange(async (_: void, key) => {
    const day = dayOf(s.starts_local);
    const body = { club_id: s.club_id, from: day, to: day, space_id: s.space_id };
    const seen = await ask(api.POST("/v1/schedule/publish", { body: { ...body, dry_run: true } }));
    // One planned class in this room today is this one. With more of them they are looked at together.
    if (seen.items.length !== 1) throw new Failure(`${many(seen.items.length, "class is", "classes are")} planned here that day. Publish them together from the calendar.`, 409);
    return ask(api.POST("/v1/schedule/publish", { headers: key, body: { ...body, seen: seen.seen, dry_run: false } }));
  }, () => `${s.name} is public.`);
  return <>{send.error && <Failed error={send.error} />}<Button kind="main" busy={send.isPending} onClick={() => send.mutate()}>Publish</Button></>;
}

function People({ s, own, guest, over, zone }: { s: Detail; own?: boolean; guest?: boolean; over: boolean; zone?: string }) {
  const books = useMay("bookings.write"), checks = books || own;
  const known = useMay("people.read");
  const who = (p: Place) => (known ? <Link to={`/members/${p.person_id}`}>{p.first_name} {p.last_name}</Link> : <b>{p.first_name} {p.last_name}</b>);
  const [adding, setAdding] = useState(false);
  const client = useQueryClient();
  const [failed, setFailed] = useState<unknown>();
  const started = new Date(s.starts_at) <= new Date();
  const key = ["schedule", "session", s.id];
  /** Seen at once, as someone stands there waiting. Put back if the server refuses. */
  const mark = async (who: Place[], state: string) => {
    setFailed(undefined);
    const ids = new Set(who.map((p) => p.id));
    client.setQueryData<Detail>(key, (d) => d && { ...d, roster: d.roster.map((p) => (ids.has(p.id) ? { ...p, state } : p)) });
    const send = (marks: { booking_id: string; state: string }[]) => ask(api.POST("/v1/schedule/sessions/{id}/attendance", { params: { path: { id: s.id } }, body: { marks } }));
    try {
      await send(who.map((p) => ({ booking_id: p.id, state })));
      toast(who.length === 1 ? `${who[0]!.first_name} ${state === "attended" ? "is here" : state === "no_show" ? "did not come" : "is not checked in"}.` : `${many(who.length, "person", "people")} checked in.`, async () => { await send(who.map((p) => ({ booking_id: p.id, state: p.state }))); fresh(client); });
    } catch (e) { setFailed(e); }
    fresh(client);
  };
  const waitingFor = s.roster.filter((p) => p.state === "booked");
  const here = s.roster.filter((p) => p.state === "attended").length;
  return (
    <>
      <div className="roster-head">
        <Section title={`${count(s.taken)} of ${count(s.capacity)} booked`} aside={books && !guest && s.state === "published" && !over && !s.offering_id && <TextButton onClick={() => setAdding(true)}>Book someone</TextButton>}>
          {failed !== undefined && <Failed error={failed} />}
          {!s.roster.length ? <p className="quiet">Nobody yet.</p> : (
            <ul className="roster">{s.roster.map((p) => (
              <li key={p.id}>
                <div>{who(p)}<small>{[p.spot && `Spot ${p.spot}`, p.booked_by && `Booked by ${p.booked_by}`, said[p.state], p.reason && `Let in: ${p.reason}`].filter(Boolean).join(", ")}</small></div>
                {checks && s.state === "published" && (p.state === "booked"
                  ? <Button small onClick={() => mark([p], "attended")}>Check in</Button>
                  : <Button small onClick={() => mark([p], "booked")}>Undo</Button>)}
                {checks && s.state === "published" && <BookingMenu s={s} p={p} over={over} missed={started && p.state === "booked" ? () => mark([p], "no_show") : undefined} />}
              </li>
            ))}</ul>
          )}
          {s.state === "published" && s.roster.length > 0 && <p className="roster-foot">{here > 0 && `${count(here)} here. `}{checks && started && waitingFor.length > 1 && <TextButton onClick={() => mark(waitingFor, "attended")}>Check in the other {count(waitingFor.length)}</TextButton>}</p>}
        </Section>
      </div>
      {s.waitlist.length > 0 && (
        <Section title={`${count(s.waitlist.length)} waiting`}>
          <ol className="roster">{s.waitlist.map((p) => <li key={p.id}><div>{who(p)}<small>{[p.waitlist_position && (!p.waitlist_told_at || zone) && `Number ${p.waitlist_position}${p.waitlist_told_at ? ` as of ${clubMoment(p.waitlist_told_at, zone!)}` : ""}`, p.booked_by && `Booked by ${p.booked_by}`].filter(Boolean).join(", ")}</small></div>{books && !over && !s.line_there && s.taken < s.capacity && <GiveBack p={p} />}{books && <BookingMenu s={s} p={p} over={over} />}</li>)}</ol>
          {!over && zone && !s.line_there && <p className="hint">Places that come free go to the first in line until {clubMoment(s.waitlist_until, zone)}.</p>}
        </Section>
      )}
      {adding && <BookForm s={s} onClose={() => setAdding(false)} />}
    </>
  );
}

function GiveBack({ p }: { p: Place }) {
  const give = useChange((_: void, key) => ask(api.POST("/v1/bookings/{id}/promote", { params: { path: { id: p.id } }, headers: key })), () => `${p.first_name} has a place.`);
  return <Button small busy={give.isPending} onClick={() => give.mutate()}>Give a place</Button>;
}

function BookingMenu({ s, p, over, missed }: { s: Detail; p: Place; over: boolean; missed?: () => void }) {
  const [doing, setDoing] = useState<"cancel" | "spot">();
  const books = useMay("bookings.write");
  const free = s.spots.filter((x) => x.open && !s.roster.some((r) => r.spot_id === x.id));
  const items = [
    ...(missed ? [{ name: "Did not come", do: missed }] : []),
    ...(books && !over && s.picks_spot && p.state === "booked" && free.length ? [{ name: "Change spot", do: () => setDoing("spot") }] : []),
    ...(books && !over && !p.enrolment_id && ["booked", "waiting"].includes(p.state) ? [{ name: p.state === "waiting" ? "Leave the waitlist" : "Cancel booking", do: () => setDoing("cancel") }] : []),
  ];
  return (
    <>
      {items.length > 0 && <Menu label={`More for ${p.first_name} ${p.last_name}`} words="More" look="button plain small" items={items} />}
      {doing === "cancel" && <CancelBooking p={p} s={s} late={new Date(s.free_until) <= new Date() && p.state === "booked"} onClose={() => setDoing(undefined)} />}
      {doing === "spot" && <SpotForm p={p} s={s} free={free} onClose={() => setDoing(undefined)} />}
    </>
  );
}

function SpotForm({ s, p, free, onClose }: { s: Detail; p: Place; free: Detail["spots"]; onClose: () => void }) {
  const choose = useChange((spot_id: string, key) => ask(api.POST("/v1/bookings/{id}/spot", { params: { path: { id: p.id } }, headers: key, body: { spot_id } })), (b) => { onClose(); return `${p.first_name} has spot ${b.spot}.`; });
  return <Dialog title={`A spot for ${p.first_name}`} onClose={onClose}>{choose.error && <Failed error={choose.error} />}<Room s={s} free={free} value={p.spot_id ?? undefined} onChoose={(id) => choose.mutate(id)} /></Dialog>;
}

/** The room as it stands, so a spot is chosen by where it is. */
function Room({ s, free, value, onChoose }: { s: Detail; free: Detail["spots"]; value?: string; onChoose: (id: string) => void }) {
  return (
    <div className="spots" role="group" aria-label="Spots" style={{ gridTemplateColumns: `repeat(${Math.max(...s.spots.map((x) => x.col_no), 1)}, 44px)` }}>
      <span className="front">Front</span>
      {s.spots.map((x) => <button type="button" key={x.id} style={{ gridRow: x.row_no + 1, gridColumn: x.col_no }} disabled={!free.some((f) => f.id === x.id) && x.id !== value} aria-pressed={x.id === value} aria-label={`Spot ${x.label}`} onClick={() => onChoose(x.id)}>{x.label}</button>)}
    </div>
  );
}

export function CancelBooking({ p, s, late, onClose }: { p: { id: string; first_name: string }; s: Pick<Detail, "name" | "starts_local" | "minutes">; late: boolean; onClose: () => void }) {
  const [waive, setWaive] = useState("");
  const cancel = useChange((_: void, key) => ask(api.POST("/v1/bookings/{id}/cancel", { params: { path: { id: p.id } }, headers: key, body: { waive: waive || null } })), (b) => {
    onClose();
    return b.penalty === "fee" ? "Cancelled late. A fee is noted." : b.penalty === "lose_session" ? "Cancelled late. The session was used." : "Booking cancelled.";
  });
  return (
    <Dialog title={`Cancel ${s.name} for ${p.first_name}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!cancel.isPending) cancel.mutate(); }}>
        {cancel.error && !wrong(cancel.error, "waive") && <Failed error={cancel.error} />}
        <p><b>{longDay(dayOf(s.starts_local))}, {span(s)}</b></p>
        {late ? <><p>The time to cancel for free is over, so this costs what the booking rule says.</p><Field label="Let it go without a cost" optional hint="Say why, and nothing is charged." value={waive} error={wrong(cancel.error, "waive")} onChange={(e) => setWaive(e.target.value)} /></> : <p>It costs nothing.</p>}
        <footer><Button onClick={onClose}>Keep booking</Button><Button type="submit" kind="main" busy={cancel.isPending}>Cancel booking</Button></footer>
      </form>
    </Dialog>
  );
}

/** Finds a person, says at once whether they may come, and books them. */
export function BookForm({ s, whom, first, onClose, onBooked }: { s: Detail; /** Known already, so nobody is looked for. */ whom?: Someone; first?: string; onClose: () => void; onBooked?: () => void }) {
  const [who, setWho] = useState<Someone | null>(whom ?? null);
  const [reason, setReason] = useState("");
  const [spot, setSpot] = useState<string>();
  const check = useQuery({ queryKey: ["schedule", "check", s.id, who?.id], enabled: who !== null, queryFn: () => ask(api.GET("/v1/bookings/check", { params: { query: { session_id: s.id, person_id: who!.id } } })), staleTime: 0 });
  const c = who ? check.data : undefined;
  const hard = c?.refusals.some((r) => !r.staff_may) || Boolean(c?.already);
  const wait = c !== undefined && c.places_left <= 0, full = wait && c.waitlist_left <= 0;
  const book = useChange((_: void, key) => ask(api.POST("/v1/bookings", { headers: key, body: { session_id: s.id, person_id: who!.id, spot_id: spot ?? null, or_wait: wait, reason: c?.refusals.length ? reason : null } })), (b) => { onClose(); onBooked?.(); return b.state === "waiting" ? `${b.first_name} is on the waitlist.` : `${b.first_name} is booked${b.spot ? `, spot ${b.spot}` : ""}.`; });
  const free = s.spots.filter((x) => x.open && !s.roster.some((r) => r.spot_id === x.id));
  return (
    <Dialog title={first ? `Book ${s.name} for ${first}` : `Book ${s.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!book.isPending && c && !hard && !full) book.mutate(); }}>
        {book.error && <Failed error={book.error} />}
        {whom ? <p><b>{longDay(dayOf(s.starts_local))}, {span(s)}</b></p> : <PersonField label="Person" value={who} onChange={(p) => { setWho(p); setSpot(undefined); }} />}
        {who && check.error && <Failed error={check.error} again={() => check.refetch()} />}
        {c && (
          <div role="status" className="standing">
            {c.already ? <p className="problem">{who!.name} is already {c.already === "waiting" ? "on the waitlist" : "booked"}.</p>
              : c.refusals.length ? c.refusals.map((r) => <p key={r.code} className="problem">{inWords(r.text)}</p>)
                : <p>{c.covered_by ? `Covered by ${c.covered_by}.` : "May book."}</p>}
            {full ? <p className="problem">The class and its waitlist are full.</p> : <p className="quiet">{wait ? `The class is full. ${many(c.waitlist_left, "place", "places")} left on the waitlist.` : `${many(c.places_left, "place", "places")} left.`}</p>}
          </div>
        )}
        {c && !c.already && c.refusals.some((r) => r.code === "document") && <SignBefore person={who!.id} club={s.club_id} before={{ activity_id: s.activity_id, day: s.on_date }} />}
        {c && c.refusals.length > 0 && !hard && <Field label="Let them in anyway because" value={reason} error={wrong(book.error, "reason")} onChange={(e) => setReason(e.target.value)} />}
        {c && !hard && !wait && s.picks_spot && <Room s={s} free={free} value={spot} onChoose={setSpot} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={book.isPending} disabled={!c || hard || full || (c.refusals.length > 0 && !reason.trim())}>{wait && !full ? "Add to waitlist" : "Book"}</Button></footer>
      </form>
    </Dialog>
  );
}

function CancelForm({ s, onClose }: { s: Detail; onClose: () => void }) {
  const [reason, setReason] = useState(""), [tell, setTell] = useState(true);
  const heard = heardOf(new Date(s.starts_at) > new Date() ? s.staff : [], useInstructors().data ?? []);
  const cancel = useChange((_: void, key) => ask(api.POST("/v1/schedule/sessions/{id}/cancel", { params: { path: { id: s.id } }, headers: key, body: { reason, ...(heard.told.length ? { tell_coaches: tell } : {}) } })), () => { onClose(); return `${s.name} is cancelled.`; });
  return (
    <Dialog title={`Cancel ${s.name}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!cancel.isPending) cancel.mutate(); }}>
        {cancel.error && !wrong(cancel.error, "reason") && <Failed error={cancel.error} />}
        <p><b>{longDay(dayOf(s.starts_local))}, {span(s)}</b></p>
        <p>{s.taken + s.waiting > 0 ? `${many(s.taken, "person loses their place", "people lose their place")}${s.waiting ? ` and ${many(s.waiting, "person leaves", "people leave")} the waitlist` : ""}. Sessions used from a pack come back.` : "Nobody is booked."}</p>
        <Field label="Reason" hint="People who are booked can read it." value={reason} error={wrong(cancel.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        <TellCoaches heard={heard} checked={tell} onChange={setTell} />
        <footer><Button onClick={onClose}>Keep class</Button><Button type="submit" kind="main" busy={cancel.isPending}>Cancel class</Button></footer>
      </form>
    </Dialog>
  );
}

function CoverForm({ s, onClose }: { s: Detail; onClose: () => void }) {
  const [who, setWho] = useState(s.staff.find((x) => !x.cover_id)!.instructor_id);
  const [note, setNote] = useState(""), [tell, setTell] = useState(true);
  const send = useChange((_: void, key) => ask(api.POST("/v1/schedule/sessions/{id}/cover", { params: { path: { id: s.id } }, headers: key, body: { instructor_id: who, note: note || null, tell_coaches: tell } })), (c) => { onClose(); return c.candidates.length ? `Cover asked for. ${many(c.candidates.length, "coach is", "coaches are")} qualified and free.` : "Cover asked for. Nobody qualified is free right now."; });
  return (
    <Dialog title="Ask for cover" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(); }}>
        {send.error && <Failed error={send.error} />}
        <p>It is offered to coaches who are qualified and free. The first to accept has it.</p>
        {s.staff.length > 1 && <Choose label="Who cannot teach" value={who} onChange={(e) => setWho(e.target.value)}>{s.staff.filter((x) => !x.cover_id).map((x) => <option key={x.instructor_id} value={x.instructor_id}>{x.name}</option>)}</Choose>}
        <Area label="Note" optional value={note} onChange={(e) => setNote(e.target.value)} />
        <TellCoaches heard={{ told: [], not: [], asked: true }} checked={tell} onChange={setTell} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending}>Ask for cover</Button></footer>
      </form>
    </Dialog>
  );
}
