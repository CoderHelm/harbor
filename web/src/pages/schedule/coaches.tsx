import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { count, many, money } from "../../format";
import { useMay } from "../../session";
import { Button, Choose, type Col, DateField, Dialog, Empty, Failed, LinkButton, List, Loading, Page, Problem, Rows, Section, TextButton, Views } from "../../ui";
import { ask, dayName, longDay, shortDay, useChange, useOneClub } from "./data";
import { when as toldAt } from "../settings/parts";
import { places } from "./grid";
import { clockOf, dayOf, monday, shift, span } from "./plan";
import { SessionPanel } from "./session";
import "../schedule.css";

type Cover = Schemas["Cover"];

function useCovers() {
  const { id } = useClub();
  return useQuery({ queryKey: ["schedule", "covers", id], queryFn: () => ask(api.GET("/v1/cover", { params: { query: { club_id: id || undefined } } })) });
}
/** How many classes wait for somebody to take them. */
export const useOpenCovers = () => useCovers().data?.filter((c) => c.state === "open").length;
function Tabs() {
  const writes = useMay("schedule.write"), open = useOpenCovers();
  return <Views label="Coaches" items={[{ to: "/coaches", name: "Everyone", end: true }, { to: "/coaches/cover", name: "Cover", waits: { count: open ?? 0, words: "without a coach" } }, ...(writes ? [{ to: "/coaches/pay", name: "Hours and pay" }] : [])]} />;
}

const lesson = { name: "Class", width: 160, sort: "name", cell: (c: Cover) => c.name };
const when: Col<Cover> = { key: "when", name: "When", width: 180, sort: "when", cell: (c) => `${dayName(c.on_date, true)}, ${shortDay(c.on_date)}, ${clockOf(c.starts_local)}`, phone: "below" };
/** `lead` is what the names of all clubs begin with. It says nothing here, so it only shows on hover. */
const club = (lead: string): Col<Cover> => ({ key: "club", name: "Club", width: 170, sort: "club", cell: (c) => <span title={c.club}>{c.club.slice(lead.length)}</span> });
const needs = (lead: string): Col<Cover>[] => [
  when,
  { key: "asked_by", name: "Cannot teach", width: 150, spare: 2, sort: "asked_by", cell: (c) => c.asked_by ?? <span className="quiet">No coach yet</span> },
  { key: "candidates", name: "Free and qualified", width: 170, sort: "candidates", cell: (c) => (c.candidates.length ? <span title={c.candidates.map((x) => x.name).join(", ")}>{c.candidates[0]!.name}{c.candidates.length > 1 && <span className="quiet"> and {c.candidates.length - 1} more</span>}</span> : <Problem>Nobody</Problem>) },
  club(lead),
  { key: "space", name: "Room", width: 100, spare: 1, held: (c) => c.space, cell: (c) => c.space },
];
const settled = (lead: string): Col<Cover>[] => [
  when, club(lead),
  { key: "teaches", name: "Teaches it", width: 180, cell: (c) => (c.state === "taken" ? c.taken_by : c.asked_by) ?? <span className="quiet">Nobody</span>, phone: "right" },
  { key: "instead", name: "In place of", width: 180, held: (c) => c.state === "taken" && !!c.asked_by, cell: (c) => (c.state === "taken" ? c.asked_by : null) },
];
/** The words that all of these names begin with. None when there is only one name. */
function leadOf(names: string[]) {
  const all = [...new Set(names)].map((n) => n.split(" ")), one = all[0] ?? [];
  if (all.length < 2) return "";
  let n = 0;
  while (all.every((words) => words.length > n + 1 && words[n] === one[n])) n++;
  return one.slice(0, n).map((w) => `${w} `).join("");
}
const by = { name: (c: Cover) => c.name, when: (c: Cover) => c.starts_local, club: (c: Cover) => c.club, asked_by: (c: Cover) => c.asked_by, candidates: (c: Cover) => c.candidates.length };
const wordsOf = (c: Cover) => `${c.name} ${c.club} ${c.asked_by ?? ""} ${c.taken_by ?? ""}`;
const toClass = (c: Cover) => `/schedule?day=${c.on_date}&class=${c.session_id}`;

