import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useParams } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { date, money } from "../../format";
import { Area, Aside, Button, Choose, Columns, DateField, Dialog, Empty, Failed, Field, LinkButton, List, Loading, MoneyField, Page, Problem, Section, TextButton, Tick } from "../../ui";
import { ask, longDay, loose, match, useChange, useSetup, weekdayName, wrong } from "./data";
import { places } from "./grid";
import { dayOf, shift, span } from "./plan";
import "../schedule.css";

type Detail = Schemas["InstructorDetail"];

/** One coach: what comes next, what they may teach, their hours, and pay for those who may see it. */
export function Coach() {
  const { id = "" } = useParams();
  const { clubs } = useClub();
  const q = useQuery({ queryKey: ["schedule", "instructor", id], queryFn: () => ask(api.GET("/v1/instructors/{id}", { params: { path: { id } } })) });
  const [doing, setDoing] = useState<"edit" | "holds" | "hours" | "away" | "rate">();
  const today = useToday(q.data?.club_ids[0]);
  const drop = useChange((held: string, key) => ask(api.POST("/v1/instructor-qualifications/{id}/end", { params: { path: { id: held } }, headers: key })), () => "Qualification removed.");
  const back = useChange((away: string, key) => ask(api.POST("/v1/instructor-away/{id}/end", { params: { path: { id: away } }, headers: key })), () => "Time away taken back.");
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such coach" action={<LinkButton to="/coaches">Go to coaches</LinkButton>} /></Page>;
  if (q.error) return <Page title="Coach"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Coach"><Loading rows={8} /></Page>;
  const i = q.data, failed = drop.error ?? back.error;
  const close = () => setDoing(undefined);
  const nameOf = (club: string) => clubs.find((c) => c.id === club)?.name;
  // Pay is there only for someone who may change this coach.
  const writes = i.rates != null;
  const where = i.club_ids.map(nameOf).filter(Boolean).join(" and ");
  return (
    <Page title={i.name} initials={i.name} about={i.state === "left" ? "No longer teaches." : where && `Teaches at ${where}.`} actions={writes && <Button kind="main" onClick={() => setDoing("edit")}>Edit details</Button>}>
      {failed && <Failed error={failed} />}
      <Columns aside={<>
        {i.has_photo && <img className="portrait" src={`/v1/instructors/${i.id}/photo?v=${i.version}`} alt={i.name} />}
        {i.bio && <Aside title="About"><p>{i.bio}</p></Aside>}
        <Aside title="Bookable hours">
          {i.hours.length ? <ul>{i.hours.map((h) => <li key={h.club_id + h.weekday + h.from}>{weekdayName(h.weekday)}, {h.from} to {h.to}{i.club_ids.length > 1 && <small>{nameOf(h.club_id)}</small>}</li>)}</ul> : <p className="quiet">None, so nobody can book their time</p>}
          {writes && <TextButton onClick={() => setDoing("hours")}>Change hours</TextButton>}
        </Aside>
        <Aside title="Away">
          {/* The end is the midnight after the last day. */}
          {i.away.length ? <ul>{i.away.map((a) => <li key={a.id}>{date(a.starts_at.slice(0, 10))} to {date(new Date(new Date(a.ends_at).getTime() - 43_200_000).toISOString().slice(0, 10))}<small>{a.reason && `${a.reason}. `}{writes && <TextButton onClick={() => back.mutate(a.id)}>Take back</TextButton>}</small></li>)}</ul> : <p className="quiet">Nothing planned</p>}
          {writes && <TextButton onClick={() => setDoing("away")}>Add time away</TextButton>}
        </Aside>
      </>}>
        <Section title="Next classes">
          {i.sessions.length ? <List label="Next classes" first="Class" rows={i.sessions.slice(0, 12)} id={(s) => s.id} name={(s) => s.name} to={(s) => `/schedule?day=${dayOf(s.starts_local)}&class=${s.id}`} sub={(s) => `${longDay(dayOf(s.starts_local))}, ${span(s)}`} columns={[
            { name: "Room", cell: (s) => s.space ?? "No room" }, { name: "Booked", phone: true, right: true, cell: (s) => (s.state === "planned" ? "Planned" : places(s)) },
          ]} /> : <p className="quiet">None planned.</p>}
        </Section>
        <Section title="May teach" aside={writes && <TextButton onClick={() => setDoing("holds")}>Add a qualification</TextButton>}>
          {i.qualifications.length ? <List label="May teach" first="Qualification" rows={i.qualifications} id={(h) => h.id} name={(h) => h.name} sub={(h) => [h.level > 1 && `Level ${h.level}`, h.club_id ? `only at ${nameOf(h.club_id)}` : clubs.length > 1 && "every club"].filter(Boolean).join(", ")} columns={[
            { name: "Valid", phone: true, cell: (h) => (!h.expires_on ? "Does not run out" : h.expires_on < today ? <Problem>Ran out on {date(h.expires_on)}</Problem> : h.expires_on <= shift(today, 30) ? <Problem>Until {date(h.expires_on)}</Problem> : `Until ${date(h.expires_on)}`) },
            { name: "Do", quiet: true, right: true, cell: (h) => writes && <Button small aria-label={`Remove ${h.name}`} onClick={() => drop.mutate(h.id)}>Remove</Button> },
          ]} /> : <p className="quiet">Nothing recorded, so they can only teach classes that need no qualification.</p>}
        </Section>
        {i.rates && <Section title="Pay" aside={<TextButton onClick={() => setDoing("rate")}>Set a rate</TextButton>}>
          {i.rates.length ? <List label="Pay" first="For" rows={i.rates} id={(r) => r.id} name={(r) => r.activity ?? "Everything they teach"} sub={(r) => `From ${date(r.starts_on)}`} columns={[{ name: "Rate", right: true, phone: true, cell: (r) => `${money(r.amount_minor, r.currency)} ${r.basis === "hour" ? "an hour" : "a class"}` }]} /> : <p className="quiet">No rate yet.</p>}
        </Section>}
      </Columns>
      {doing === "edit" && <Profile i={i} onClose={close} />}
      {doing === "holds" && <HoldsForm i={i} onClose={close} />}
      {doing === "hours" && <HoursForm i={i} onClose={close} />}
      {doing === "away" && <AwayForm i={i} today={today} onClose={close} />}
      {doing === "rate" && <RateForm i={i} today={today} onClose={close} />}
    </Page>
  );
}

