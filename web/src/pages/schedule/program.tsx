import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { useOnly } from "../../club";
import { age, date, many, phone, soon } from "../../format";
import { useMay } from "../../session";
import { useCan } from "../billing/shared";
import { Aside, Button, Choose, Columns, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Menu, Page, PersonField, Problem, Section, type Someone, TextButton } from "../../ui";
import { ClassForm } from "./class-form";
import { ask, longDay, loose, match, useChange, useInstructors, useLists, weekdays, wrong } from "./data";
import { clockOf, dayOf, sayTime, span } from "./plan";
import { Bill, BillStays, EnrolForm, PriceForm, priceOf } from "./enroll";
import { ages, ProgramForm } from "./programs";
import { heardOf, TellCoaches } from "./tell";
import { until } from "./weekly";
import "../schedule.css";

type Detail = Schemas["OfferingDetail"];
type Enrolment = Schemas["Enrolment"];
type Doing = { what: "enrol"; who?: Enrolment } | { what: "edit" | "price" | "part" | "when" | "cancel" | "team" | "game" } | { what: "leave" | "level" | "give-on"; who: Enrolment } | { what: "invite"; team: Schemas["Team"] } | { what: "score"; game: Schemas["ClassSession"] };

/** One program: who is in it, who waits, and when it meets. */
export function Program() {
  const { id = "" } = useParams();
  const q = useQuery({ queryKey: ["schedule", "program", id], queryFn: () => ask(api.GET("/v1/programs/{id}", { params: { path: { id } } })) });
  const go = useNavigate();
  useOnly(q.data?.season.club_id ?? "", () => go("/programs"));
  const [doing, setDoing] = useState<Doing>();
  const writes = useMay("schedule.write"), books = useMay("bookings.write"), can = useCan(q.data?.club_id ?? "");
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such program" action={<LinkButton to="/programs">Go to programs</LinkButton>} /></Page>;
  if (q.error) return <Page title="Program"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Program"><Loading rows={8} /></Page>;
  const o = q.data, live = o.state !== "cancelled", league = o.team_size != null, priced = o.money === "here", bills = can("billing.read") && [...o.enrolments, ...o.waitlist].some((e) => e.place);
  const close = () => setDoing(undefined);
  const parts = (e: Enrolment) => o.parts.filter((p) => e.part_ids.includes(p.id)).map((p) => p.name).join(", ");
  const old = (e: Enrolment) => (e.birth_date ? `${age(e.birth_date)} years old` : undefined);
  return (
    <Page title={o.name} about={`${o.season.name}. ${live ? `${many(o.taken, "person", "people")} enrolled, ${o.kept > 0 ? `${o.kept} kept for the waitlist, ` : ""}${many(Math.max(0, o.capacity - o.taken - o.kept), "place")} left.` : "Cancelled."}`} actions={live && <>
      {writes && <Menu label={`More for ${o.name}`} words="More" items={[{ name: "Edit program", do: () => setDoing({ what: "edit" }) }, ...(can("billing.write") ? [{ name: "Change price", do: () => setDoing({ what: "price" as const }) }] : []), { name: "Add a weekly time", do: () => setDoing({ what: "when" }) }, { name: "Add a part or a choice", do: () => setDoing({ what: "part" }) }, { name: "Cancel program", line: true, do: () => setDoing({ what: "cancel" }) }]} />}
      {books && <Button kind="main" onClick={() => setDoing({ what: "enrol" })}>Enroll someone</Button>}
    </>}>
      <Columns aside={<>
        <Aside title="When">{o.meets.length ? <ul>{o.meets.map((m) => <li key={m.at_time + m.weekdays + m.part_id}>{weekdays(m.weekdays)}, {sayTime(m.at_time)} to {until(m.at_time, m.minutes)}<small>{[o.parts.find((p) => p.id === m.part_id)?.name, m.space, m.instructor].filter(Boolean).join(", ")}</small></li>)}</ul> : <p className="quiet">{league ? "By game" : "No dates yet"}</p>}</Aside>
        <Aside title="Price"><p>{priceOf(o)}</p></Aside>
        <Aside title="For"><p>{ages(o) || "Everyone"}</p></Aside>
        {o.parts.length > 0 && <Aside title="Parts"><ul>{o.parts.map((p) => <li key={p.id}>{p.name}<small>{[p.choice && `One choice for ${p.choice}`, p.starts_on && `${date(p.starts_on)}${p.ends_on ? ` to ${date(p.ends_on)}` : ""}`, p.capacity != null ? `${p.taken} of ${p.capacity}` : `${p.taken} enrolled`, p.kept > 0 && `${p.kept} kept`].filter(Boolean).join(", ")}</small></li>)}</ul></Aside>}
        {o.description && <Aside title="About it"><p>{o.description}</p></Aside>}
      </>}>
        {league && <Teams o={o} act={setDoing} />}
        <Section title={`${o.taken} of ${o.capacity} enrolled`}>
          {o.enrolments.length ? <List label="Enrolled" rows={o.enrolments} id={(e) => e.id} name={(e) => `${e.first_name} ${e.last_name}`} to={(e) => `/members/${e.person_id}`} sub={(e) => [old(e), e.booked_by && `enrolled by ${e.booked_by}`, e.reason && `let in: ${e.reason}`].filter(Boolean).join(", ")} columns={[
            ...(o.parts.length ? [{ name: "Parts", cell: parts }] : []),
            ...(o.level_taught ? [{ name: "Level passed", cell: (e: Enrolment): ReactNode => e.level ?? <span className="quiet">None yet</span> }] : []),
            ...(bills ? [{ name: "Bill", phone: true, cell: (e: Enrolment): ReactNode => <Bill place={e.place} /> }, { name: "Payer", cell: (e: Enrolment): ReactNode => e.place?.payer_id && <Link className="link" to={`/members/${e.place.payer_id}/payments`}>{e.place.payer}</Link> }] : []),
            { name: "Came", cell: (e) => (e.came + e.missed ? `Came to ${e.came} of ${e.came + e.missed}` : "") },
            { name: "Do", quiet: true, right: true, phone: true, cell: (e) => books && <Menu label={`More for ${e.first_name} ${e.last_name}`} words="More" look="button plain small" items={[...(o.level_taught ? [{ name: "Passed a level", do: () => setDoing({ what: "level" as const, who: e }) }] : []), { name: "End enrollment", do: () => setDoing({ what: "leave", who: e }) }]} /> },
          ]} /> : <p className="quiet">Nobody yet.</p>}
        </Section>
        {o.waitlist.length > 0 && <Section title={`${o.waitlist.length} waiting`}><List label="Waiting" rows={o.waitlist} id={(e) => e.id} name={(e) => `${e.first_name} ${e.last_name}`} to={(e) => `/members/${e.person_id}`} sub={(e) => <>{[old(e), e.reason && `let in: ${e.reason}`].filter(Boolean).join(", ")}<span className="on-phone">Number {o.waitlist.indexOf(e) + 1}{parts(e) && `, ${parts(e)}`}{e.offer && <>. <Kept offer={e.offer} /></>}</span></>} columns={[
          ...(o.parts.length ? [{ name: "Parts", cell: parts }] : []),
          { name: "Number", cell: (e) => `Number\u00a0${o.waitlist.indexOf(e) + 1}` },
          ...(o.waitlist.some((e) => e.offer) ? [{ name: "Place", cell: (e: Enrolment): ReactNode => e.offer && <Kept offer={e.offer} /> }] : []),
          { name: "Do", quiet: true, right: true, phone: true, cell: (e) => books && <>{priced && (e.offer || o.taken + o.kept < o.capacity) && <Button small onClick={() => setDoing({ what: "enrol", who: e })}>Enroll</Button>} <Menu label={`More for ${e.first_name} ${e.last_name}`} words="More" look="button plain small" items={[e.offer ? { name: e.offer.next === "offered" ? "Give to the next person" : "Free the place", do: () => setDoing({ what: "give-on", who: e }) } : { name: "Remove", do: () => setDoing({ what: "leave", who: e }) }]} /></> },
        ]} /></Section>}
        {!league && <Section title="Next dates">{o.next_sessions.length ? <List label="Next dates" first="Date" rows={o.next_sessions} id={(s) => s.id} name={(s) => longDay(dayOf(s.starts_local))} sub={(s) => span(s)} to={(s) => `/schedule?day=${dayOf(s.starts_local)}&class=${s.id}`} columns={[
          { name: "Coach", cell: (s) => (s.staff.length ? s.staff.map((x) => x.name).join(", ") : s.needs_coach && <Problem>No coach</Problem>) }, { name: "Room", phone: true, cell: (s) => s.space ?? "No room" },
        ]} /> : <p className="quiet">None yet. {writes && <TextButton onClick={() => setDoing({ what: "when" })}>Add a weekly time</TextButton>}</p>}</Section>}
      </Columns>
      {doing?.what === "enrol" && <EnrolForm o={o} waiting={doing.who} onClose={close} />}
      {doing?.what === "edit" && <ProgramForm season={o.season} o={o} onClose={close} />}
      {doing?.what === "price" && <PriceForm o={o} onClose={close} />}
      {doing?.what === "part" && <PartForm o={o} onClose={close} />}
      {doing?.what === "when" && <ClassForm club={o.club_id} weekly offering={o} start={{ local: `${o.season.starts_on}T17:00` }} onClose={close} />}
      {doing?.what === "leave" && <Leave e={doing.who} o={o} onClose={close} />}
      {doing?.what === "give-on" && <GiveOn e={doing.who} o={o} onClose={close} />}
      {doing?.what === "level" && <LevelForm e={doing.who} o={o} onClose={close} />}
      {doing?.what === "cancel" && <CancelProgram o={o} onClose={close} />}
      {doing?.what === "team" && <TeamForm o={o} onClose={close} />}
      {doing?.what === "invite" && <InviteForm team={doing.team} onClose={close} />}
      {doing?.what === "game" && <GameForm o={o} onClose={close} />}
      {doing?.what === "score" && <ScoreForm s={doing.game} o={o} onClose={close} />}
    </Page>
  );
}

