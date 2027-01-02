import { useQuery } from "@tanstack/react-query";
import { useDeferredValue, useMemo, useState } from "react";
import { useParams, useSearchParams } from "react-router";
import api, { type Schemas } from "../../api";
import { useClub } from "../../club";
import { count, length, many } from "../../format";
import { Area, Button, Choose, type Col, Dialog, Effect, Empty, Failed, Field, Group, Loading, MoneyField, Page, Rows, Section, Tick, Views } from "../../ui";
import { ask, dayName, loose, match, type Setup as Lists, shortDay, useChange, useOneClub, useSetup, wrong } from "./data";
import { PartsForm, PartsLine } from "./parts";
import { clockOf, dayOf } from "./plan";
import "../schedule.css";

type Activity = Lists["activities"][number];
type Space = Lists["spaces"][number];
type Rule = Lists["rules"][number];
const digits = (text: string) => text.replace(/\D/g, "");
const number = (text: string) => (text === "" ? null : Number(text));
const who: Record<string, string> = { members: "Members", everyone: "Everyone", staff: "Staff only" };
const cost: Record<string, string> = { none: "Nothing", lose_session: "The session is lost", fee: "A fee" };
const hours = (minutes: number) => (minutes === 0 ? "the start" : minutes % 1440 === 0 ? `${many(minutes / 1440, "day")} before` : minutes % 60 === 0 ? `${many(minutes / 60, "hour")} before` : `${many(minutes, "minute")} before`);

/** What a club teaches, where, and under which rules. */
export function ScheduleSetup() {
  const { "*": view = "" } = useParams();
  const { club, id } = useOneClub();
  const q = useSetup();
  const [query, setQuery] = useSearchParams(), asked = query.get("edit"), [adds, setAdds] = useState(false);
  const open = asked ? { what: view, id: asked === "new" ? undefined : asked } : adds ? { what: "qualification", id: undefined } : undefined;
  const setOpen = (what: string) => (what === "qualification" ? setAdds(true) : setQuery((q) => { q.set("edit", "new"); return q; }));
  const close = () => { setAdds(false); setQuery((q) => { q.delete("edit"); q.delete("parts"); return q; }, { replace: true }); };
  const s = q.data, divided = s?.spaces.find((x) => x.id === asked && x.club_id === id);
  const buttons: Record<string, string> = { "": "Add a class type", rooms: "Add a room", rules: "Add a rule", levels: "Add a level" };
  const titles: Record<string, string> = { "": "Class types", rooms: "Rooms", rules: "Booking rules", levels: "Levels and qualifications" };
  const lessons = useMemo((): Lesson[] => (s?.activities ?? []).filter((a) => !a.club_id || a.club_id === id).map((a) => { const h = here(a, id); return {
    id: a.id, name: a.name, group: s!.groups.find((g) => g.id === a.group_id)?.name ?? "", minutes: h.minutes, places: h.capacity, wait: a.waitlist_size, needs: s!.qualifications.find((k) => k.id === a.qualification_id)?.name ?? null, state: a.state === "retired" ? "Retired" : !h.offered ? "Not here" : a.club_id ? "Only here" : null }; }), [s, id]);
  if (!(view in titles)) return <Page title="Not found"><Empty title="There is nothing at this address" /></Page>;
  return (
    <Page title={titles[view]!} about={view === "rooms" && club ? `Where things take place at ${club.name}.` : undefined} actions={<Button kind="main" onClick={() => setOpen(view)}>{buttons[view]}</Button>}>
      <Views label="Set up" items={[{ to: "/schedule-setup", name: "Class types", end: true }, { to: "/schedule-setup/rooms", name: "Rooms" }, { to: "/schedule-setup/rules", name: "Booking rules" }, { to: "/schedule-setup/levels", name: "Levels and qualifications" }]} />
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !s ? <Loading rows={8} /> : view === "" ? (
        !s.activities.length ? <Empty title="Nothing to teach yet" action={<Button onClick={() => setOpen("")}>Add a class type</Button>}>Say once what a class is, how long it takes and who may come. Then put it on the schedule as often as you like.</Empty>
          : <Rows<Lesson> name="setup-classes" label="Class types" rows={lessons} first={{ name: "Class", width: 240, sort: "name", cell: (a) => a.name }} columns={lessonCols} by={lessonBy} sort="name" to={(a) => `/schedule-setup?edit=${a.id}`} hint="Find a class type" words={(a) => `${a.name} ${a.group} ${a.needs ?? ""}`} />
      ) : view === "rooms" ? (
        <Rooms rows={s.spaces.filter((r) => r.club_id === id)} kinds={s.space_kinds} />
      ) : view === "rules" ? (
        <Rows<Rule> name="setup-rules" label="Booking rules" rows={s.rules} first={{ name: "Rule", width: 240, sort: "name", cell: (r) => r.name }} columns={ruleCols} by={ruleBy} sort="name" to={(r) => `/schedule-setup/rules?edit=${r.id}`} hint="Find a rule" words={(r) => r.name} />
      ) : (
        <>
          {s.groups.map((g) => { const its = s.levels.filter((l) => l.group_id === g.id); return its.length > 0 && <Section key={g.id} title={`${g.name} levels`}><ol className="plain-rows">{its.map((l) => <li key={l.id}><b>{l.name}</b><span>Level {l.rank}</span></li>)}</ol></Section>; })}
          <Section title="Qualifications for coaches" aside={<button type="button" className="link" onClick={() => setOpen("qualification")}>Add a qualification</button>}>{s.qualifications.length ? <ul className="plain-rows">{s.qualifications.map((k) => <li key={k.id}><b>{k.name}</b></li>)}</ul> : <p className="quiet">None yet, so anyone can teach anything.</p>}</Section>
        </>
      )}
      {s && open?.what === "" && <ActivityForm s={s} a={s.activities.find((a) => a.id === open.id)} club={id} onClose={close} />}
      {s && open?.what === "rooms" && (query.get("parts") && divided ? <PartsForm key={divided.id} r={divided} spaces={s.spaces.filter((x) => x.club_id === id)} onClose={close} /> : <SpaceForm s={s} onParts={(x) => setQuery((q) => { q.set("edit", x); q.set("parts", "yes"); return q; })} r={s.spaces.find((r) => r.id === open.id)} club={id} onClose={close} />)}
      {s && open?.what === "rules" && <RuleForm r={s.rules.find((r) => r.id === open.id)} currency={club?.currency ?? "USD"} onClose={close} />}
      {s && (open?.what === "levels" || open?.what === "qualification") && <NameForm s={s} level={open.what === "levels"} onClose={close} />}
    </Page>
  );
}

