import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { type Schemas } from "../../api";
import { useToday } from "../../club";
import { date, many } from "../../format";
import { useMay } from "../../session";
import { Button, Choose, DateField, Dialog, Effect, Empty, Failed, Field, List, Loading, Menu, Page, Problem, Section } from "../../ui";
import { useCan } from "../billing/shared";
import { Gaps } from "./class-form";
import { ask, clubLocal, clubMoment, loose, match, momentOf, useChange, useLists, useOneClub, useSetup, weekdays, wrong } from "./data";
import { PriceForm, priceOf } from "./enroll";
import { sayTime, shift } from "./plan";
import { until } from "./weekly";
import "../schedule.css";

export type Season = Schemas["SeasonOfferings"];
export type Offering = Schemas["Offering"];
export const states: Record<string, string> = { planned: "Planned", published: "Open", closed: "Closed", cancelled: "Cancelled" };

const when = (o: Offering) => (o.meets.length ? o.meets.slice(0, 2).map((m) => <span className="line" key={m.at_time + m.weekdays}>{weekdays(m.weekdays)}, {sayTime(m.at_time)} to {until(m.at_time, m.minutes)}</span>) : o.team_size ? "By game" : <Problem>No dates yet</Problem>);

const coaches = (o: Offering) => [...new Set(o.meets.map((m) => m.instructor).filter(Boolean))].join(", ");