function PartForm({ o, onClose }: { o: Detail; onClose: () => void }) {
  const [name, setName] = useState("");
  const [choice, setChoice] = useState("");
  const [from, setFrom] = useState<string | null>(null);
  const [to, setTo] = useState<string | null>(null);
  const [places, setPlaces] = useState("");
  const save = useChange((_: void, key) => ask(api.POST("/v1/programs/{id}/parts", { params: { path: { id: o.id } }, headers: key, body: { name, choice: choice || null, starts_on: from, ends_on: to, capacity: Number(places) || null } })), () => { onClose(); return `${name} is added.`; });
  return (
    <Dialog title={`A part of ${o.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name", "ends_on") && <Failed error={save.error} />}
        <Field label="Name" placeholder="Week 1" value={name} error={wrong(save.error, "name")} onChange={(e) => setName(e.target.value)} />
        <Field label="One of the choices for" optional hint="Such as Afternoon. People pick one of the parts with the same word." value={choice} onChange={(e) => setChoice(e.target.value)} />
        <div className="two"><DateField label="First day" optional value={from} onChange={setFrom} /><DateField label="Last day" optional value={to} min={from ?? undefined} error={wrong(save.error, "ends_on")} onChange={setTo} /></div>
        <Field label="Places" optional hint="The places of the program when left empty." inputMode="numeric" value={places} onChange={(e) => setPlaces(e.target.value.replace(/\D/g, ""))} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>Add</Button></footer>
      </form>
    </Dialog>
  );
}

function Leave({ e, o, onClose }: { e: Enrolment; o: Detail; onClose: () => void }) {
  const [reason, setReason] = useState("");
  const waiting = e.state === "waiting", can = useCan(o.club_id), next = o.waitlist.find((w) => !w.offer);
  const save = useChange((_: void, key) => ask(api.POST("/v1/enrolments/{id}/cancel", { params: { path: { id: e.id } }, headers: key, body: { reason: reason || null } })), () => { onClose(); return `${e.first_name} ${waiting ? "is off the waitlist" : "is no longer enrolled"}.`; });
  return (
    <Dialog title={waiting ? `Take ${e.first_name} off the waitlist?` : `End the enrollment of ${e.first_name}?`} onClose={onClose}>
      <form onSubmit={(x) => { x.preventDefault(); if (!save.isPending) save.mutate(); }}>
        {save.error && <Failed error={save.error} />}
        {!waiting && <p>{e.first_name} loses the places in every class still to come.{next && ` ${next.first_name} is next on the waitlist.`}{!e.place?.invoice_id && " Money that was paid is not given back by this."}</p>}
        {!waiting && <BillStays place={e.place} only={o.money === "here" && !can("billing.read")} />}
        <Field label="Reason" optional value={reason} onChange={(x) => setReason(x.target.value)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>{waiting ? "Take off" : "End enrollment"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Until when a free place is kept for somebody, and whom to call when they don't know. */
function Kept({ offer }: { offer: Schemas["Offer"] }) {
  const { kept_until_local: until, call } = offer;
  return <>
    {until ? `Kept until ${soon(dayOf(until))}, ${clockOf(until)}` : "Kept, message is going out"}
    {offer.not_told && <span className="line"><Problem>{!call ? "Could not be told, please call" : call.phone ? "Could not be told" : "Could not be told. No phone number on file."}</Problem></span>}
    {offer.not_told && call?.phone && <span className="line">Please call {call.name}, <a className="link" href={`tel:${call.phone}`}>{phone(call.phone).replaceAll(" ", "\u00a0")}</a></span>}
  </>;
}

/** The place that is kept for somebody goes to the next person who waits, or is free for everyone when nobody can take it. */
function GiveOn({ e, o, onClose }: { e: Enrolment; o: Detail; onClose: () => void }) {
  const [reason, setReason] = useState("");
  const child = e.birth_date && age(e.birth_date) < 18;
  const save = useChange((_: void, key) => ask(api.POST("/v1/enrolments/{id}/offer/end", { params: { path: { id: e.id } }, headers: key, body: { reason } })), () => { onClose(); return `${e.first_name} is off the waitlist.`; });
  const told = { them: " and is told.", other: `, and ${child ? `${e.first_name}'s parent` : `whoever books for ${e.first_name}`} is told.`, nobody: ". Harbor can't tell them. Please call." }[e.offer?.tells ?? "nobody"];
  const then = { offered: "The place is offered to the next person who can join.", desk: "It is too close to the start to offer the place to the next person. Call them, and enroll whoever comes.", free: "Nobody else is waiting who can join. The place becomes free for everyone." }[e.offer?.next ?? "offered"];
  return (
    <Dialog title={e.offer?.next !== "offered" ? `Free the place kept for ${e.first_name}?` : `Give the place kept for ${e.first_name} to the next person?`} onClose={onClose}>
      <form onSubmit={(x) => { x.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "reason") && <Failed error={save.error} />}
        <p>{e.first_name} goes off the waitlist of {o.name}{told} {then}</p>
        <Field label="Reason" hint="Only staff can read it." value={reason} error={wrong(save.error, "reason")} onChange={(x) => setReason(x.target.value)} />
        <footer><Button onClick={onClose}>Keep it</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!reason.trim()}>{e.offer?.next === "offered" ? "Give to the next person" : "Free the place"}</Button></footer>
      </form>
    </Dialog>
  );
}

function LevelForm({ e, o, onClose }: { e: Enrolment; o: Detail; onClose: () => void }) {
  const levels = useLists(o.club_id).setup?.levels.filter((l) => l.group_id === o.group_id) ?? [];
  const [level, setLevel] = useState(o.level_taught_id ?? "");
  const [note, setNote] = useState("");
  const save = useChange((_: void, key) => ask(api.POST("/v1/programs/{id}/levels", { params: { path: { id: o.id } }, headers: key, body: { person_id: e.person_id, level_id: level, note: note || null } })), () => { onClose(); return `${e.first_name} passed ${levels.find((l) => l.id === level)?.name}.`; });
  return (
    <Dialog title={`${e.first_name} passed a level`} onClose={onClose}>
      <form onSubmit={(x) => { x.preventDefault(); if (!save.isPending) save.mutate(); }}>
        {save.error && <Failed error={save.error} />}
        <Choose label="Level" value={level} onChange={(x) => setLevel(x.target.value)}><option value="">Choose a level</option>{levels.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}</Choose>
        <Field label="Note" optional value={note} onChange={(x) => setNote(x.target.value)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!level}>Record it</Button></footer>
      </form>
    </Dialog>
  );
}

function CancelProgram({ o, onClose }: { o: Detail; onClose: () => void }) {
  const [reason, setReason] = useState(""), [tell, setTell] = useState(true);
  const heard = heardOf(o.coaches, useInstructors().data ?? []);
  const body: Schemas["OfferingForm"] = { season_id: o.season_id, activity_id: o.activity_id, name: o.name, description: o.description, level_taught_id: o.level_taught_id, level_needed_id: o.level_needed_id, min_age: o.min_age, max_age: o.max_age, capacity: o.capacity, waitlist_size: o.waitlist_size, timing: o.timing, team_size: o.team_size, win_points: o.win_points, draw_points: o.draw_points, state: "cancelled", reason, ...(heard.told.length ? { tell_coaches: tell } : {}) };
  const save = useChange((_: void, key) => ask(api.PUT("/v1/programs/{id}", { params: { path: { id: o.id }, header: match(o.version) }, headers: key, body })), () => { onClose(); return `${o.name} is cancelled.`; });
  return (
    <Dialog title={`Cancel ${o.name}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        {loose(save.error, "reason") && <Failed error={save.error} />}
        <p>Every class still to come is cancelled, and {many(o.taken + o.waiting, "enrollment")} {o.taken + o.waiting === 1 ? "ends" : "end"}. {o.enrolments.some((e) => e.place?.invoice_id) ? <>Bills stay as they are, and nothing more on them is charged automatically. Find them in <Link className="link" to="/invoices?view=undecided">Invoices</Link>, to keep them or to take an amount off.</> : "Money that was paid is not given back by this."}</p>
        <Field label="Reason" hint="People who are enrolled can read it." value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        <TellCoaches heard={heard} checked={tell} onChange={setTell} />
        <footer><Button onClick={onClose}>Keep it</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!reason.trim()}>Cancel program</Button></footer>
      </form>
    </Dialog>
  );
}

