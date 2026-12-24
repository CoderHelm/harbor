import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { ago, count, date, many } from "../../format";
import { Button, Dialog, Effect, Failed, Finish, List, Loading, Now, Problem, Section, TextButton, Tick } from "../../ui";
import { type Move, turnWords, useDo } from "./use";

type Kind = Schemas["ClassKind"];

/** Who runs each type of class, and the moment Harbor takes it over. */
export function Classes({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "classes"], queryFn: () => ask(api.GET("/v1/moves/{id}/classes", { params: { path: { id: m.id } } })), enabled: Boolean(m.club_id), refetchInterval: 60_000 });
  const [chosen, setChosen] = useState<string[]>([]);
  const [asking, setAsking] = useState(false);
  const take = useDo((activities: string[], key) => sure(() => api.POST("/v1/moves/{id}/turns", { params: { path: { id: m.id } }, headers: key, body: { what: "classes", activities, rehearsal: false, who: { people: [], plans: [], leave_out: [] } } })), () => { setAsking(false); setChosen([]); });
  const stop = useDo((turn: string, key) => ask(api.POST("/v1/moves/{id}/turns/{turn}/stop", { params: { path: { id: m.id, turn } }, headers: key })));
  if (!m.club_id) return <p className="quiet">Load the club first.</p>;
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const { kinds, parts } = q.data;
  const there = kinds.filter((k) => k.runner === "there"), picked = there.filter((k) => chosen.includes(k.activity_id));
  const turns = m.turns.filter((t) => t.what === "classes");
  const busy = turns.find((t) => ["switching", "returning"].includes(t.state));
  const failed = !busy && turns[0]?.failure ? turns[0] : undefined;
  const all = there.length > 0 && picked.length === there.length;
  const flip = (k: Kind) => setChosen(chosen.includes(k.activity_id) ? chosen.filter((c) => c !== k.activity_id) : [...chosen, k.activity_id]);
  const total = (of: "series" | "sessions" | "booked" | "waiting" | "without_coach" | "without_room") => picked.reduce((n, k) => n + k[of], 0);
  return (
    <>
      <div className="lead"><p>{!kinds.length ? "No class with a time ahead has come in for this club." : there.length === 0 ? "Harbor runs all classes of this club." : there.length === kinds.length ? "Your current system runs all classes. Names, descriptions and photographs are yours to write in Harbor already." : `Harbor runs ${kinds.length - there.length} of ${kinds.length} types of class.`}</p></div>
      {busy && <Now label="Progress" title={`${turnWords[busy.state]}: ${busy.name}`} action={busy.state === "switching" && <Button busy={stop.isPending} onClick={() => stop.mutate(busy.id)}>Stop</Button>}><p role="status">This takes a few seconds.{busy.state === "switching" && " If it is still here after a minute, stop it and try again. Until it is done, nothing has changed."}</p>{busy.failure && <p><Problem>{busy.failure}</Problem></p>}{stop.error && <Failed error={stop.error} />}</Now>}
      {failed && <Now label="Progress" title={`${turnWords[failed.state]}: ${failed.name}`} problem><p role="status"><Problem>{failed.failure} Nothing changed.</Problem></p></Now>}
      {kinds.length > 0 && (
        <Section title="Types of class" aside={there.length > 0 && <TextButton onClick={() => setChosen(all ? [] : there.map((k) => k.activity_id))}>{all ? "Choose none" : "Choose all"}</TextButton>}>
          <List
            headed label="Types of class" first="Class" rows={kinds} id={(k) => k.activity_id} name={(k) => (k.runner === "there" ? <Tick label={k.name} checked={chosen.includes(k.activity_id)} onChange={() => flip(k)} /> : k.name)}
            columns={[
              { name: "Weekly times", right: true, cell: (k) => count(k.series) },
              { name: "Classes ahead", right: true, cell: (k) => <>{count(k.sessions)}{k.without_coach + k.without_room > 0 && <small>{[k.without_coach && `${count(k.without_coach)} without a coach`, k.without_room && `${count(k.without_room)} without a room`].filter(Boolean).join(", ")}</small>}</> },
              { name: "Booked", right: true, cell: (k) => <>{count(k.booked)}{k.waiting > 0 && <small>{count(k.waiting)} waiting</small>}</> },
              { name: "Run by", phone: true, cell: (k) => <>{k.runner === "there" ? "Your current system" : "Harbor"}{k.runner === "here" && k.since && <small>since {date(k.since.slice(0, 10))}</small>}{k.incoming > 0 && <small><Problem>{many(k.incoming, "change")} still came from there</Problem></small>}</> },
            ]}
          />
        </Section>
      )}
      <Incoming move={m} />
      <Section title="Who writes what">
        <List headed label="Who writes what" first="Part of a class" rows={parts} id={(p) => p.part} name={(p) => p.part} columns={[{ name: "Before Harbor takes over", phone: true, wraps: true, cell: (p) => p.before }, { name: "After", cell: (p) => p.after }]} />
      </Section>
      {turns.length > 0 && (
        <Section title="Taken over so far">
          <List headed label="Taken over so far" first="Classes" rows={turns} id={(t) => t.id} name={(t) => t.name} to={(t) => `/move/club/${m.id}/switch/${t.id}`} columns={[{ name: "When", cell: (t) => ago(t.switched_at ?? t.started_at) }, { name: "By", cell: (t) => t.started_by }, { name: "Status", phone: true, right: true, cell: (t) => turnWords[t.state] }]} />
        </Section>
      )}
      {picked.length > 0 && <Finish actions={<><Button onClick={() => setChosen([])}>Clear</Button><Button kind="blue" onClick={() => setAsking(true)}>Take these over</Button></>}>{many(picked.length, "type of class", "types of class")} chosen</Finish>}
      {asking && (
        <Dialog title="Take these classes over" onClose={() => setAsking(false)}>
          <p>{picked.map((k) => k.name).join(", ")}</p>
          <Effect title="What comes along">
            <p>{many(total("series"), "weekly time")}, {many(total("sessions"), "class", "classes")} ahead, {many(total("booked"), "person", "people")} booked and {count(total("waiting"))} waiting, in the same order.</p>
            {total("without_coach") + total("without_room") > 0 && <p><Problem>{count(total("without_coach"))} without a coach and {count(total("without_room"))} without a room. You can settle that afterwards.</Problem></p>}
            <p>From then on staff change these classes in Harbor. What still comes from your current system is listed and not applied. You can give them back later.</p>
          </Effect>
          <p>Stop bookings for them in your current system first, and send one more delivery.</p>
          {take.error && <Failed error={take.error} />}
          <div className="actions"><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="blue" busy={take.isPending} onClick={() => take.mutate(picked.map((k) => k.activity_id))}>Take over now</Button></div>
        </Dialog>
      )}
    </>
  );
}