const here = (a: Activity, club: string) => { const d = a.clubs.find((c) => c.club_id === club); return { offered: d?.offered ?? true, minutes: d?.minutes ?? a.minutes, capacity: d?.capacity ?? a.capacity }; };

type Lesson = { id: string; name: string; group: string; minutes: number; places: number; wait: number; needs: string | null; state: string | null };
const lessonCols: Col<Lesson>[] = [
  { key: "group", name: "Group", width: 160, sort: "group", cell: (a) => a.group, phone: "below" },
  { key: "minutes", name: "Length", width: 110, right: true, sort: "minutes", cell: (a) => length(a.minutes), phone: "right" },
  { key: "places", name: "Places", width: 100, right: true, sort: "places", cell: (a) => count(a.places) },
  { key: "wait", name: "Can wait", width: 110, right: true, sort: "wait", held: (a) => a.wait, cell: (a) => (a.wait ? count(a.wait) : null) },
  { key: "needs", name: "The coach needs", width: 220, sort: "needs", held: (a) => a.needs, cell: (a) => a.needs },
  { key: "state", name: "Offered", width: 130, sort: "state", held: (a) => a.state, cell: (a) => a.state },
];
const lessonBy = { name: (a: Lesson) => a.name, group: (a: Lesson) => a.group, minutes: (a: Lesson) => a.minutes, places: (a: Lesson) => a.places, wait: (a: Lesson) => a.wait, needs: (a: Lesson) => a.needs, state: (a: Lesson) => a.state };
const ruleCols: Col<Rule>[] = [
  { key: "default", name: "Used", width: 200, held: (r) => r.is_default, cell: (r) => (r.is_default ? <span className="quiet">When a class has no other</span> : null) },
  { key: "who", name: "Who may book", width: 140, cell: (r) => who[r.who], phone: "below" },
  { key: "opens", name: "Opens", width: 140, sort: "opens", cell: (r) => `${opensBefore(r)} before` },
  { key: "cancel", name: "Free to cancel until", width: 180, sort: "cancel", cell: (r) => hours(r.cancel_minutes), phone: "right" },
  { key: "late", name: "Cancelled late", width: 170, cell: (r) => cost[r.late_cancel] }, { key: "missed", name: "Missed", width: 170, cell: (r) => cost[r.no_show] },
];
/** "1 day and 1 hour", and "1 hour" when there are no whole days. */
const opensBefore = (r: Rule) => [(r.opens_days > 0 || r.opens_hours === 0) && many(r.opens_days, "day"), r.opens_hours > 0 && many(r.opens_hours, "hour")].filter(Boolean).join(" and ");
const ruleBy = { name: (r: Rule) => r.name, opens: (r: Rule) => r.opens_days * 24 + r.opens_hours, cancel: (r: Rule) => r.cancel_minutes };
const roomBy = { name: (r: Space) => r.name, holds: (r: Space) => r.holds ?? 0, kind: (r: Space) => r.kind, spots: (r: Space) => r.spots.filter((x) => x.open).length };