export function Profile({ i, onClose }: { i?: Detail; onClose: () => void }) {
  const { clubs, id } = useClub();
  const [name, setName] = useState(i?.name ?? "");
  const [bio, setBio] = useState(i?.bio ?? "");
  const [at, setAt] = useState<string[]>(i?.club_ids ?? (id ? [id] : clubs.length === 1 ? [clubs[0]!.id] : []));
  const [email, setEmail] = useState("");
  const [left, setLeft] = useState(i?.state === "left");
  const [photo, setPhoto] = useState<File>();
  const body = { name, bio: bio || null, club_ids: at, staff_email: email || null, left };
  const save = useChange(async (_: void, key) => {
    const made = i ? await ask(api.PUT("/v1/instructors/{id}", { params: { path: { id: i.id }, header: match(i.version) }, headers: key, body })) : await ask(api.POST("/v1/instructors", { headers: key, body }));
    if (!photo) return true;
    return (await fetch(`/v1/instructors/${made.id}/photo`, { method: "PUT", headers: { "x-harbor-request": "1", "content-type": photo.type }, body: photo })).ok;
  }, (whole) => { onClose(); return !whole ? "Saved, but not the photo. Use a JPEG, PNG or WebP of at most one megabyte." : i ? "Changes saved." : `${name} is added.`; });
  return (
    <Dialog title={i ? `Edit ${i.name}` : "Add a coach"} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name", "club_ids", "staff_email") && <Failed error={save.error} />}
        <Field label="Name" value={name} error={wrong(save.error, "name")} autoComplete="off" onChange={(e) => setName(e.target.value)} />
        <Area label="About them" optional hint="People who book can read it." value={bio} onChange={(e) => setBio(e.target.value)} />
        <Field label="Photo" optional type="file" accept="image/jpeg,image/png,image/webp" onChange={(e) => setPhoto(e.target.files?.[0])} />
        <fieldset className="which"><legend>Teaches at</legend>{clubs.map((c) => <Tick key={c.id} label={c.name} checked={at.includes(c.id)} onChange={(e) => setAt(e.target.checked ? [...at, c.id] : at.filter((x) => x !== c.id))} />)}{wrong(save.error, "club_ids") && <p className="wrong">{wrong(save.error, "club_ids")}</p>}</fieldset>
        <Field label="Email they sign in with" optional type="email" hint={i?.staff_user_id ? "They can sign in already. Fill this in only to change it." : "With it they see their own day."} value={email} error={wrong(save.error, "staff_email")} autoComplete="off" onChange={(e) => setEmail(e.target.value)} />
        {i && <Tick label="No longer teaches" checked={left} onChange={(e) => setLeft(e.target.checked)} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>{i ? "Save changes" : "Add coach"}</Button></footer>
      </form>
    </Dialog>
  );
}

function HoldsForm({ i, onClose }: { i: Detail; onClose: () => void }) {
  const { clubs } = useClub();
  const kinds = useSetup().data?.qualifications ?? [];
  const [what, setWhat] = useState("");
  const [level, setLevel] = useState("1");
  const [club, setClub] = useState("");
  const [until, setUntil] = useState<string | null>(null);
  const save = useChange((_: void, key) => ask(api.POST("/v1/instructors/{id}/qualifications", { params: { path: { id: i.id } }, headers: key, body: { qualification_id: what, level: Number(level) || 1, club_id: club || null, expires_on: until } })), () => { onClose(); return "Qualification added."; });
  return (
    <Dialog title={`A qualification for ${i.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        <div className="two">
          <Choose label="Qualification" value={what} onChange={(e) => setWhat(e.target.value)}><option value="">Choose one</option>{kinds.map((k) => <option key={k.id} value={k.id}>{k.name}</option>)}</Choose>
          <Field label="Level" inputMode="numeric" value={level} onChange={(e) => setLevel(e.target.value.replace(/\D/g, ""))} />
        </div>
        {clubs.length > 1 && <Choose label="Counts at" value={club} onChange={(e) => setClub(e.target.value)}><option value="">Every club</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
        <DateField label="Runs out on" optional hint="After this day they are only put on a class with a reason." value={until} onChange={setUntil} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!what}>Add</Button></footer>
      </form>
    </Dialog>
  );
}

function HoursForm({ i, onClose }: { i: Detail; onClose: () => void }) {
  const { clubs } = useClub();
  const [rows, setRows] = useState(i.hours);
  const set = (n: number, change: Partial<(typeof rows)[number]>) => setRows(rows.map((r, m) => (m === n ? { ...r, ...change } : r)));
  const save = useChange((_: void, key) => ask(api.PUT("/v1/instructors/{id}/hours", { params: { path: { id: i.id } }, headers: key, body: { hours: rows } })), () => { onClose(); return "Hours saved."; });
  const mine = clubs.filter((c) => i.club_ids.includes(c.id));
  const more = () => { const last = rows.at(-1); setRows([...rows, { club_id: last?.club_id ?? i.club_ids[0]!, weekday: Math.min(7, (last?.weekday ?? 0) + 1), from: last?.from ?? "09:00", to: last?.to ?? "12:00" }]); };
  return (
    <Dialog title={`When people can book ${i.name}`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        {!rows.length && <p className="quiet">No hours yet.</p>}
        {rows.map((r, n) => (
          <div key={n} className="hours-row" role="group" aria-label={`Hours ${n + 1}`}>
            <Choose label="Day" value={r.weekday} onChange={(e) => set(n, { weekday: Number(e.target.value) })}>{[1, 2, 3, 4, 5, 6, 7].map((d) => <option key={d} value={d}>{weekdayName(d)}</option>)}</Choose>
            <Field label="From" type="time" step={900} value={r.from} onChange={(e) => set(n, { from: e.target.value })} />
            <Field label="Until" type="time" step={900} value={r.to} onChange={(e) => set(n, { to: e.target.value })} />
            {mine.length > 1 && <Choose label="Club" value={r.club_id} onChange={(e) => set(n, { club_id: e.target.value })}>{mine.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
            <Button small aria-label={`Remove hours ${n + 1}`} onClick={() => setRows(rows.filter((_, m) => m !== n))}>Remove</Button>
          </div>
        ))}
        <div><Button onClick={more}>Add hours</Button></div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save hours</Button></footer>
      </form>
    </Dialog>
  );
}

function AwayForm({ i, today, onClose }: { i: Detail; today: string; onClose: () => void }) {
  const [first, setFirst] = useState<string | null>(shift(today, 1));
  const [last, setLast] = useState<string | null>(shift(today, 1));
  const [reason, setReason] = useState("");
  const save = useChange((_: void, key) => ask(api.POST("/v1/instructors/{id}/away", { params: { path: { id: i.id } }, headers: key, body: { first_day: first!, last_day: last!, reason: reason || null } })), (now) => { onClose(); return now.uncovered ? `${i.name} is away then. ${now.uncovered === 1 ? "1 class needs" : `${now.uncovered} classes need`} someone else.` : `${i.name} is away then.`; });
  return (
    <Dialog title={`Time away for ${i.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        <div className="two"><DateField label="First day" value={first} onChange={(d) => { setFirst(d); if (d && (!last || last < d)) setLast(d); }} /><DateField label="Last day" value={last} min={first ?? undefined} onChange={setLast} /></div>
        <Field label="Reason" optional value={reason} onChange={(e) => setReason(e.target.value)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!first || !last}>Save time away</Button></footer>
      </form>
    </Dialog>
  );
}

function RateForm({ i, today, onClose }: { i: Detail; today: string; onClose: () => void }) {
  const setup = useSetup().data;
  const { clubs } = useClub();
  const currency = i.rates?.[0]?.currency ?? clubs.find((c) => i.club_ids.includes(c.id))?.currency ?? "USD";
  const [activity, setActivity] = useState("");
  const [basis, setBasis] = useState("session");
  const [sum, setSum] = useState<number | null>(null);
  const [from, setFrom] = useState<string | null>(today);
  const save = useChange((_: void, key) => ask(api.POST("/v1/instructors/{id}/rates", { params: { path: { id: i.id } }, headers: key, body: { activity_id: activity || null, basis, amount_minor: sum!, currency, starts_on: from! } })), () => { onClose(); return "Rate saved."; });
  return (
    <Dialog title={`Pay for ${i.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {save.error && <Failed error={save.error} />}
        <Choose label="For" value={activity} onChange={(e) => setActivity(e.target.value)}><option value="">Everything they teach</option>{setup?.activities.filter((a) => a.state === "offered").map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</Choose>
        <div className="two">
          <MoneyField label="Rate" currency={currency} value={sum} onChange={setSum} />
          <Choose label="Paid by the" value={basis} onChange={(e) => setBasis(e.target.value)}><option value="session">Class</option><option value="hour">Hour</option></Choose>
        </div>
        <DateField label="From" hint="Classes already taught keep the rate they had." value={from} onChange={setFrom} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={sum === null || !from}>Save rate</Button></footer>
      </form>
    </Dialog>
  );
}