const told = (values: unknown) => Object.entries((values ?? {}) as Record<string, unknown>).filter(([k, v]) => v !== null && v !== "" && !k.endsWith("id")).map(([k, v]) => `${k.replaceAll("_", " ")} ${typeof v === "object" ? JSON.stringify(v) : String(v)}`).join(", ");

/** What still came from the current system for something Harbor runs. */
export function Incoming({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "incoming"], queryFn: () => ask(api.GET("/v1/moves/{id}/incoming", { params: { path: { id: m.id }, query: { limit: 100 } } })) });
  const settle = useDo((change: string, key) => ask(api.POST("/v1/moves/{id}/incoming/{change}/settle", { params: { path: { id: m.id, change } }, headers: key })));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data?.length) return null;
  return (
    <Section title="Still changed in your current system">
      <p>Harbor runs these now, so nothing of this was applied. Make the change in Harbor if it is right, and find out who still works there.</p>
      <List
        label="Still changed in your current system" first="What" rows={q.data} id={(i) => i.id} name={(i) => i.person ?? `${i.file.replaceAll("_", " ")} ${i.source_key}`} sub={(i) => told(i.values)}
        columns={[
          { name: "Came", cell: (i) => ago(i.first_at) },
          { name: "Member", cell: (i) => i.person_id && <Link className="link" to={`/members/${i.person_id}`}>Open</Link> },
          { name: "Settle", quiet: true, phone: true, right: true, cell: (i) => <TextButton disabled={settle.isPending} onClick={() => settle.mutate(i.id)}>Looked at<span className="hidden"> {i.person ?? i.source_key}</span></TextButton> },
        ]}
      />
      {settle.error && <Failed error={settle.error} />}
    </Section>
  );
}