function Rooms({ rows, kinds }: { rows: Space[]; kinds: Lists["space_kinds"] }) {
  if (!rows.length) return <Empty title="No rooms yet">Add the rooms, courts and pools, and nothing can be planned twice in one place.</Empty>;
  const kind = (r: Space) => kinds.find((k) => k.code === r.kind)?.name;
  return <Rows<Space> name="setup-rooms" label="Rooms" rows={rows} first={{ name: "Room", width: 240, sort: "name", cell: (r) => r.name }} by={roomBy} sort="name" to={(r) => `/schedule-setup/rooms?edit=${r.id}`} hint="Find a room" words={(r) => `${r.name} ${kind(r) ?? ""}`} columns={[
    { key: "kind", name: "Kind", width: 160, sort: "kind", cell: kind, phone: "below" }, { key: "holds", name: "People", width: 100, right: true, sort: "holds", cell: (r) => (r.holds ? count(r.holds) : null), phone: "right", small: (r) => (r.holds ? many(r.holds, "person", "people") : null) },
    { key: "spots", name: "Spots to choose", width: 150, right: true, sort: "spots", held: (r) => r.spots.some((x) => x.open), cell: (r) => count(r.spots.filter((x) => x.open).length) },
    { key: "parts", name: "Parts", width: 180, held: (r) => r.floor_id ?? r.rows, cell: (r) => (r.floor_id ? `Part of ${rows.find((x) => x.id === r.floor_id)?.name ?? "another room"}` : r.rows ? many(rows.filter((x) => x.floor_id === r.id).length, "part") : null) },
    { key: "state", name: "Status", width: 110, held: (r) => r.state !== "open", cell: (r) => (r.state === "open" ? null : "Closed") },
  ]} />;
}

