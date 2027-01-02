import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { useOnly, useToday } from "../../club";
import { count, date, many } from "../../format";
import { among } from "../../lists";
import { useMay } from "../../session";
import { Aside, Button, Choose, Columns, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Menu, Page, PickerField, Problem, Section, TextButton, Tick } from "../../ui";
import { ask, dayName, loose, match, useChange, useLists, wrong } from "./data";
import { Blocker } from "./parts";
import { dayOf, minutesOf, plainClock, sayTime, shift, span, timeOf } from "./plan";
import { useContacts } from "../memberships/contacts";
import { Hours, lengthOf } from "./rental-form";
import "../schedule.css";

type Rental = Schemas["RentalAgreement"];
type Its = Schemas["RentalDate"];
type Doing = { what: "hold" | "cancel" | "contact" } | { what: "move" | "drop"; d: Its };

export const rentalWords: Record<string, string> = { held: "Held", confirmed: "Confirmed", cancelled: "Cancelled", ended: "Hold ended" };
/** The last day of a hold. One that ends at midnight held the day before. */
export function heldUntil(local: string) {
  const at = timeOf(local);
  return at === "00:00" ? date(shift(dayOf(local), -1)) : `${date(dayOf(local))}, ${sayTime(at)}`;
}

/** One rental with all of its dates. */
export function RentalPage() {
  const { id = "" } = useParams();
  const q = useQuery({ queryKey: ["schedule", "rental", id], queryFn: () => ask(api.GET("/v1/rental-agreements/{id}", { params: { path: { id } } })) });
  useOnly(q.data?.club_id ?? "");
  const [doing, setDoing] = useState<Doing>(), books = useMay("bookings.write");
  const confirm = useChange((r: Rental, key) => ask(api.POST("/v1/rental-agreements/{id}/confirm", { params: { path: { id: r.id }, header: match(r.version) }, headers: key })), (r) => `${r.title} is confirmed.`);
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such rental" action={<LinkButton to="/rentals">See the rentals</LinkButton>} /></Page>;
  if (q.error) return <Page title="Rental"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Rental"><Loading rows={8} /></Page>;
  const r = q.data, lives = ["held", "confirmed"].includes(r.state), can = books && lives && r.dates.some((d) => d.state === "kept" && !d.begun);
  const close = () => setDoing(undefined);
  return (
    <Page title={r.title} standing={[`Rental ${count(r.number)}`, r.club, r.state === "held" && r.held_until_local ? `Held until ${heldUntil(r.held_until_local)}` : rentalWords[r.state]]} actions={can && <>
      <Menu label={`More for ${r.title}`} words="More" items={[...(r.state === "held" ? [{ name: "Hold until another day", do: () => setDoing({ what: "hold" }) }] : []), { name: "Cancel rental", line: r.state === "held", do: () => setDoing({ what: "cancel" }) }]} />
      {r.state === "held" && <Button kind="main" busy={confirm.isPending} onClick={() => confirm.mutate(r)}>Confirm rental</Button>}
    </>}>
      {confirm.error && <Failed error={confirm.error} />}
      {r.reason && !lives && <p>{r.reason}</p>}
      <Columns aside={<>
        <Aside title="Rented by"><p>{r.person_id ? <Link className="link" to={`/members/${r.person_id}`}>{r.renter}</Link> : <Link className="link" to={`/companies/${r.company_id}`}>{r.renter}</Link>}</p></Aside>
        <Aside title="Contact"><Who r={r} />{r.company_id && lives && books && <TextButton onClick={() => setDoing({ what: "contact" })}>{r.contact ? "Change" : "Choose a contact"}</TextButton>}</Aside>
        <Aside title="Payment"><p>Paid outside Harbor<small>Harbor sends no bill for this.</small></p></Aside>
        {r.people && <Aside title="People"><p>{count(r.people)}</p></Aside>}
      </>}>
        <Section title={r.left ? `${many(r.left, "date")} left` : "Dates"}>
          <List label="Dates" first="Date" rows={r.dates} id={(d) => d.id} name={(d) => `${dayName(dayOf(d.starts_local))}, ${date(dayOf(d.starts_local))}`} sub={(d) => <>{span(d)}<span className="on-phone">{d.space}</span></>} columns={[
            { name: "Room", cell: (d) => d.space },
            { name: "Status", cell: (d) => (d.state === "kept" ? d.begun ? <span className="quiet">Past</span> : d.by_hand ? "Moved" : null : <><Problem>{d.state === "called_off" ? "Called off" : "Cancelled"}</Problem>{d.reason && <small>{d.reason}</small>}</>) },
            { name: "Do", quiet: true, right: true, phone: true, cell: (d) => (d.state !== "kept" ? <span className="on-phone">{d.state === "called_off" ? "Called off" : "Cancelled"}</span> : can && !d.begun && <Menu label={`More for ${date(dayOf(d.starts_local))}`} words="More" look="button plain small" items={[{ name: "Move", do: () => setDoing({ what: "move", d }) }, { name: "Cancel this date", do: () => setDoing({ what: "drop", d }) }]} />) },
          ]} />
        </Section>
      </Columns>
      {doing?.what === "hold" && <HoldLonger r={r} onClose={close} />}
      {doing?.what === "contact" && <ChooseContact r={r} onClose={close} />}
      {doing?.what === "cancel" && <Cancel r={r} onClose={close} />}
      {doing?.what === "drop" && <Cancel r={r} d={doing.d} onClose={close} />}
      {doing?.what === "move" && <Move r={r} d={doing.d} onClose={close} />}
    </Page>
  );
}

