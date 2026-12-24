import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { Link } from "react-router";
import api, { type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { count, date, many, money } from "../../format";
import { useMay } from "../../session";
import { Button, Choose, DateField, Dialog, Empty, Failed, LinkButton, List, Loading, Page, Problem, Section, Views } from "../../ui";
import { Profile } from "./coach";
import { ask, dayName, type Instructor, longDay, useChange, useInstructors, useOneClub } from "./data";
import { when } from "../settings/parts";
import { places } from "./grid";
import { clockOf, dayOf, monday, shift, span } from "./plan";
import { SessionPanel } from "./session";
import "../schedule.css";

type Cover = Schemas["Cover"];

function useCovers() {
  const { id } = useClub();
  return useQuery({ queryKey: ["schedule", "covers", id], queryFn: () => ask(api.GET("/v1/cover", { params: { query: { club_id: id || undefined } } })) });
}
function Tabs() {
  const writes = useMay("schedule.write");
  const open = useCovers().data?.filter((c) => c.state === "open").length;
  return <Views label="Coaches" items={[{ to: "/coaches", name: "Everyone", end: true }, { to: "/coaches/cover", name: "Cover", count: open || undefined }, ...(writes ? [{ to: "/coaches/pay", name: "Hours and pay" }] : [])]} />;
}

const expiry = (i: Instructor, today: string) => {
  const soon = i.qualifications.filter((h) => h.expires_on && h.expires_on <= shift(today, 30)).toSorted((a, b) => a.expires_on!.localeCompare(b.expires_on!))[0];
  return soon && (soon.expires_on! < today ? `${soon.name} ran out on ${date(soon.expires_on!)}` : `${soon.name} runs out on ${date(soon.expires_on!)}`);
};

/** Everyone who teaches. */
export function Coaches() {
  const { club, id } = useClub();
  const q = useInstructors();
  const today = useToday();
  const [adding, setAdding] = useState(false);
  const [left, setLeft] = useState(false);
  const writes = useMay("schedule.write");
  const all = (q.data ?? []).filter((i) => !id || i.club_ids.includes(id));
  const rows = all.filter((i) => left || i.state === "active");
  const gone = all.filter((i) => i.state !== "active").length;
  return (
    <Page title="Coaches" about={q.data && all.length > 0 && `${many(all.length - gone, "person teaches", "people teach")}${club ? ` at ${club.name}` : ""}.`} actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Add a coach</Button>}>
      <Tabs />
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? <Empty title="Nobody teaches yet" action={writes && <Button onClick={() => setAdding(true)}>Add a coach</Button>}>Add the people who teach and what they may teach. Then they can be put on classes.</Empty> : (
        <List label="Coaches" rows={rows} id={(i) => i.id} to={(i) => `/coaches/${i.id}`} name={(i) => i.name} sub={(i) => (i.state === "left" ? "No longer teaches" : i.bio?.split(". ")[0]?.replace(/\.$/, ""))} columns={[
          { name: "May teach", cell: (i) => { const said = expiry(i, today); return <>{i.qualifications.map((h) => h.name).join(", ") || <span className="quiet">Nothing recorded</span>}{said && <small><Problem>{said}</Problem></small>}</>; } },
          { name: "Next seven days", right: true, phone: true, cell: (i) => (i.next_week ? many(i.next_week, "class", "classes") : "None") },
        ]} />
      )}
      {gone > 0 && <p className="more"><Button onClick={() => setLeft(!left)}>{left ? "Hide those who left" : `Show ${count(gone)} who left`}</Button></p>}
      {adding && <Profile onClose={() => setAdding(false)} />}
    </Page>
  );
}