function ActivityForm({ s, a, club, onClose }: { s: Lists; a?: Activity; club: string; onClose: () => void }) {
  const { clubs } = useClub();
  const usual = s.rules.find((r) => r.is_default)?.id ?? "";
  const [f, setF] = useState({ name: a?.name ?? "", group: a?.group_id ?? "", kind: a?.kind ?? s.activity_kinds.find((k) => k.books === "place")?.code ?? "", description: a?.description ?? "", minutes: String(a?.minutes ?? 60), capacity: String(a?.capacity ?? 20), wait: String(a?.waitlist_size ?? 5), turn: String(a?.turnover_minutes ?? 0), min: String(a?.min_age ?? ""), max: String(a?.max_age ?? ""), rule: a?.rule_id ?? usual, needs: a?.qualification_id ?? "", covered: a?.entitlement ?? "", document: a?.document_needed ?? "", spots: a?.picks_spot ?? false, retired: a?.state === "retired", only: Boolean(a?.club_id) });
  const [group, setGroup] = useState("");
  const [differs, setDiffers] = useState(false);
  const set = (change: Partial<typeof f>) => setF({ ...f, ...change });
  const save = useChange(async (_: void, key) => {
    // The new group has a key of its own, so pressing again after an error does not add it twice.
    const group_id = f.group || (await ask(api.POST("/v1/activity-groups", { headers: { "idempotency-key": `${key["idempotency-key"]}-group` }, body: { name: group } }))).id;
    set({ group: group_id });
    const body: Schemas["ActivityForm"] = { group_id, kind: f.kind, club_id: f.only ? club : null, name: f.name, description: f.description || null, min_age: number(f.min), max_age: number(f.max), minutes: Number(f.minutes), capacity: Number(f.capacity), waitlist_size: Number(f.wait), turnover_minutes: Number(f.turn), rule_id: f.rule || null, qualification_id: f.needs || null, qualification_level: a?.qualification_level, entitlement: f.covered || null, document_needed: f.document || null, picks_spot: f.spots, retired: f.retired };
    return a ? ask(api.PUT("/v1/activities/{id}", { params: { path: { id: a.id }, header: match(a.version) }, headers: key, body })) : ask(api.POST("/v1/activities", { headers: key, body }));
  }, () => { onClose(); return a ? "Class saved. What is already on the schedule stays as it is." : `${f.name} can be put on the schedule.`; });
  // The server of before knows no list of them yet.
  const texts = s.documents ?? [];
  const own = ["name", "group_id", "minutes", "capacity", "waitlist_size", "turnover_minutes", "min_age", "max_age", "document_needed"];
  const n = (field: "minutes" | "capacity" | "wait" | "turn" | "min" | "max") => ({ inputMode: "numeric" as const, value: f[field], onChange: (e: { target: { value: string } }) => set({ [field]: digits(e.target.value) }) });
  if (differs && a) return <Differs a={a} club={clubs.find((c) => c.id === club)!} onClose={onClose} />;
  return (
    <Dialog title={a ? `Edit ${a.name}` : "Add a class type"} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, ...own) && <Failed error={save.error} />}
        <div className="two">
          <Field label="Name" value={f.name} error={wrong(save.error, "name")} onChange={(e) => set({ name: e.target.value })} />
          <Choose label="Group" value={f.group} error={wrong(save.error, "group_id")} onChange={(e) => set({ group: e.target.value })}><option value="">A new group</option>{s.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}</Choose>
          {!f.group && <Field label="Name of the new group" value={group} onChange={(e) => setGroup(e.target.value)} />}
          <Choose label="Kind" value={f.kind} onChange={(e) => set({ kind: e.target.value })}>{s.activity_kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
          <Field label="Minutes" {...n("minutes")} error={wrong(save.error, "minutes")} /><Field label="Places" {...n("capacity")} error={wrong(save.error, "capacity")} />
        </div>
        <Group title="Booking">
          <div className="two">
            <Choose label="Booking rule" hint="When people can book, until when they can cancel, and what it costs." value={f.rule} onChange={(e) => set({ rule: e.target.value })}>{!f.rule && <option value="">Choose a rule</option>}{s.rules.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
            <Field label="Places on the waitlist" {...n("wait")} error={wrong(save.error, "waitlist_size")} />
          </div>
          <Tick label="People choose their spot, such as a bike or a mat" checked={f.spots} onChange={(e) => set({ spots: e.target.checked })} />
        </Group>
        <Group title="Who may come">
          <div className="two">
            <Choose label="Covered by" hint="What a membership has to include. Without it, everybody whom the booking rule allows may come." value={f.covered} onChange={(e) => set({ covered: e.target.value })}><option value="">Nothing needed</option>{s.entitlements.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
            <Choose label="Document to sign" hint="Whoever has not signed it is asked to before they book." value={texts.find((d) => d.toLowerCase() === f.document.toLowerCase()) ?? f.document} error={wrong(save.error, "document_needed")} onChange={(e) => set({ document: e.target.value })}>
              <option value="">None</option>{f.document && !texts.some((d) => d.toLowerCase() === f.document.toLowerCase()) && <option value={f.document}>{f.document} (not published)</option>}{texts.map((d) => <option key={d} value={d}>{d}</option>)}
            </Choose>
            <Field label="Youngest" optional {...n("min")} error={wrong(save.error, "min_age")} /><Field label="Oldest" optional {...n("max")} error={wrong(save.error, "max_age")} />
          </div>
        </Group>
        <Group title="More">
          <Area label="About it" optional hint="People who book can read it." rows={2} value={f.description} onChange={(e) => set({ description: e.target.value })} />
          <div className="two">
            <Choose label="A coach needs" hint="Cover is offered only to coaches who have it." value={f.needs} onChange={(e) => set({ needs: e.target.value })}><option value="">Nothing</option>{s.qualifications.map((k) => <option key={k.id} value={k.id}>{k.name}</option>)}</Choose>
            <Field label="Minutes to clear the room" {...n("turn")} error={wrong(save.error, "turnover_minutes")} />
          </div>
          {!a && clubs.length > 1 && <Tick label={`Only at ${clubs.find((c) => c.id === club)?.name}`} checked={f.only} onChange={(e) => set({ only: e.target.checked })} />}
          {a && <Tick label="No longer offered" checked={f.retired} onChange={(e) => set({ retired: e.target.checked })} />}
          {a && !a.club_id && clubs.length > 1 && <p><button type="button" className="link" onClick={() => setDiffers(true)}>What is different at {clubs.find((c) => c.id === club)?.name}</button></p>}
        </Group>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!f.name.trim() || (!f.group && !group.trim())}>{a ? "Save changes" : "Add class type"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Only what one club does differently. Left empty, a value follows the class. */
function Differs({ a, club, onClose }: { a: Activity; club: { id: string; name: string }; onClose: () => void }) {
  const d = a.clubs.find((c) => c.club_id === club.id);
  const text = (v?: number | null) => String(v ?? "");
  const [f, setF] = useState({ offered: d?.offered ?? true, minutes: text(d?.minutes), capacity: text(d?.capacity), waitlist_size: text(d?.waitlist_size), turnover_minutes: text(d?.turnover_minutes) });
  const save = useChange((_: void, key) => ask(api.PUT("/v1/activities/{id}/club", { params: { path: { id: a.id } }, headers: key, body: { club_id: club.id, offered: f.offered, minutes: number(f.minutes), capacity: number(f.capacity), waitlist_size: number(f.waitlist_size), turnover_minutes: number(f.turnover_minutes), min_age: d?.min_age, max_age: d?.max_age, rule_id: d?.rule_id } })), () => { onClose(); return `Saved for ${club.name}.`; });
  const n = (field: "minutes" | "capacity" | "waitlist_size" | "turnover_minutes") => ({ inputMode: "numeric" as const, placeholder: String(a[field]), value: f[field], error: wrong(save.error, field), onChange: (e: { target: { value: string } }) => setF({ ...f, [field]: digits(e.target.value) }) });
  return (
    <Dialog title={`${a.name} at ${club.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "minutes", "capacity", "waitlist_size", "turnover_minutes") && <Failed error={save.error} />}
        <p>Fill in only what is different here.</p>
        <Tick label="Offered here" checked={f.offered} onChange={(e) => setF({ ...f, offered: e.target.checked })} />
        <div className="two"><Field label="Minutes" {...n("minutes")} /><Field label="Places" {...n("capacity")} /><Field label="Places on the waitlist" {...n("waitlist_size")} /><Field label="Minutes to clear the room" {...n("turnover_minutes")} /></div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}

/** What other minutes mean for what is booked in a room already, before they are saved. */
function Ahead({ id, ...minutes }: { id: string; setup_minutes: number; clearing_minutes: number }) {
  const asked = useDeferredValue(JSON.stringify(minutes));
  const q = useQuery({ queryKey: ["schedule", "ahead", id, asked], queryFn: () => ask(api.GET("/v1/spaces/{id}/ahead", { params: { path: { id }, query: JSON.parse(asked) as typeof minutes } })), placeholderData: (was) => was, retry: false });
  if (q.error) return loose(q.error, "setup_minutes", "clearing_minutes") ? <Failed error={q.error} /> : null;
  const a = q.data, said = (b: Schemas["BlockedBy"]) => `${b.name}, ${clockOf(b.starts_local)}`;
  if (!a?.keep && !a?.too_close) return null;
  return (
    <Effect title="What is booked already">
      <p>{many(a.keep, "booking ahead keeps", "bookings ahead keep")} the time around {a.keep === 1 ? "it" : "them"} as it is now. New ones get these minutes.</p>
      {a.too_close > 0 && <><p>{many(a.too_close, "booking stands", "bookings stand")} closer together than this, and {a.too_close === 1 ? "stays" : "stay"} where {a.too_close === 1 ? "it is" : "they are"}.{a.weekly > 0 && ` ${many(a.weekly, "weekly class goes", "weekly classes go")} on like that in the weeks to come.`}</p>
        <ul>{a.pairs.slice(0, 3).map((p) => <li key={p.one.id + p.other.id}>{dayName(dayOf(p.one.starts_local), true)}, {shortDay(dayOf(p.one.starts_local))}: {said(p.one)}, and then {said(p.other)}{p.one.space === p.other.space ? "" : ` on ${p.other.space}`}</li>)}{a.pairs.length > 3 && <li>And more like these.</li>}</ul></>}
    </Effect>
  );
}

function SpaceForm({ s, r, club, onParts, onClose }: { s: Lists; r?: Space; club: string; /** Opens the picture of this room. */ onParts: (id: string) => void; onClose: () => void }) {
  const [name, setName] = useState(r?.name ?? "");
  const [kind, setKind] = useState(r?.kind ?? s.space_kinds[0]?.code ?? "");
  const [holds, setHolds] = useState(String(r?.holds ?? ""));
  const [closed, setClosed] = useState(r?.state === "closed");
  const [rows, setRows] = useState(String(Math.max(0, ...(r?.spots ?? []).map((x) => x.row_no)) || ""));
  const [across, setAcross] = useState(String(Math.max(0, ...(r?.spots ?? []).map((x) => x.col_no)) || ""));
  const [touched, setTouched] = useState(false);
  const spots = touched ? Array.from({ length: Number(rows) * Number(across) }, (_, n) => ({ label: String(n + 1), row_no: Math.floor(n / Number(across)) + 1, col_no: (n % Number(across)) + 1, open: true })) : null;
  const [before, setBefore] = useState(String(r?.setup_minutes || "")), [after, setAfter] = useState(String(r?.clearing_minutes || ""));
  const around = { setup_minutes: Number(before), clearing_minutes: Number(after) }, body = { club_id: club, kind, name, holds: number(holds), closed, spots, ...around };
  const save = useChange((_: void, key) => (r ? ask(api.PUT("/v1/spaces/{id}", { params: { path: { id: r.id }, header: match(r.version) }, headers: key, body })) : ask(api.POST("/v1/spaces", { headers: key, body }))), () => { onClose(); return r ? "Room saved." : `${name} is added.`; });
  return (
    <Dialog title={r ? `Edit ${r.name}` : "Add a room"} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name", "holds", "setup_minutes", "clearing_minutes") && <Failed error={save.error} />}
        <Field label="Name" value={name} error={wrong(save.error, "name")} onChange={(e) => setName(e.target.value)} />
        <div className="two">
          <Choose label="Kind" value={kind} onChange={(e) => setKind(e.target.value)}>{s.space_kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
          <Field label="How many people fit" optional inputMode="numeric" value={holds} error={wrong(save.error, "holds")} onChange={(e) => setHolds(digits(e.target.value))} />
        </div>
        <div className="two">
          <Field label="Minutes to set up" optional hint="Kept free before each use." inputMode="numeric" placeholder="0" value={before} error={wrong(save.error, "setup_minutes")} onChange={(e) => setBefore(digits(e.target.value).slice(0, 3))} />
          <Field label="Minutes to clear" optional hint="Kept free after each use." inputMode="numeric" placeholder="0" value={after} error={wrong(save.error, "clearing_minutes")} onChange={(e) => setAfter(digits(e.target.value).slice(0, 3))} />
        </div>
        {r && (around.setup_minutes !== r.setup_minutes || around.clearing_minutes !== r.clearing_minutes) && <Ahead id={r.id} {...around} />}
        <fieldset className="which"><legend>Spots people can choose, such as bikes</legend><div className="two"><Field label="Rows" optional inputMode="numeric" value={rows} onChange={(e) => { setRows(digits(e.target.value).slice(0, 2)); setTouched(true); }} /><Field label="In each row" optional inputMode="numeric" value={across} onChange={(e) => { setAcross(digits(e.target.value).slice(0, 2)); setTouched(true); }} /></div></fieldset>
        {r?.state === "open" && <PartsLine r={r} spaces={s.spaces} onOpen={onParts} />}
        {r && <Tick label="Closed for good" checked={closed} onChange={(e) => setClosed(e.target.checked)} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>{r ? "Save changes" : "Add room"}</Button></footer>
      </form>
    </Dialog>
  );
}

function RuleForm({ r, currency, onClose }: { r?: Rule; currency: string; onClose: () => void }) {
  const [f, setF] = useState({ name: r?.name ?? "", who: r?.who ?? "members", opens: String(r?.opens_days ?? 14), hours: String(r?.opens_hours ?? 0), closes: String(r?.closes_minutes ?? 0), cancel: String((r?.cancel_minutes ?? 720) / 60), cutoff: String(r?.waitlist_cutoff_minutes ?? 60), late: r?.late_cancel ?? "lose_session", missed: r?.no_show ?? "lose_session" });
  const [fee, setFee] = useState<number | null>(r?.fee_minor ?? null);
  const set = (change: Partial<typeof f>) => setF({ ...f, ...change });
  const pays = f.late === "fee" || f.missed === "fee";
  const body = { name: f.name, who: f.who, opens_days: Number(f.opens), opens_hours: Number(f.hours), closes_minutes: Number(f.closes), cancel_minutes: Math.round(Number(f.cancel) * 60), waitlist_cutoff_minutes: Number(f.cutoff), late_cancel: f.late, no_show: f.missed, fee_minor: pays ? fee : null };
  const save = useChange((_: void, key) => (r ? ask(api.PUT("/v1/booking-rules/{id}", { params: { path: { id: r.id }, header: match(r.version) }, headers: key, body })) : ask(api.POST("/v1/booking-rules", { headers: key, body }))), () => { onClose(); return "Rule saved. It counts for every booking from now on."; });
  const own = ["name", "opens_days", "opens_hours", "closes_minutes", "cancel_minutes", "waitlist_cutoff_minutes", "fee_minor"];
  const choices = Object.entries(cost).map(([v, w]) => <option key={v} value={v}>{w}</option>);
  return (
    <Dialog title={r ? `Edit ${r.name}` : "Add a rule"} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, ...own) && <Failed error={save.error} />}
        <div className="two">
          <Field label="Name" value={f.name} error={wrong(save.error, "name")} onChange={(e) => set({ name: e.target.value })} />
          <Choose label="Who may book" hint={f.who === "members" ? "Members whose plan opens the club at the time of the class. A pack that covers the class counts too." : undefined} value={f.who} onChange={(e) => set({ who: e.target.value })}>{Object.entries(who).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
          <Field label="Opens, days before" inputMode="numeric" value={f.opens} error={wrong(save.error, "opens_days")} onChange={(e) => set({ opens: digits(e.target.value) })} />
          <Field label="Plus hours before" hint="1 day and 1 hour is 25 hours." inputMode="numeric" value={f.hours} error={wrong(save.error, "opens_hours")} onChange={(e) => set({ hours: digits(e.target.value) })} />
          <Field label="Closes, minutes before" inputMode="numeric" value={f.closes} error={wrong(save.error, "closes_minutes")} onChange={(e) => set({ closes: digits(e.target.value) })} />
          <Field label="Free to cancel, hours before" inputMode="decimal" value={f.cancel} error={wrong(save.error, "cancel_minutes")} onChange={(e) => set({ cancel: e.target.value.replace(/[^\d.]/g, "") })} />
          <Field label="Waitlist stops, minutes before" hint="After this nobody is moved up by surprise." inputMode="numeric" value={f.cutoff} error={wrong(save.error, "waitlist_cutoff_minutes")} onChange={(e) => set({ cutoff: digits(e.target.value) })} />
          <Choose label="Cancelling late costs" value={f.late} onChange={(e) => set({ late: e.target.value })}>{choices}</Choose>
          <Choose label="Not coming costs" value={f.missed} onChange={(e) => set({ missed: e.target.value })}>{choices}</Choose>
        </div>
        {pays && <MoneyField label="Fee" hint="Goes on the member's next bill." currency={currency} value={fee} onChange={setFee} error={wrong(save.error, "fee_minor")} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!f.name.trim() || (pays && fee === null)}>{r ? "Save changes" : "Add rule"}</Button></footer>
      </form>
    </Dialog>
  );
}

function NameForm({ s, level, onClose }: { s: Lists; level: boolean; onClose: () => void }) {
  const [name, setName] = useState("");
  const [group, setGroup] = useState(s.levels[0]?.group_id ?? s.groups[0]?.id ?? "");
  const save = useChange<void, unknown>((_, key) => (level ? ask(api.POST("/v1/levels", { headers: key, body: { group_id: group, name } })) : ask(api.POST("/v1/qualifications", { headers: key, body: { name } }))), () => { onClose(); return `${name} is added.`; });
  return (
    <Dialog title={level ? "Add a level" : "Add a qualification"} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "name") && <Failed error={save.error} />}
        {level && <Choose label="Group" value={group} onChange={(e) => setGroup(e.target.value)}>{s.groups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}</Choose>}
        <Field label="Name" hint={level ? "It goes above the levels the group has." : undefined} value={name} error={wrong(save.error, "name")} onChange={(e) => setName(e.target.value)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim() || (level && !group)}>Add</Button></footer>
      </form>
    </Dialog>
  );
}