/** Whoever gets a message about it right now. */
const reader = (r: Rental) => (r.contact?.books && r.contact.has_email ? r.contact.name : undefined);

function Who({ r }: { r: Rental }) {
  if (!r.contact) return <p className="quiet">Nobody. No one gets a message about this rental.</p>;
  return <p>{r.contact.name}<small>{!r.contact.books ? <Problem>No longer books for {r.renter}, and gets no messages.</Problem> : r.contact.has_email ? "Gets the messages about this rental." : <Problem>Has no email address, and gets no messages.</Problem>}</small></p>;
}

function ChooseContact({ r, onClose }: { r: Rental; onClose: () => void }) {
  const q = useContacts(r.company_id!), books = (q.data ?? []).filter((c) => c.roles.includes("books"));
  const [who, setWho] = useState(r.contact?.books ? r.contact.person_id : "");
  const save = useChange((_: void, key) => ask(api.POST("/v1/rental-agreements/{id}/contact", { params: { path: { id: r.id }, header: match(r.version) }, headers: key, body: { booked_by_id: who } })), (now) => { onClose(); return `${now.contact?.name} gets the messages from now on.`; });
  return (
    <Dialog title="Who gets the messages?" onClose={onClose}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : (
        <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
          {loose(save.error, "booked_by_id") && <Failed error={save.error} />}
          {books.length ? <Choose label="Contact" value={who} onChange={(e) => setWho(e.target.value)} error={wrong(save.error, "booked_by_id")}>{!who && <option value="">Choose a contact</option>}{books.map((c) => <option key={c.id} value={c.person_id}>{c.name}</option>)}</Choose>
            : <p>Nobody books for {r.renter}. <Link className="link" to={`/companies/${r.company_id}`}>Add a contact</Link></p>}
          <footer><Button onClick={onClose}>Back</Button>{books.length > 0 && <Button type="submit" kind="main" busy={save.isPending} disabled={!who || who === r.contact?.person_id}>Save</Button>}</footer>
        </form>
      )}
    </Dialog>
  );
}

function Tell({ r, on, set }: { r: Rental; on: boolean; set: (on: boolean) => void }) {
  const who = reader(r);
  return who ? <Tick label={`Tell ${who}`} checked={on} onChange={(e) => set(e.target.checked)} /> : <p className="quiet">Nobody gets a message about it.</p>;
}

