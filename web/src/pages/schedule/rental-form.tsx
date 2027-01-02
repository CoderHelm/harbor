import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useDeferredValue, useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import api, { type Schemas } from "../../api";
import { useOnly, useToday } from "../../club";
import { date, many } from "../../format";
import { among, find } from "../../lists";
import { useMay } from "../../session";
import { Button, Choose, DateField, Empty, Failed, Field, Group, Line, LinkButton, List, Loading, Page, PersonField, PickerField, Problem, Section, Segments, type Someone, TextButton, Tick } from "../../ui";
import { Days } from "./class-form";
import { ask, dayName, inWords, loose, useChange, useFirstClub, useLists, weekdays, wrong } from "./data";
import { Blocker } from "./parts";
import { useContacts } from "../memberships/contacts";
import { useRequests } from "./requests";
import { dayOf, minutesOf, plainClock, sayTime, shift, timeOf, weekday } from "./plan";
import "../schedule.css";

const MOST = 200;
const own = ["person_id", "company_id", "booked_by_id", "title", "people", "held_until"];

/** Every day on one of these weekdays, the first and the last one included. */
function daysOf(from: string, to: string, on: number[]) {
  const out: string[] = [];
  for (let day = from; day <= to && out.length <= MOST; day = shift(day, 1)) if (on.includes(weekday(day))) out.push(day);
  return out;
}

/** The hours of a date. What ends at or before its start ends on the day after. */
export function Hours({ from, until, onFrom, onUntil, error }: { from: string; until: string; onFrom: (time: string) => void; onUntil: (time: string) => void; error?: string }) {
  return (
    <Line label="Time">
      <span className="at-hours"><input type="time" step={300} aria-label="From" value={from} aria-invalid={error ? true : undefined} onChange={(e) => onFrom(e.target.value)} /><span>to</span><input type="time" step={300} aria-label="Until" value={until} onChange={(e) => onUntil(e.target.value)} /></span>
      {error && <p className="wrong">{error}</p>}
    </Line>
  );
}
export const lengthOf = (from: string, until: string) => { const m = minutesOf(`2030-01-01T${until || "00:00"}`) - minutesOf(`2030-01-01T${from || "00:00"}`); return m > 0 ? m : m + 1440; };

/** A new rental, or the answer to a request, which fills it in. */
export function NewRental() {
  const [query] = useSearchParams(), request = query.get("request");
  const one = useFirstClub(), asks = useRequests();
  const its = asks.data?.find((r) => r.id === request && r.state === "asked");
  const id = its?.club_id ?? one.id, lists = useLists(id);
  useOnly(id);
  const error = lists.error ?? asks.error;
  if (!useMay("bookings.write")) return <Page title="New rental"><Empty title="Your role does not include this" /></Page>;
  if (error) return <Page title="New rental"><Failed error={error} again={() => { lists.again(); void asks.refetch(); }} /></Page>;
  if (!lists.ready || (request && !asks.data)) return <Page title="New rental"><Loading rows={8} /></Page>;
  if (request && !its) return <Page title="New rental"><Empty title="This request was answered already" action={<LinkButton to="/rentals/requests">See the requests</LinkButton>} /></Page>;
  return <Fill key={id} club={id} lists={lists} its={its} />;
}