/** Classes that need someone else, and who could take them. */
export function CoverBoard() {
  const q = useCovers();
  const [giving, setGiving] = useState<Cover>();
  const writes = useMay("schedule.write");
  const back = useChange((c: Cover, key) => ask(api.POST("/v1/cover/{id}/withdraw", { params: { path: { id: c.id } }, headers: key })), (c) => (c.asked_by ? `${c.asked_by} teaches ${c.name} after all.` : `Nobody is asked to take ${c.name} any more.`));
  const act: Col<Cover> = { key: "do", name: "What to do", width: 236, right: true, phone: "right", cell: (c) => <span className="row-actions"><Button small onClick={() => back.mutate(c)}>Not needed</Button><Button small onClick={() => setGiving(c)}>Choose coach</Button></span>, small: (c) => <Button small onClick={() => setGiving(c)}>Choose</Button> };
  const open = q.data?.filter((c) => c.state === "open") ?? [], done = q.data?.filter((c) => c.state !== "open") ?? [], lead = leadOf(q.data?.map((c) => c.club) ?? []);
  return (
    <Page title="Cover" about={q.data && (open.length ? `${many(open.length, "class needs", "classes need")} someone else.` : "Every class has its coach.")}>
      <Tabs />
      {back.error && <Failed error={back.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : (
        <>
          {open.length > 0 && (
            <Section title="Needs cover">
              <Rows<Cover> name="cover-open" label="Needs cover" rows={open} first={lesson} columns={writes ? [...needs(lead), act] : needs(lead)} by={by} sort="when" to={toClass} hint="Class, coach or club" words={wordsOf} />
            </Section>
          )}
          {done.length > 0 && (
            <Section title="Settled in the last two weeks">
              <Rows<Cover> name="cover-settled" label="Settled" rows={done} first={lesson} columns={settled(lead)} by={by} sort="-when" to={toClass} hint="Class, coach or club" words={wordsOf} />
            </Section>
          )}
          {!q.data.length && <Empty title="No cover needed">When a coach cannot teach, open the class in the timetable and ask for cover.</Empty>}
        </>
      )}
      {giving && <Give c={giving} onClose={() => setGiving(undefined)} />}
    </Page>
  );
}

function Give({ c, onClose }: { c: Cover; onClose: () => void }) {
  const [who, setWho] = useState(c.candidates[0]?.id ?? "");
  const take = useChange((_: void, key) => ask(api.POST("/v1/cover/{id}/take", { params: { path: { id: c.id } }, headers: key, body: { instructor_id: who } })), (now) => { onClose(); return `${now.taken_by} teaches ${c.name}.`; });
  return (
    <Dialog title={c.asked_by ? `Cover for ${c.asked_by}` : `A coach for ${c.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!take.isPending) take.mutate(); }}>
        {take.error && <Failed error={take.error} />}
        <p>{c.name} at {c.club}, {longDay(c.on_date)}, {span(c)}.</p>
        {c.note && <p className="quiet">{c.asked_by} says: {c.note}</p>}
        {c.candidates.length ? <Choose label="Who teaches it" value={who} onChange={(e) => setWho(e.target.value)}>{c.candidates.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</Choose>
          : <p>Nobody who is qualified is free then. Open the class to give it to someone with a reason, or to cancel it.</p>}
        <footer>{c.candidates.length ? <><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={take.isPending}>Give them the class</Button></> : <LinkButton kind="main" to={`/schedule?day=${c.on_date}&class=${c.session_id}`}>Open the class</LinkButton>}</footer>
      </form>
    </Dialog>
  );
}

type Line = { id: string; name: string; classes: number; minutes: number; came: number; sums: Map<string, number>; unpaid: number };

const paid = (r: Line) => [...r.sums].map(([c, n]) => money(n, c)).join(", ");
const lines: Col<Line>[] = [
  { key: "classes", name: "Classes", width: 120, right: true, sort: "classes", cell: (r) => count(r.classes), phone: "below", small: (r) => many(r.classes, "class", "classes") },
  { key: "hours", name: "Hours", width: 120, right: true, sort: "hours", cell: (r) => (r.minutes / 60).toLocaleString(undefined, { maximumFractionDigits: 2 }) },
  { key: "came", name: "People who came", width: 160, right: true, sort: "came", cell: (r) => count(r.came) },
  { key: "unpaid", name: "Without a rate", width: 150, right: true, sort: "unpaid", held: (r) => r.unpaid, cell: (r) => (r.unpaid ? <span className="quiet">{many(r.unpaid, "class", "classes")}</span> : null) },
  { key: "pay", name: "Pay", width: 170, right: true, sort: "pay", cell: (r) => paid(r) || <span className="quiet">No rate</span>, phone: "right" },
];
const order = { name: (r: Line) => r.name, classes: (r: Line) => r.classes, hours: (r: Line) => r.minutes, came: (r: Line) => r.came, unpaid: (r: Line) => r.unpaid, pay: (r: Line) => [...r.sums.values()].reduce((a, b) => a + b, 0) };

/** What was taught in a period, as payroll needs it. */
export function Payroll() {
  const { club, id } = useOneClub();
  const today = useToday(id);
  const [first, setFrom] = useState<string | null>(), [last, setTo] = useState<string | null>();
  const from = first === undefined ? `${today.slice(0, 8)}01` : first, to = last === undefined ? today : last;
  const q = useQuery({ queryKey: ["schedule", "payroll", id, from, to], enabled: Boolean(id && from && to), queryFn: () => ask(api.GET("/v1/payroll", { params: { query: { club_id: id, from: from!, to: to! } } })) });
  const rows = useMemo(() => {
    const out = new Map<string, Line>();
    for (const t of q.data ?? []) {
      let line = out.get(t.instructor_id);
      if (!line) out.set(t.instructor_id, line = { id: t.instructor_id, name: t.instructor, classes: 0, minutes: 0, came: 0, sums: new Map(), unpaid: 0 });
      line.classes++; line.minutes += t.minutes; line.came += t.came;
      if (t.amount_minor != null && t.currency) line.sums.set(t.currency, (line.sums.get(t.currency) ?? 0) + t.amount_minor); else line.unpaid++;
    }
    return [...out.values()].toSorted((a, b) => a.name.localeCompare(b.name));
  }, [q.data]);
  const [only, setOnly] = useState(false), without = useMemo(() => rows.filter((r) => r.unpaid), [rows]), unrated = without.reduce((n, r) => n + r.unpaid, 0);
  return (
    <Page title="Hours and pay" about={club && `Classes taught at ${club.name}, each at the rate of its day.`} actions={rows.length > 0 && <a className="button main" href={`/v1/payroll.csv?club_id=${id}&from=${from}&to=${to}`} download>Download for payroll</a>}>
      <Tabs />
      <div className="period"><DateField label="From" value={from} onChange={setFrom} /><DateField label="To" value={to} min={from ?? undefined} onChange={setTo} /></div>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : !rows.length ? <Empty title="Nothing was taught in these days" /> : (
        <>
          {unrated > 0 && <p className="over-table">{many(unrated, "class has", "classes have")} no rate, so {unrated === 1 ? "it is" : "they are"} not in the pay. <TextButton onClick={() => setOnly(!only)}>{only ? "Show everyone" : "Show only these coaches"}</TextButton></p>}
          <Rows<Line> name="payroll" label="Hours and pay" rows={only && unrated ? without : rows} first={{ name: "Coach", width: 240, sort: "name", cell: (r) => r.name }} columns={lines} by={order} sort="name" to={(r) => `/coaches/${r.id}`} hint="Find a coach" words={(r) => r.name} />
        </>
      )}
    </Page>
  );
}

/** What someone who teaches needs on a phone between two classes. */
export function MyDay() {
  const [day, setDay] = useState<string>();
  const [open, setOpen] = useState<string>();
  const looks = useMay("schedule.read");
  const q = useQuery({ queryKey: ["schedule", "my-day", day], queryFn: () => ask(api.GET("/v1/my-day", { params: { query: { date: day } } })), placeholderData: (before) => before });
  const today = useToday(q.data?.instructor?.club_ids[0]);
  const take = useChange((c: Cover, key) => ask(api.POST("/v1/cover/{id}/take", { params: { path: { id: c.id } }, headers: key, body: { instructor_id: q.data!.instructor!.id } })), (c) => `You teach ${c.name}.`);
  if (q.error) return <Page title="My day"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="My day"><Loading rows={5} /></Page>;
  const d = q.data, at = day ?? d.date;
  if (!d.instructor) return <Page title="My day"><Empty title="This page is for coaches" action={looks && <LinkButton to="/coaches">Go to coaches</LinkButton>}>Your sign in is not linked to a coach. Someone who runs the schedule can add your email to your coach page.</Empty></Page>;
  const live = d.sessions.filter((s) => s.state !== "cancelled");
  return (
    <Page title={at === today ? "My day" : longDay(at)} about={live.length ? `${many(live.length, "class", "classes")}, ${many(live.reduce((n, s) => n + s.taken, 0), "person", "people")}.` : "Nothing to teach."}>
      <nav className="days" aria-label="Days"><ol>{Array.from({ length: 7 }, (_, n) => shift(monday(at), n)).map((x) => (
        <li key={x}><button type="button" aria-current={x === at ? "date" : undefined} onClick={() => setDay(x)}><span><span className="long">{dayName(x)}</span><span className="short" aria-hidden="true">{dayName(x, true)}</span></span><b>{Number(x.slice(8))}</b>{d.busy_days.includes(x) && <span className="hidden">, you teach</span>}</button></li>
      ))}</ol></nav>
      {d.news.length > 0 && (
        <Section title="Changes to your classes"><List label="Changes to your classes" first="What changed" rows={d.news} id={(n) => n.id} name={(n) => n.text} columns={[{ name: "Told", quiet: true, cell: (n) => toldAt(n.said_at) }]} /></Section>
      )}
      {d.sessions.length > 0 && (
        <div className="section"><List label="Your classes" first="Class" rows={d.sessions} id={(s) => s.id} name={(s) => `${clockOf(s.starts_local)} ${s.name}`} sub={(s) => `${s.minutes} min, ${s.space ?? "no room"}`} to={looks ? (s) => `/schedule?day=${dayOf(s.starts_local)}&class=${s.id}` : undefined} open={(s) => setOpen(s.id)} columns={[{ name: "Booked", phone: true, right: true, cell: (s) => (s.state === "cancelled" ? "Cancelled" : places(s)) }]} /></div>
      )}
      {d.covers.length > 0 && (
        <Section title="Classes you could take over">
          {take.error && <Failed error={take.error} />}
          <List label="Classes you could take over" first="Class" rows={d.covers} id={(c) => c.id} name={(c) => c.name} sub={(c) => `${longDay(c.on_date)}, ${span(c)}, for ${c.asked_by}`} columns={[{ name: "Do", quiet: true, right: true, phone: true, cell: (c) => <Button small busy={take.isPending} onClick={() => take.mutate(c)}>Take it</Button> }]} />
        </Section>
      )}
      {looks && <p className="day-links"><Link className="link" to={`/coaches/${d.instructor.id}`}>Your page</Link></p>}
      {open && <SessionPanel key={open} id={open} own onClose={() => setOpen(undefined)} />}
    </Page>
  );
}