/** Classes that need someone else, and who could take them. */
export function CoverBoard() {
  const q = useCovers();
  const [giving, setGiving] = useState<Cover>();
  const writes = useMay("schedule.write");
  const back = useChange((c: Cover, key) => ask(api.POST("/v1/cover/{id}/withdraw", { params: { path: { id: c.id } }, headers: key })), (c) => (c.asked_by ? `${c.asked_by} teaches ${c.name} after all.` : `Nobody is asked to take ${c.name} any more.`));
  const open = q.data?.filter((c) => c.state === "open") ?? [], done = q.data?.filter((c) => c.state !== "open") ?? [];
  return (
    <Page title="Cover" about={q.data && (open.length ? `${many(open.length, "class needs", "classes need")} someone else.` : "Every class has its coach.")}>
      <Tabs />
      {back.error && <Failed error={back.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : (
        <>
          {open.length > 0 && (
            <Section title="Needs cover">
              <div className="with-heads covers"><List label="Needs cover" first="Class" rows={open} id={(c) => c.id} name={(c) => c.name} sub={(c) => `${longDay(c.on_date)}, ${span(c)}`} columns={[
                { name: "Where", cell: (c) => <>{c.space ?? "No room"}<small>{c.club}</small></> },
                { name: "Cannot teach", cell: (c) => <>{c.asked_by ?? "No coach yet"}{c.note && <small>{c.note}</small>}</> },
                { name: "Free and qualified", cell: (c) => (c.candidates.length ? c.candidates.map((x) => x.name).join(", ") : <Problem>Nobody</Problem>) },
                { name: "Do", quiet: true, right: true, phone: true, cell: (c) => writes && <span className="row-actions"><Button small onClick={() => back.mutate(c)}>Not needed</Button><Button small onClick={() => setGiving(c)}>Choose someone</Button></span> },
              ]} /></div>
            </Section>
          )}
          {done.length > 0 && (
            <Section title="Settled in the last two weeks">
              <List label="Settled" first="Class" rows={done} id={(c) => c.id} name={(c) => c.name} sub={(c) => `${longDay(c.on_date)}, ${span(c)}`} columns={[
                { name: "What happened", phone: true, cell: (c) => (c.state === "taken" ? (c.asked_by ? `${c.taken_by} teaches for ${c.asked_by}` : `${c.taken_by} teaches it`) : c.asked_by ? `${c.asked_by} teaches it` : "Not needed") },
              ]} />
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
        <p>{c.name}, {longDay(c.on_date)}, {span(c)}.</p>
        {c.candidates.length ? <Choose label="Who teaches it" value={who} onChange={(e) => setWho(e.target.value)}>{c.candidates.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</Choose>
          : <p>Nobody who is qualified is free then. Open the class to give it to someone with a reason, or to cancel it.</p>}
        <footer>{c.candidates.length ? <><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={take.isPending}>Give them the class</Button></> : <LinkButton kind="main" to={`/schedule?day=${c.on_date}&class=${c.session_id}`}>Open the class</LinkButton>}</footer>
      </form>
    </Dialog>
  );
}

type Line = { id: string; name: string; classes: number; minutes: number; came: number; sums: Map<string, number>; unpaid: number };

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
  return (
    <Page title="Hours and pay" about={club && `Classes taught at ${club.name}, each at the rate of its day.`} actions={rows.length > 0 && <a className="button main" href={`/v1/payroll.csv?club_id=${id}&from=${from}&to=${to}`} download>Download for payroll</a>}>
      <Tabs />
      <div className="period"><DateField label="From" value={from} onChange={setFrom} /><DateField label="To" value={to} min={from ?? undefined} onChange={setTo} /></div>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : !rows.length ? <Empty title="Nothing was taught in these days" /> : (
        <List label="Hours and pay" rows={rows} id={(r) => r.id} to={(r) => `/coaches/${r.id}`} name={(r) => r.name} columns={[
          { name: "Classes", right: true, cell: (r) => count(r.classes) },
          { name: "Hours", right: true, cell: (r) => (r.minutes / 60).toLocaleString(undefined, { maximumFractionDigits: 2 }) },
          { name: "People who came", right: true, cell: (r) => count(r.came) },
          { name: "Pay", right: true, phone: true, cell: (r) => <>{[...r.sums].map(([c, n]) => money(n, c)).join(", ")}{r.unpaid > 0 && <small><Problem>{many(r.unpaid, "class", "classes")} without a rate</Problem></small>}</> },
        ]} />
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
    <Page title={at === today ? "Your day" : longDay(at)} about={live.length ? `${many(live.length, "class", "classes")}, ${many(live.reduce((n, s) => n + s.taken, 0), "person", "people")}.` : "Nothing to teach."}>
      <nav className="days" aria-label="Days"><ol>{Array.from({ length: 7 }, (_, n) => shift(monday(at), n)).map((x) => (
        <li key={x}><button type="button" aria-current={x === at ? "date" : undefined} onClick={() => setDay(x)}><span><span className="long">{dayName(x)}</span><span className="short" aria-hidden="true">{dayName(x, true)}</span></span><b>{Number(x.slice(8))}</b>{d.busy_days.includes(x) && <span className="hidden">, you teach</span>}</button></li>
      ))}</ol></nav>
      {d.news.length > 0 && (
        <Section title="Changes to your classes"><List label="Changes to your classes" first="What changed" rows={d.news} id={(n) => n.id} name={(n) => n.text} columns={[{ name: "Told", quiet: true, cell: (n) => when(n.said_at) }]} /></Section>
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