function Teams({ o, act }: { o: Detail; act: (d: Doing) => void }) {
  const answer = useChange((a: { id: string; state: string }, key) => ask(api.POST("/v1/team-members/{id}/answer", { params: { path: { id: a.id } }, headers: key, body: { state: a.state } })), () => "Team saved.");
  const now = new Date();
  const writes = useMay("schedule.write"), books = useMay("bookings.write");
  return (
    <>
      <Section title="Table" aside={books && <TextButton onClick={() => act({ what: "team" })}>Add a team</TextButton>}>
        {answer.error && <Failed error={answer.error} />}
        {o.teams.length ? <div className="with-heads"><List label="Table" first="Team" rows={o.teams} id={(t) => t.id} name={(t) => t.name} sub={(t) => t.captain && `Captain ${t.captain}`} columns={[
          { name: "Played", right: true, cell: (t) => t.played }, { name: "Won", right: true, cell: (t) => t.won }, { name: "Drawn", right: true, cell: (t) => t.drawn }, { name: "Lost", right: true, cell: (t) => t.lost },
          { name: "Score", right: true, cell: (t) => `${t.scored} to ${t.conceded}` }, { name: "Points", right: true, phone: true, cell: (t) => <b>{t.points}</b> },
        ]} /></div> : <p className="quiet">No teams yet.</p>}
      </Section>
      <Section title="Games" aside={writes && o.teams.length > 1 && <TextButton onClick={() => act({ what: "game" })}>Add a game</TextButton>}>
        {o.games.length ? <List label="Games" first="Game" rows={o.games} id={(g) => g.id} name={(g) => g.name} sub={(g) => `${longDay(dayOf(g.starts_local))}, ${clockOf(g.starts_local)}${g.space ? `, ${g.space}` : ""}`} columns={[
          { name: "Score", right: true, phone: true, cell: (g) => (g.state === "cancelled" ? "Cancelled" : g.home_score != null ? <><b>{g.home_score} to {g.away_score}</b> {books && <TextButton onClick={() => act({ what: "score", game: g })}>Correct</TextButton>}</> : books && new Date(g.starts_at) <= now ? <Button small onClick={() => act({ what: "score", game: g })}>Add score</Button> : "To be played") },
        ]} /> : <p className="quiet">No games yet.</p>}
      </Section>
      <div className="teams">
        {o.teams.map((t) => {
          const players = t.players.filter((p) => ["playing", "invited"].includes(p.state));
          return (
            <Section key={t.id} title={t.name} aside={books && <TextButton onClick={() => act({ what: "invite", team: t })}>Invite a player</TextButton>}>
              {players.length ? <ul className="roster">{players.map((p) => <li key={p.id}><div>{p.name}<small>{p.state === "invited" ? "Invited, no answer yet" : p.person_id === t.captain_id ? "Captain" : ""}</small></div>{!books ? null : p.state === "invited" ? <><Button small onClick={() => answer.mutate({ id: p.id, state: "playing" })}>Accept</Button><Button small onClick={() => answer.mutate({ id: p.id, state: "declined" })}>Decline</Button></> : <Button small aria-label={`Take off ${p.name}`} onClick={() => answer.mutate({ id: p.id, state: "left" })}>Take off</Button>}</li>)}</ul> : <p className="quiet">Nobody yet.</p>}
            </Section>
          );
        })}
      </div>
    </>
  );
}