/** Terms, camps and leagues: each season with what runs in it. */
export function Programs() {
  const { club, id } = useOneClub();
  const q = useQuery({ queryKey: ["schedule", "seasons", id], enabled: id !== "", queryFn: () => ask(api.GET("/v1/seasons", { params: { query: { club_id: id } } })) });
  const [doing, setDoing] = useState<{ what: "season" | "roll" | "program"; season?: Season } | { what: "price"; o: Offering }>();
  const writes = useMay("schedule.write");
  const today = useToday(id), can = useCan(id);
  const over = q.data?.filter((s) => s.ends_on < today) ?? [], now = q.data?.filter((s) => s.ends_on >= today) ?? [];
  const open = useChange((s: Season, key) => ask(api.PUT("/v1/seasons/{id}", { params: { path: { id: s.id }, header: match(s.version) }, headers: key, body: { ...season(s), state: "published" } })), (s) => `${s.name} is published.`);
  const people = now.flatMap((s) => s.offerings).reduce((n, o) => n + o.taken, 0);
  return (
    <Page title="Programs" about={q.data && now.length > 0 && `${many(people, "person", "people")} enrolled in ${many(now.flatMap((s) => s.offerings).length, "program")} at ${club?.name}.`} actions={writes && club && <Button kind="main" onClick={() => setDoing({ what: "season" })}>Add a season</Button>}>
      {open.error && <Failed error={open.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !q.data.length ? <Empty title="No programs yet" action={writes && <Button onClick={() => setDoing({ what: "season" })}>Add a season</Button>}>Lessons, camps and leagues run in seasons. People sign up once for all dates.</Empty> : (
        <div className="even">{[...now, ...over].map((s) => (
          <Section key={s.id} title={s.name} aside={writes && <Menu label={`Change ${s.name}`} words="Change" look="link" items={[{ name: "Add a program", do: () => setDoing({ what: "program", season: s }) }, { name: "Edit season", do: () => setDoing({ what: "season", season: s }) }, { name: "Copy to a new season", do: () => setDoing({ what: "roll", season: s }) }]} />}>
            <p className="season-line">{s.kind_name}, {date(s.starts_on)} to {date(s.ends_on)}. {club && opening(s, club.time_zone)}{writes && s.state === "planned" && <> <Button small busy={open.isPending} onClick={() => open.mutate(s)}>Publish season</Button></>}</p>
            {s.offerings.length ? <List label={s.name} first="Program" rows={s.offerings} id={(o) => o.id} to={(o) => `/programs/${o.id}`} name={(o) => o.name} sub={(o) => <>{ages(o)}<span className="on-phone">{when(o)}</span><span className="if-tight">{[priceOf(o), coaches(o)].filter(Boolean).join(", ")}</span></>} columns={[
              { name: "When", cell: (o) => when(o) },
              { name: "Coach", cell: coaches },
              { name: "Price", right: true, cell: (o) => priceOf(o) },
              { name: "Enrolled", phone: true, right: true, cell: (o) => <>{o.state === "cancelled" ? "Cancelled" : `${o.taken} of ${o.capacity}`}{o.kept > 0 && <small>{o.kept} kept</small>}{o.waiting > 0 && <small>{o.waiting} waiting</small>}</> },
            ]} /> : <p className="quiet">No programs in this season yet.</p>}
          </Section>
        ))}</div>
      )}
      {doing?.what === "season" && club && <SeasonForm club={club} s={doing.season} onClose={() => setDoing(undefined)} />}
      {doing?.what === "roll" && <RollForm s={doing.season!} onClose={() => setDoing(undefined)} />}
      {doing?.what === "program" && <ProgramForm season={doing.season!} onClose={() => setDoing(undefined)} onMade={(o) => can("billing.write") && setDoing({ what: "price", o })} />}
      {doing?.what === "price" && <PriceForm o={doing.o} added onClose={() => setDoing(undefined)} />}
    </Page>
  );
}

const season = (s: Schemas["Season"]): Schemas["SeasonForm"] => ({ club_id: s.club_id, kind: s.kind, name: s.name, starts_on: s.starts_on, ends_on: s.ends_on, follows_id: s.follows_id, returning_opens_at: s.returning_opens_at, members_open_at: s.members_open_at, everyone_opens_at: s.everyone_opens_at, state: s.state });
export const ages = (o: Offering) => [o.min_age != null && o.max_age != null ? `Ages ${o.min_age} to ${o.max_age}` : o.min_age != null ? `From ${o.min_age}` : o.max_age != null && `Up to ${o.max_age}`, o.level_taught, o.level_needed && `after ${o.level_needed}`].filter(Boolean).join(", ");

/** Who can sign up now, and who is next. */
function opening(s: Season, zone: string) {
  if (s.state === "planned") return "Only staff can see it.";
  if (s.state === "closed") return "Sign-up is closed.";
  const steps = [[s.returning_opens_at, `people from ${s.follows ?? "the season before"}`], [s.members_open_at, "members"], [s.everyone_opens_at, "everyone"]] as const;
  const next = steps.find(([at]) => at && new Date(at) > new Date());
  const now = steps.filter(([at]) => at && new Date(at) <= new Date()).at(-1);
  return `${now ? `Sign up is open for ${now[1]}` : next ? "Sign up is not open yet" : "Sign up is open for everyone"}${next ? `, for ${next[1]} from ${clubMoment(next[0]!, zone)}` : ""}.`;
}

/** A date and time field pair as one moment. Openings are thought of in days, so nine in the morning is filled in. */
function Opens({ label, hint, zone, value, onChange }: { label: string; hint?: string; zone: string; value: string | null; onChange: (at: string | null) => void }) {
  const at = value ? clubLocal(value, zone) : null;
  const set = (d: string | null, t: string) => onChange(d ? momentOf(`${d}T${t}`, zone) : null);
  return <div className="two"><DateField label={label} hint={hint} optional value={at?.slice(0, 10) ?? null} onChange={(d) => set(d, at?.slice(11, 16) ?? "09:00")} /><Field label="At" type="time" step={900} disabled={!at} value={at?.slice(11, 16) ?? "09:00"} onChange={(e) => e.target.value && set(at!.slice(0, 10), e.target.value)} /></div>;
}

function SeasonForm({ club, s, onClose }: { club: Schemas["Club"]; s?: Season; onClose: () => void }) {
  const kinds = useSetup().data?.season_kinds ?? [], zone = club.time_zone;
  const [form, setForm] = useState<Schemas["SeasonForm"]>(s ? season(s) : { club_id: club.id, kind: "term", name: "", starts_on: "", ends_on: "" });
  const set = (change: Partial<typeof form>) => setForm({ ...form, ...change });
  const save = useChange((_: void, key) => (s ? ask(api.PUT("/v1/seasons/{id}", { params: { path: { id: s.id }, header: match(s.version) }, headers: key, body: form })) : ask(api.POST("/v1/seasons", { headers: key, body: form }))), () => { onClose(); return s ? "Season saved." : `${form.name} is added. Only staff can see it.`; });
  return (
    <Dialog title={s ? `Edit ${s.name}` : "Add a season"} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name", "kind", "ends_on") && <Failed error={save.error} />}
        <div className="two">
          <Field label="Name" placeholder="Winter lessons" value={form.name} error={wrong(save.error, "name")} onChange={(e) => set({ name: e.target.value })} />
          <Choose label="Kind" value={form.kind} error={wrong(save.error, "kind")} onChange={(e) => set({ kind: e.target.value })}>{kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
          <DateField label="First day" value={form.starts_on || null} onChange={(d) => set({ starts_on: d ?? "" })} />
          <DateField label="Last day" value={form.ends_on || null} min={form.starts_on || undefined} error={wrong(save.error, "ends_on")} onChange={(d) => set({ ends_on: d ?? "" })} />
        </div>
        {form.follows_id && <Opens zone={zone} label="Opens for people from the previous season" value={form.returning_opens_at ?? null} onChange={(at) => set({ returning_opens_at: at })} />}
        <Opens zone={zone} label="Opens for members" hint="Anyone whose active membership is good at this club." value={form.members_open_at ?? null} onChange={(at) => set({ members_open_at: at })} />
        <Opens zone={zone} label="Opens for everyone" value={form.everyone_opens_at ?? null} onChange={(at) => set({ everyone_opens_at: at })} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!form.name.trim() || !form.starts_on || !form.ends_on}>{s ? "Save changes" : "Add season"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** The same season again: shown first with every date that will not fit, then made. */
function RollForm({ s, onClose }: { s: Season; onClose: () => void }) {
  const [name, setName] = useState("");
  const [from, setFrom] = useState<string | null>(shift(s.starts_on, 7 * Math.ceil((Date.parse(s.ends_on) - Date.parse(s.starts_on)) / 604_800_000)));
  const body = { name: name.trim() || s.name, starts_on: from ?? "" };
  const look = useQuery({ queryKey: ["schedule", "roll", s.id, from], enabled: Boolean(from), queryFn: () => ask(api.POST("/v1/seasons/{id}/roll", { params: { path: { id: s.id } }, body: { ...body, dry_run: true } })), retry: false });
  const save = useChange((_: void, key) => ask(api.POST("/v1/seasons/{id}/roll", { params: { path: { id: s.id } }, headers: key, body: { ...body, dry_run: false } })), (r) => { onClose(); return `${r.season?.name} is ready to review. Only staff can see it.`; });
  const error = save.error ?? look.error;
  return (
    <Dialog title={`Copy ${s.name}`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(error, "name", "starts_on") && <Failed error={error} />}
        <div className="two"><Field label="Name of the new season" value={name} error={wrong(save.error, "name")} onChange={(e) => setName(e.target.value)} /><DateField label="First day" value={from} error={wrong(error, "starts_on")} onChange={setFrom} /></div>
        {look.isPending && from ? <Loading rows={2} /> : look.data && <Effect title="What will be created"><p>{many(look.data.programs.length, "program")} with {many(look.data.sessions, "class", "classes")}, on the same weekdays and times. Everything is planned, so you can change it before people see it.</p><Gaps gaps={look.data.gaps} /></Effect>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim() || !look.data}>Create season</Button></footer>
      </form>
    </Dialog>
  );
}

const number = (text: string) => (text.trim() === "" ? null : Number(text.replace(/\D/g, "")));

export function ProgramForm({ season: s, o, onClose, onMade }: { season: Schemas["Season"]; o?: Offering; onClose: () => void; /** Asks for the price next. */ onMade?: (o: Offering) => void }) {
  const lists = useLists(s.club_id);
  const [form, setForm] = useState({ activity: o?.activity_id ?? "", name: o?.name ?? "", description: o?.description ?? "", taught: o?.level_taught_id ?? "", needed: o?.level_needed_id ?? "", min: String(o?.min_age ?? ""), max: String(o?.max_age ?? ""), places: String(o?.capacity ?? ""), wait: String(o?.waitlist_size ?? "5"), timing: o?.timing ?? "fixed", team: String(o?.team_size ?? "") });
  const set = (change: Partial<typeof form>) => setForm({ ...form, ...change });
  const group = lists.activities.find((a) => a.id === form.activity)?.group_id;
  const levels = lists.setup?.levels.filter((l) => l.group_id === group) ?? [];
  const body: Schemas["OfferingForm"] = { season_id: s.id, activity_id: form.activity, name: form.name, description: form.description || null, level_taught_id: form.taught || null, level_needed_id: form.needed || null, min_age: number(form.min), max_age: number(form.max), capacity: number(form.places) ?? 0, waitlist_size: number(form.wait) ?? 0, timing: form.timing, team_size: number(form.team), win_points: o?.win_points, draw_points: o?.draw_points, state: o?.state ?? (s.state === "published" ? "published" : null) };
  const save = useChange((_: void, key) => (o ? ask(api.PUT("/v1/programs/{id}", { params: { path: { id: o.id }, header: match(o.version) }, headers: key, body })) : ask(api.POST("/v1/programs", { headers: key, body }))), (made) => { onClose(); if (!o) onMade?.(made); return o ? "Program saved." : `${form.name} is added.`; });
  const own = ["activity_id", "name", "min_age", "max_age", "capacity", "waitlist_size", "level_taught_id", "level_needed_id", "team_size"];
  return (
    <Dialog title={o ? `Edit ${o.name}` : `Add to ${s.name}`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, ...own) && <Failed error={save.error} />}
        <div className="two">
          <Field label="Name" value={form.name} error={wrong(save.error, "name")} onChange={(e) => set({ name: e.target.value })} />
          <Choose label="Class" value={form.activity} error={wrong(save.error, "activity_id")} onChange={(e) => set({ activity: e.target.value, taught: "", needed: "" })}><option value="">Choose a class type</option>{lists.activities.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</Choose>
          <Field label="Places" inputMode="numeric" value={form.places} error={wrong(save.error, "capacity")} onChange={(e) => set({ places: e.target.value })} />
          <Field label="Places on the waitlist" inputMode="numeric" value={form.wait} error={wrong(save.error, "waitlist_size")} onChange={(e) => set({ wait: e.target.value })} />
          <Field label="Minimum age" optional inputMode="numeric" value={form.min} error={wrong(save.error, "min_age")} onChange={(e) => set({ min: e.target.value })} />
          <Field label="Maximum age" optional inputMode="numeric" value={form.max} error={wrong(save.error, "max_age")} onChange={(e) => set({ max: e.target.value })} />
          {levels.length > 0 && <><Choose label="Level taught" value={form.taught} onChange={(e) => set({ taught: e.target.value })}><option value="">Any</option>{levels.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}</Choose><Choose label="Level needed" value={form.needed} onChange={(e) => set({ needed: e.target.value })}><option value="">None</option>{levels.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}</Choose></>}
          <Choose label="Joining" value={form.timing} onChange={(e) => set({ timing: e.target.value })}><option value="fixed">Everyone starts on the first day</option><option value="rolling">Join at any time</option></Choose>
          <Field label="Players in a team" optional hint="Fill this in for a league." inputMode="numeric" value={form.team} error={wrong(save.error, "team_size")} onChange={(e) => set({ team: e.target.value })} />
        </div>
        <Field label="Description" optional value={form.description} onChange={(e) => set({ description: e.target.value })} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!form.name.trim() || !form.activity || !number(form.places)}>{o ? "Save changes" : "Add program"}</Button></footer>
      </form>
    </Dialog>
  );
}
