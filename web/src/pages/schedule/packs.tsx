import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useMay } from "../../session";
import { date, many, moment } from "../../format";
import { Button, Choose, DateField, Dialog, Empty, Facts, Failed, Field, List, Loading, Problem, Section, Segments, SidePanel } from "../../ui";
import { ask, longDay, loose, match, useChange, wrong } from "./data";
import { dayOf } from "./plan";

type Pack = Schemas["Pack"];
type Line = Schemas["PackLine"];

export const packsOf = (person: string) => ({ queryKey: ["schedule", "person", person, "packs"], queryFn: () => ask(api.GET("/v1/people/{id}/packs", { params: { path: { id: person } } })) });

const left = (p: Pack) => (p.state === "usable" ? `${p.left} of ${p.sessions} left` : p.state === "used_up" ? <Problem>None left</Problem> : p.state === "past" ? <Problem>Ended {date(p.ends_on!)}</Problem> : <span className="quiet">Ended {date(p.ended_on!)}</span>);
const where = (p: Pack) => (p.every_club ? "Every club" : [p.club, ...p.other_clubs].filter(Boolean).join(", "));

/** The packs of a member, with what happened to each session behind them. */
export function Packs({ person, rows }: { person: { id: string }; rows: Pack[] }) {
  const [open, setOpen] = useState<string>();
  return (
    <Section title="Packs">
      <List label="Packs" first="Pack" rows={rows} id={(p) => p.id} name={(p) => p.name} open={(p) => setOpen(p.id)} current={open}
        sub={(p) => <>{p.person_id !== person.id && `Shared by ${p.person}. `}<span className="on-phone">{p.ends_on ? `Until ${date(p.ends_on)}` : "No end"}</span></>} columns={[
          { name: "Good at", cell: where },
          { name: "Until", cell: (p) => (p.ends_on ? date(p.ends_on) : <span className="quiet">No end</span>) },
          { name: "Left", right: true, phone: true, cell: left },
        ]} />
      {open && <PackPanel id={open} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

const kinds: Record<string, (l: Line) => string> = {
  before: (l) => `Carried over with ${many(l.sessions, "session")}`, bought: (l) => `Bought with ${many(l.sessions, "session")}`, brought: (l) => `Brought over with ${many(l.sessions, "session")}`,
  followed: () => "Updated from the current system", taken: (l) => l.class ?? "Used", given_back: (l) => `Given back${l.class ? `: ${l.class}` : ""}`,
  added: (l) => `${many(l.sessions, "session")} added`, taken_away: (l) => `${many(-l.sessions, "session")} taken away`,
  end_moved: (l) => (l.ends_now ? `Last day moved to ${date(l.ends_now)}` : "Last day taken off"), returned: () => "Given back at the desk", ended: () => "Ended",
};
const change = (l: Line) => { const n = l.sessions - l.used; return n === 0 ? "" : n > 0 ? `+${n}` : `\u2212${-n}`; };

/** One pack beside the list: what is left, and every session it ever gave or got back. */
function PackPanel({ id, onClose }: { id: string; onClose: () => void }) {
  const q = useQuery({ queryKey: ["schedule", "pack", id], queryFn: () => ask(api.GET("/v1/packs/{id}", { params: { path: { id } } })) });
  const [fixing, setFixing] = useState(false);
  const sees = useMay("desk.use");
  if (!q.data) return <SidePanel title="Pack" onClose={onClose}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={5} />}</SidePanel>;
  const { pack: p, lines, may_adjust } = q.data;
  return (
    <SidePanel title={p.name} about={p.person} onClose={onClose} foot={may_adjust && <Button onClick={() => setFixing(true)}>Correct</Button>}>
      <Facts rows={[
        ["Left", <>{left(p)}{p.used > 0 && <small>{p.used} used</small>}</>],
        ["Until", p.ends_on ? date(p.ends_on) : "No end"],
        ["Good at", where(p)],
        ["Bought", <>{date(p.bought_on)}{p.club && <small>{p.club}</small>}{sees && p.sale_id && <small><Link className="link" to={`/sales?sale=${p.sale_id}`}>See the sale</Link></small>}</>],
        ["Household", p.shared && "Can share it"],
        ["Sessions", p.runs_elsewhere && "Counted by the current system"],
      ]} />
      <Section title="History">
        <List label="History" first="What" rows={lines} id={(l) => String(l.number)} name={(l) => (kinds[l.kind] ?? (() => l.kind))(l)}
          sub={(l) => <>{l.starts_local && <span className="line">{longDay(dayOf(l.starts_local))}{l.used_by && `, ${l.used_by}`}</span>}{l.reason && <span className="line">{l.reason}</span>}<span className="line">{[moment(l.created_at), l.done_by].filter(Boolean).join(", ")}</span></>}
          columns={[{ name: "Sessions", right: true, phone: true, cell: change }]} />
      </Section>
      {fixing && <Correct pack={p} onClose={() => setFixing(false)} />}
    </SidePanel>
  );
}

type Way = "add" | "take" | "end" | "stop";

function Correct({ pack: p, onClose }: { pack: Pack; onClose: () => void }) {
  const [way, setWay] = useState<Way>("add");
  const [n, setN] = useState("1");
  const [endless, setEndless] = useState(!p.ends_on);
  const [day, setDay] = useState<string | null>(p.ends_on ?? null);
  const [reason, setReason] = useState("");
  const by = Number(n) || 0;
  const save = useChange((_: void, key) => ask(api.POST("/v1/packs/{id}/adjustments", {
    params: { path: { id: p.id }, header: match(p.version) }, headers: key,
    body: { reason, end: way === "stop", sessions: way === "add" ? by : way === "take" ? -by : null, ends_on: way === "end" ? (endless ? "" : day) : null },
  })), () => { onClose(); return `${p.name} is corrected.`; });
  const ready = reason.trim() && (way === "stop" || (way === "end" ? endless || day : by > 0));
  return (
    <Dialog title={`Correct ${p.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending && ready) save.mutate(); }} noValidate>
        {loose(save.error, "sessions", "ends_on", "reason") && <Failed error={save.error} />}
        <Segments<Way> label="What to change" value={way} onChange={setWay} options={[{ value: "add", name: "Add" }, { value: "take", name: "Take away" }, { value: "end", name: "Last day" }, { value: "stop", name: "End it" }]} />
        {(way === "add" || way === "take") && <Field label="Sessions" inputMode="numeric" value={n} error={wrong(save.error, "sessions")} hint={by > 0 ? `${many(Math.max(0, p.left + (way === "add" ? by : -by)), "session")} left then.` : undefined} onChange={(e) => setN(e.target.value.replace(/\D/g, "").slice(0, 4))} />}
        {way === "end" && <><Choose label="It ends" value={endless ? "never" : "on"} onChange={(e) => setEndless(e.target.value === "never")}><option value="on">On a day</option><option value="never">Never</option></Choose>{!endless && <DateField label="Last day" value={day} onChange={setDay} error={wrong(save.error, "ends_on")} />}</>}
        {way === "stop" && <p>{p.left > 0 ? `${many(p.left, "session is", "sessions are")} lost. ` : ""}What was used stays in the history. No money is given back here.</p>}
        <Field label="Reason" hint="It stays in the history." value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>{way === "stop" ? "End pack" : "Save"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** What the sessions of each published pack are for. */
export function PackCovers() {
  const q = useQuery({ queryKey: ["schedule", "pack-covers"], queryFn: () => ask(api.GET("/v1/schedule/pack-covers")) });
  const writes = useMay("schedule.write");
  const set = useChange(({ product, good_for }: { product: string; good_for: string }, key) => ask(api.PUT("/v1/schedule/pack-covers/{product_id}", { params: { path: { product_id: product } }, headers: key, body: { good_for } })), () => "Saved. It counts for packs sold from now on.");
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={4} />;
  const { packs, kinds: all } = q.data;
  if (!packs.length) return <Empty title="No packs published">Add a session pack under <Link className="link" to="/plans/pack">Products</Link>. Then choose here what its sessions are for.</Empty>;
  return (
    <>
      {set.error && <Failed error={set.error} />}
      <List label="Packs" rows={packs} first="Pack" id={(p) => p.product_id} name={(p) => p.name} columns={[
        { name: "Sessions are for", phone: true, cell: (p) => writes
          ? <select aria-label={`What sessions of ${p.name} are for`} value={p.good_for ?? ""} disabled={set.isPending} onChange={(e) => set.mutate({ product: p.product_id, good_for: e.target.value })}>{!p.good_for && <option value="" disabled>Choose</option>}{all.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</select>
          : all.find((k) => k.code === p.good_for)?.name ?? <Problem>Not chosen</Problem> },
      ]} />
    </>
  );
}