function TeamForm({ o, onClose }: { o: Detail; onClose: () => void }) {
  const [name, setName] = useState("");
  const [who, setWho] = useState<Someone | null>(null);
  const save = useChange((_: void, key) => ask(api.POST("/v1/programs/{id}/teams", { params: { path: { id: o.id } }, headers: key, body: { name, captain_id: who?.id ?? null } })), () => { onClose(); return `${name} plays in ${o.name}.`; });
  return (
    <Dialog title="Add a team" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name", "person_id") && <Failed error={save.error} />}
        <Field label="Name" value={name} error={wrong(save.error, "name")} onChange={(e) => setName(e.target.value)} />
        <PersonField label="Captain" optional hint="The captain plays too, and is enrolled in the league." value={who} error={wrong(save.error, "person_id")} onChange={setWho} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>Add team</Button></footer>
      </form>
    </Dialog>
  );
}

function InviteForm({ team, onClose }: { team: Schemas["Team"]; onClose: () => void }) {
  const [who, setWho] = useState<Someone | null>(null);
  const save = useChange((_: void, key) => ask(api.POST("/v1/teams/{id}/invites", { params: { path: { id: team.id } }, headers: key, body: { person_id: who!.id } })), () => { onClose(); return `${who!.name} is invited to ${team.name}.`; });
  return (
    <Dialog title={`Invite to ${team.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        <PersonField label="Player" value={who} onChange={setWho} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!who}>Invite</Button></footer>
      </form>
    </Dialog>
  );
}

function GameForm({ o, onClose }: { o: Detail; onClose: () => void }) {
  const lists = useLists(o.club_id);
  const [home, setHome] = useState(o.teams[0]!.id);
  const [away, setAway] = useState(o.teams[1]!.id);
  const [day, setDay] = useState<string | null>(null);
  const [time, setTime] = useState("19:00");
  const [space, setSpace] = useState(o.games.at(-1)?.space_id ?? "");
  const save = useChange((_: void, key) => ask(api.POST("/v1/programs/{id}/games", { params: { path: { id: o.id } }, headers: key, body: { home_team_id: home, away_team_id: away, starts_local: `${day}T${time}`, space_id: space || null } })), () => { onClose(); return "Game added. Both teams are booked into it."; });
  const teams = o.teams.map((t) => <option key={t.id} value={t.id}>{t.name}</option>);
  return (
    <Dialog title="Add a game" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "away_team_id", "space_id") && <Failed error={save.error} />}
        <div className="two">
          <Choose label="Home" value={home} onChange={(e) => setHome(e.target.value)}>{teams}</Choose>
          <Choose label="Away" value={away} error={home === away ? "Choose another team." : wrong(save.error, "away_team_id")} onChange={(e) => setAway(e.target.value)}>{teams}</Choose>
          <DateField label="Day" value={day} onChange={setDay} />
          <Field label="Starts at" type="time" step={300} value={time} onChange={(e) => setTime(e.target.value)} />
        </div>
        <Choose label="Where" value={space} error={wrong(save.error, "space_id")} onChange={(e) => setSpace(e.target.value)}><option value="">No room</option>{lists.spaces.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!day || home === away}>Add game</Button></footer>
      </form>
    </Dialog>
  );
}

function ScoreForm({ s, o, onClose }: { s: Schemas["ClassSession"]; o: Detail; onClose: () => void }) {
  const [home, setHome] = useState(String(s.home_score ?? ""));
  const [away, setAway] = useState(String(s.away_score ?? ""));
  const name = (id?: string | null) => o.teams.find((t) => t.id === id)?.name ?? "Team";
  const save = useChange((_: void, key) => ask(api.PUT("/v1/games/{id}/score", { params: { path: { id: s.id } }, headers: key, body: { home: Number(home), away: Number(away) } })), () => { onClose(); return "Score saved."; });
  return (
    <Dialog title={s.name} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        <div className="two"><Field label={name(s.home_team_id)} inputMode="numeric" value={home} onChange={(e) => setHome(e.target.value.replace(/\D/g, ""))} /><Field label={name(s.away_team_id)} inputMode="numeric" value={away} onChange={(e) => setAway(e.target.value.replace(/\D/g, ""))} /></div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={home === "" || away === ""}>Save score</Button></footer>
      </form>
    </Dialog>
  );
}