function Fill({ club, lists, its }: { club: string; lists: ReturnType<typeof useLists>; its?: Schemas["Rental"] }) {
  const today = useToday(club), go = useNavigate();
  const companies = [useMay("memberships.write"), useMay("billing.read")].some(Boolean);
  const [kind, setKind] = useState<"person" | "company">("person");
  const [who, setWho] = useState<Someone | null>(its ? { id: its.person_id, name: its.person } : null);
  const [company, setCompany] = useState("");
  const contacts = useContacts(company), [chosen, setChosen] = useState<string>();
  // With one who books there is nothing to choose.
  const books = (contacts.data ?? []).filter((c) => c.roles.includes("books")), contact = chosen ?? (books.length === 1 ? books[0]!.person_id : "");
  const [title, setTitle] = useState(its?.purpose ?? "");
  const [people, setPeople] = useState(its?.people ? String(its.people) : "");
  const [space, setSpace] = useState(its?.space_id ?? "");
  const [day, setDay] = useState<string | null>(its ? dayOf(its.starts_local) : null);
  const [weekly, setWeekly] = useState(false);
  const [on, setOn] = useState<number[]>([]);
  const [last, setLast] = useState<string | null>(null);
  const [from, setFrom] = useState(its ? timeOf(its.starts_local) : "18:00");
  const [until, setUntil] = useState(its ? plainClock(((minutesOf(its.starts_local) % 1440) + its.minutes) % 1440) : "19:30");
  const [out, setOut] = useState<string[]>([]);
  const [adult, setAdult] = useState(false);
  const [holds, setHolds] = useState(true);
  const [ends, setEnds] = useState<string | null>(shift(today, 7));

  const rooms = useMemo(() => among(`rooms ${club}`, lists.spaces.map((r) => ({ id: r.id, name: r.name, detail: r.holds ? `Holds ${r.holds}` : null }))), [lists.spaces, club]);
  const minutes = lengthOf(from, until), timed = /^\d{2}:\d{2}$/.test(from) && /^\d{2}:\d{2}$/.test(until);
  const days = !day ? [] : weekly ? (last && on.length ? daysOf(day, last, on) : []) : [day];
  const kept = days.filter((d) => !out.includes(d));
  const dates = space && timed ? kept.map((d) => ({ space_id: space, starts_local: `${d}T${from}`, minutes })) : [];
  const tooMany = days.length > MOST;
  const asked = useDeferredValue(JSON.stringify({ club_id: club, person_id: kind === "person" ? who?.id ?? null : null, dates } satisfies Schemas["RentalLook"]));
  const look = useQuery({
    queryKey: ["schedule", "rental-look", asked], enabled: dates.length > 0 && !tooMany, retry: false, placeholderData: keepPreviousData,
    queryFn: () => ask(api.POST("/v1/rental-agreements/preview", { body: JSON.parse(asked) as Schemas["RentalLook"] })),
  });
  // What was found belongs to the dates as they were asked. A change shows nothing in the way until it is answered.
  const taken = new Map(look.isPlaceholderData ? [] : look.data?.dates.filter((d) => d.taken).map((d) => [dayOf(d.starts_local), d.taken!]));
  const save = useChange((_: void, key) => ask(api.POST("/v1/rental-agreements", { headers: key, body: {
    club_id: club, person_id: kind === "person" ? who!.id : null, company_id: kind === "company" ? company : null, booked_by_id: kind === "company" ? contact || null : null, title: title.trim(), people: Number(people) || null, dates,
    held_until: holds ? ends : null, adult, request_id: its?.id ?? null,
  } })), (made) => { void go(`/rentals/${made.id}`, { replace: true }); return made.state === "held" ? `${many(made.dates.length, "date is", "dates are")} held.` : `${many(made.dates.length, "date is", "dates are")} confirmed.`; });
  const found = kind === "person" && who !== null && !look.isPlaceholderData ? look.data : undefined;
  const unknown = found !== undefined && found.adult == null, child = found?.adult === false;
  const renter = kind === "person" ? who !== null && !child && (!unknown || adult) : company !== "";
  const ready = renter && title.trim() !== "" && dates.length > 0 && !tooMany && !taken.size && !look.isPlaceholderData && look.data !== undefined && (!holds || ends !== null);
  const n = many(kept.length, "date");
  return (
    <Page title="New rental" about="Reserve a room for one date or for many. Harbor sends no bill for it.">
      <form className="form with-dates" noValidate onSubmit={(e) => { e.preventDefault(); if (ready && !save.isPending) save.mutate(); }}>
        <Group title="Who">
          {companies && !its && <Segments label="Rented by" value={kind} options={[{ value: "person", name: "A person" }, { value: "company", name: "An organization" }]} onChange={setKind} />}
          {kind === "person" ? <PersonField label="Name" value={who} onChange={(p) => { setWho(p); setAdult(false); }} error={wrong(save.error, "person_id") ?? (child ? "A child cannot rent. Choose the parent who rents." : undefined)} />
            : <PickerField label="Company or school" empty="Choose one" find={find("companies")} value={company ? [company] : []} error={wrong(save.error, "company_id")} onChange={([id = ""]) => { setCompany(id); setChosen(undefined); }} />}
          {kind === "company" && company && contacts.data && (books.length ? <Choose label="Contact" value={contact} onChange={(e) => setChosen(e.target.value)} error={wrong(save.error, "booked_by_id")} hint={contact ? "Gets the messages about this rental." : "Without a contact nobody gets a message about this rental."}><option value="">Nobody</option>{books.map((c) => <option key={c.id} value={c.person_id}>{c.name}</option>)}</Choose>
            : <Line label="Contact"><p className="quiet">Nobody books for this company, so nobody gets a message about this rental. <Link className="link" to={`/companies/${company}`}>Add a contact</Link></p></Line>)}
          {unknown && <Line label="Age"><Tick label={`${who!.name} is an adult`} checked={adult} onChange={(e) => setAdult(e.target.checked)} /><p className="hint">Harbor has no birth date. Only an adult can rent.</p></Line>}
          <Field label="Purpose" value={title} placeholder="Winter training" error={wrong(save.error, "title")} onChange={(e) => setTitle(e.target.value)} />
          <Field label="People" optional inputMode="numeric" className="short" value={people} error={wrong(save.error, "people")} onChange={(e) => setPeople(e.target.value.replace(/\D/g, ""))} />
        </Group>
        <Group title="When">
          <PickerField label="Room" empty="Choose a room" find={rooms} value={space ? [space] : []} onChange={([id = ""]) => setSpace(id)} />
          <Segments label="Repeats" value={weekly ? "weekly" : "once"} options={[{ value: "once", name: "Once" }, { value: "weekly", name: "Every week" }]} onChange={(v) => { setWeekly(v === "weekly"); if (day && !on.length) setOn([weekday(day)]); }} />
          {weekly && <Line label="On"><Days quiet value={on} onChange={setOn} /></Line>}
          <DateField label={weekly ? "First day" : "Day"} value={day} min={today} onChange={(d) => { setDay(d); if (d && weekly && !on.length) setOn([weekday(d)]); }} />
          {weekly && <DateField label="Last day" value={last} min={day ?? today} onChange={setLast} error={tooMany ? `Choose ${MOST} dates at most. Make a second rental for the others.` : undefined} />}
          <Hours from={from} until={until} onFrom={setFrom} onUntil={setUntil} />
        </Group>
        {space && timed && days.length > 0 && !tooMany && (
          <Section title={taken.size ? `${taken.size} of ${n} taken` : n} aside={taken.size > 0 && <TextButton onClick={() => setOut([...out, ...taken.keys()])}>Leave out what is taken</TextButton>}>
            {look.error && <Failed error={look.error} />}
            <List label="Dates" first="Date" rows={days} id={(d) => d} name={(d) => <span className={out.includes(d) ? "quiet" : undefined}>{dayName(d)}, {date(d)}</span>} sub={(d) => (out.includes(d) ? "Left out" : taken.has(d) ? <Problem>{inWords(taken.get(d)!)}</Problem> : `${sayTime(from)} to ${sayTime(until)}`)} columns={[
              { name: "Do", quiet: true, right: true, phone: true, cell: (d) => days.length > 1 && (out.includes(d) ? <Button small onClick={() => setOut(out.filter((x) => x !== d))}>Put back</Button> : <Button small onClick={() => setOut([...out, d])}>Leave out</Button>) },
            ]} />
          </Section>
        )}
        <Group title="Hold or confirm">
          <Segments label="For now" value={holds ? "hold" : "confirm"} options={[{ value: "hold", name: "Hold it" }, { value: "confirm", name: "Confirm it" }]} onChange={(v) => setHolds(v === "hold")} />
          {holds && <DateField label="Hold until" value={ends} min={today} onChange={setEnds} error={wrong(save.error, "held_until")} hint="If no one confirms it by the end of that day, the room is free again. A hold always ends when the first date begins." />}
        </Group>
        {loose(save.error, ...own) && <><Failed error={save.error} /><Blocker error={save.error} /></>}
        <footer>
          <p role="status">{taken.size ? <span className="problem">{many(taken.size, "date is", "dates are")} taken. Leave {taken.size === 1 ? "it" : "them"} out or choose another time.</span> : weekly && on.length > 0 && kept.length > 0 ? `${weekdays(on)}, ${sayTime(from)} to ${sayTime(until)}` : ""}</p>
          <LinkButton to={its ? "/rentals/requests" : "/rentals"}>Cancel</LinkButton>
          <Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>{holds ? "Hold" : "Confirm"} {kept.length ? n : "rental"}</Button>
        </footer>
      </form>
    </Page>
  );
}