function HoldLonger({ r, onClose }: { r: Rental; onClose: () => void }) {
  const today = useToday(r.club_id);
  const [day, setDay] = useState<string | null>(null);
  const save = useChange((_: void, key) => ask(api.POST("/v1/rental-agreements/{id}/hold", { params: { path: { id: r.id }, header: match(r.version) }, headers: key, body: { held_until: day! } })), (now) => { onClose(); return `Held until ${heldUntil(now.held_until_local!)}.`; });
  return (
    <Dialog title={`Hold ${r.title}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        {loose(save.error, "held_until") && <Failed error={save.error} />}
        <DateField label="Hold until" value={day} min={today} onChange={setDay} error={wrong(save.error, "held_until")} hint="If no one confirms it by the end of that day, the room is free again." />
        <footer><Button onClick={onClose}>Back</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!day}>Hold</Button></footer>
      </form>
    </Dialog>
  );
}

/** The whole rental, or one date of it. */
function Cancel({ r, d, onClose }: { r: Rental; d?: Its; onClose: () => void }) {
  const [reason, setReason] = useState(""), [club, setClub] = useState(false), [tell, setTell] = useState(true);
  const left = r.dates.filter((x) => x.state === "kept" && !x.begun), last = left.length === 1;
  const save = useChange((_: void, key) => {
    const body = { reason: reason.trim(), by_club: club, tell }, header = match(r.version);
    return d ? ask(api.POST("/v1/rental-agreements/{id}/dates/{date}/cancel", { params: { path: { id: r.id, date: d.id }, header }, headers: key, body }))
      : ask(api.POST("/v1/rental-agreements/{id}/cancel", { params: { path: { id: r.id }, header }, headers: key, body }));
  }, () => { onClose(); return d ? "The date is cancelled." : `${r.title} is cancelled.`; });
  return (
    <Dialog title={d ? "Cancel this date?" : `Cancel ${r.title}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        {loose(save.error, "reason") && <Failed error={save.error} />}
        <p>{d ? <>{dayName(dayOf(d.starts_local))}, {date(dayOf(d.starts_local))}, {span(d)}. {d.space} is free again.{last ? " It is the last date, so the rental ends with it." : " The other dates stay."}</> : <>{last ? "The date" : `All ${count(left.length)} dates`} from {date(dayOf(left[0]!.starts_local))} on {last ? "is" : "are"} cancelled, and the room is free again.</>}</p>
        <Field label="Reason" hint="Only staff see it." value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        <Tick label="The club calls it off" checked={club} onChange={(e) => setClub(e.target.checked)} />
        <Tell r={r} on={tell} set={setTell} />
        <footer><Button onClick={onClose}>{d ? "Keep date" : "Keep rental"}</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!reason.trim()}>{d ? "Cancel date" : "Cancel rental"}</Button></footer>
      </form>
    </Dialog>
  );
}

function Move({ r, d, onClose }: { r: Rental; d: Its; onClose: () => void }) {
  const lists = useLists(r.club_id), today = useToday(r.club_id);
  const [space, setSpace] = useState(d.space_id), [day, setDay] = useState<string | null>(dayOf(d.starts_local));
  const [from, setFrom] = useState(timeOf(d.starts_local)), [until, setUntil] = useState(plainClock(((minutesOf(d.starts_local) % 1440) + d.minutes) % 1440));
  const [tell, setTell] = useState(true);
  const rooms = useMemo(() => among(`rooms ${r.club_id}`, lists.spaces.map((s) => ({ id: s.id, name: s.name }))), [lists.spaces, r.club_id]);
  const to = { space_id: space, starts_local: `${day}T${from}`, minutes: lengthOf(from, until) };
  const same = to.space_id === d.space_id && to.starts_local === d.starts_local && to.minutes === d.minutes;
  const save = useChange((_: void, key) => ask(api.POST("/v1/rental-agreements/{id}/dates/{date}/move", { params: { path: { id: r.id, date: d.id }, header: match(r.version) }, headers: key, body: { ...to, tell } })), () => { onClose(); return "The date is moved."; });
  return (
    <Dialog title="Move this date" onClose={onClose}>
      {!lists.ready ? <Loading rows={4} /> : (
        <form className="form above" noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
          {loose(save.error, "starts_local", "space_id", "minutes") && <><Failed error={save.error} /><Blocker error={save.error} /></>}
          <p>Now {dayName(dayOf(d.starts_local))}, {date(dayOf(d.starts_local))}, {span(d)} in {d.space}. The other dates stay.</p>
          <PickerField label="Room" empty="Choose a room" find={rooms} value={space ? [space] : []} error={wrong(save.error, "space_id")} onChange={([id = ""]) => setSpace(id)} />
          <DateField label="Day" value={day} min={today} onChange={setDay} />
          <Hours from={from} until={until} onFrom={setFrom} onUntil={setUntil} error={wrong(save.error, "starts_local") ?? wrong(save.error, "minutes")} />
          <Tell r={r} on={tell} set={setTell} />
          <footer><Button onClick={onClose}>Back</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!space || !day || !from || !until || same}>Move date</Button></footer>
        </form>
      )}
    </Dialog>
  );
}
