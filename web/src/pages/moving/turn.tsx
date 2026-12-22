import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { ago, count, date, many, money } from "../../format";
import { Area, Button, DateField, Dialog, Effect, Empty, Failed, Field, List, Loading, Menu, More, Now, Problem, Section, TextButton } from "../../ui";
import { addDays } from "../../ui/dates";
import { failure, match, type Move, other, type Turn, turnWords, useDo } from "./use";
import { Why } from "./why";

/** One switch, of the club, some people or some classes: what is left to do about it, and the way back. */
export function TurnView({ move: m, turn: id }: { move: Move; turn: string }) {
  const t = m.turns.find((o) => o.id === id);
  const [back, setBack] = useState(false);
  const go = useNavigate();
  const give = useDo((reason: string, key) => ask(api.POST("/v1/moves/{id}/turns/{turn}/back", { params: { path: { id: m.id, turn: id } }, headers: key, body: { reason } })), () => setBack(false));
  if (!t) return <Empty title="There is no such switch" action={<Button onClick={() => go(`/move/club/${m.id}/switch`)}>Go to the switch</Button>} />;
  const what = t.what === "club" ? "The whole club" : t.name;
  const live = t.state === "switched", bills = live && !t.rehearsal && t.what !== "classes";
  const busy = ["switching", "returning"].includes(t.state);
  return (
    <>
      <Now
        label="Where it stands" title={`${t.rehearsal ? "Rehearsal" : what}: ${turnWords[t.state]?.toLowerCase()}`} problem={bills && !t.confirmed_at}
        action={live && <Button onClick={() => setBack(true)}>Go back</Button>}
      >
        <p role={busy ? "status" : undefined}>
          {busy ? "This takes a few seconds. You can leave this page." : [t.switched_at && `Switched ${ago(t.switched_at)} by ${t.started_by}.`, t.returned_at && `Went back ${ago(t.returned_at)}: ${t.why_back}`, t.state === "stopped" && `${t.failure} Nothing changed.`].filter(Boolean).join(" ")}
        </p>
        {t.state === "returning" && t.failure && <p><Problem>{t.failure}</Problem></p>}
        {bills && !t.confirmed_at && <p><Problem>Harbor charges none of them until you confirm that your current system has stopped.</Problem></p>}
        {bills && t.confirmed_at && <p>{t.confirmed_by} confirmed {ago(t.confirmed_at)} that your current system bills none of them.</p>}
      </Now>
      {bills && <Off move={m} turn={t} />}
      {bills && <Unbilled move={m} turn={t} />}
      {["back"].includes(t.state) && t.what !== "classes" && !t.rehearsal && <Billed move={m} turn={t} />}
      {t.state === "back" && <Changes move={m} turn={t} />}
      {back && (
        <Why title="Go back" does="Go back" blue busy={give.isPending} error={give.error} onClose={() => setBack(false)} onSay={(r) => give.mutate(r)} hint={t.rehearsal ? "For a rehearsal, say so." : undefined}>
          <Effect>
            <p>Your current system runs {t.what === "club" ? "this club" : t.name} again. Staff can no longer change it in Harbor{t.what === "classes" ? "." : ", and Harbor charges nobody."}</p>
            <p>Harbor lists everything that was changed here since, for you to type in there. Nothing is lost.</p>
          </Effect>
        </Why>
      )}
    </>
  );
}

/** What the payments of these people still need. The confirmation is refused until it is settled or taken on by name. */
function Payments({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const { choose } = useClub();
  const club = m.club_id;
  const q = useQuery({ queryKey: ["moving", "ready", club, t.id], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/ready", { params: { path: { id: club! }, query: { turn: t.id } } })) });
  const left = q.data?.blockers.reduce((sum, b) => sum + b.count - b.accepted, 0) ?? 0;
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!club || !left) return null;
  return <p><Problem>{many(left, "thing")} about their payments {left === 1 ? "is" : "are"} still to be looked at.</Problem> <Link className="link" to={`/moving-payments/open${t.what === "people" ? `?turn=${t.id}` : ""}`} onClick={() => choose(club)}>See them</Link></p>;
}

function Off({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "off", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/payers", { params: { path: { id: m.id, turn: t.id } } })) });
  const [most, setMost] = useState(20);
  const [asking, setAsking] = useState(false);
  const off = useDo((payers: number, key) => ask(api.POST("/v1/moves/{id}/turns/{turn}/confirm", { params: { path: { id: m.id, turn: t.id } }, headers: key, body: { payers } })), () => setAsking(false));
  if (t.confirmed_at) return null;
  return (
    <Section title="Take them off the old billing" aside={<a href={`/v1/moves/${m.id}/turns/${t.id}/payers.csv`} download>Download the list</a>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
        <>
          <p>In your current system, stop the billing of each of these {many(q.data.length, "payer")}. Take out planned runs, retries and payment links too. Then say so here.</p>
          <List label="Take them off the old billing" first="Payer" rows={q.data.slice(0, most)} id={(p) => p.person_id} name={(p) => p.name} to={(p) => `/members/${p.person_id}`} sub={(p) => p.old_id && `Number ${p.old_id}`} columns={[
            { name: "Pays for", phone: true, cell: (p) => p.plans }, { name: "Goes on there", cell: (p) => p.stays && <Problem>{p.stays}</Problem> },
          ]} />
          {q.data.length > most && <More busy={false} load={() => setMost(most + 100)} />}
          <Payments move={m} turn={t} />
          <p><Button kind="blue" onClick={() => setAsking(true)}>They are all off</Button></p>
          {asking && (
            <Dialog title="Your current system bills none of them" onClose={() => setAsking(false)}>
              <Effect><p>Harbor may charge these {many(q.data.length, "payer")} from now on.</p><p><Problem>If your current system still bills one of them, that person pays twice.</Problem></p></Effect>
              {off.error && <Failed error={off.error} again={() => { off.reset(); q.refetch(); }} />}
              <div className="actions"><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="blue" busy={off.isPending} onClick={() => off.mutate(q.data.length)}>I have checked, they are off</Button></div>
            </Dialog>
          )}
        </>
      )}
    </Section>
  );
}

type Due = Schemas["Unbilled"];

function Unbilled({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "unbilled", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/unbilled", { params: { path: { id: m.id, turn: t.id } } })) });
  const [about, setAbout] = useState<{ due: Due[]; there: boolean }>();
  const [through, setThrough] = useState<string | null>(null);
  const [why, setWhy] = useState("");
  const say = useDo((body: Schemas["WhoBilled"], key) => ask(api.PUT("/v1/moves/{id}/turns/{turn}/unbilled", { params: { path: { id: m.id, turn: t.id } }, headers: key, body })), () => setAbout(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={3} />;
  const open = q.data.filter((d) => !d.reason);
  const start = (due: Due[], there: boolean) => { setAbout({ due, there }); setThrough(due[0]!.to); setWhy(""); say.reset(); };
  const submit = (e: FormEvent) => { e.preventDefault(); if (about && (!about.there || through)) say.mutate({ memberships: about.due.map((d) => d.membership_id), through: about.there ? through : null, reason: why }); };
  return (
    <Section title="Days nobody has billed" aside={open.length > 1 && <><TextButton onClick={() => start(open, true)}>All billed there</TextButton><TextButton onClick={() => start(open, false)}>Harbor bills all</TextButton></>}>
      {!q.data.length ? <p className="quiet">None. Every day is billed by one system.</p> : (
        <>
          <p>These days fell due, and Harbor knows of no bill for them. Look each up in your current system.</p>
          <List label="Days nobody has billed" first="Payer" rows={q.data} id={(d) => d.membership_id} name={(d) => d.payer} sub={(d) => d.plan} to={(d) => `/members/${d.person_id}`} columns={[
            { name: "Days", cell: (d) => <>{date(d.from)} to {date(d.to)}{d.gap && <small><Problem>Too old for a run. Bill the older days by hand.</Problem></small>}</> },
            { name: "Amount", right: true, cell: (d) => money(d.amount_minor, d.currency) },
            { name: "Who bills it", phone: true, right: true, cell: (d) => (d.reason ? <>Harbor<small>{d.reason}, {d.reason_by}</small></> : <Menu words="Say who" look="link" label={`Say who bills ${d.payer}`} items={[{ name: "Our current system did", do: () => start([d], true) }, { name: "Harbor should", do: () => start([d], false) }]} />) },
          ]} />
        </>
      )}
      {about && (
        <Dialog title={about.there ? "Your current system billed them" : "Harbor bills them"} onClose={() => setAbout(undefined)}>
          <form onSubmit={submit}>
            <p>{about.due.length === 1 ? about.due[0]!.payer : many(about.due.length, "membership")}</p>
            {about.there ? <DateField label="Billed there through" value={through} onChange={setThrough} known hint={through ? `Harbor bills from ${date(addDays(through, 1))}.` : undefined} error={failure(say.error, "through")} /> : <p>The next run bills these days. Be sure that nobody else has.</p>}
            <Area label="How do you know" required maxLength={500} value={why} onChange={(e) => setWhy(e.target.value)} hint="Such as the name of the report you looked at." error={failure(say.error, "reason")} />
            {other(say.error, "through", "reason") !== undefined && <Failed error={say.error} />}
            <div className="actions"><Button onClick={() => setAbout(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending}>Save</Button></div>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

function Billed({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "billed", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/billed", { params: { path: { id: m.id, turn: t.id } } })) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={2} />;
  return (
    <Section title="What Harbor billed" aside={q.data.length > 0 && <a href={`/v1/moves/${m.id}/turns/${t.id}/billed.csv`} download>Download</a>}>
      {!q.data.length ? <p className="quiet">Nothing. Your current system can bill as before.</p> : (
        <>
          <p><Problem>Set these paid through dates in your current system before you turn its billing on.</Problem></p>
          <List label="What Harbor billed" first="Payer" rows={q.data} id={(b) => `${b.old_id}${b.payer}${b.plan}${b.from}`} name={(b) => b.payer} sub={(b) => b.plan} columns={[
            { name: "Paid through", phone: true, cell: (b) => date(b.to) }, { name: "Amount", right: true, cell: (b) => money(b.amount_minor, b.currency) }, { name: "Payment", right: true, cell: (b) => b.state },
          ]} />
        </>
      )}
    </Section>
  );
}

type Change = Schemas["ChangeBack"];
/** No export has a file for these, so a person says that they are done. */
const byHand = (c: Change) => c.file.startsWith("class_") || c.file === "membership_changes";

function Changes({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "changes", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/changes", { params: { path: { id: m.id, turn: t.id } } })) });
  const [numbering, setNumbering] = useState<Change>();
  const settle = useDo(({ c, state, source_key }: { c: Change; state: string; source_key?: string }, key) => ask(api.PUT("/v1/moves/{id}/changes/{change}", { params: { path: { id: m.id, change: c.id } }, headers: { ...key, ...match(c.version) }, body: { state, source_key } })), () => setNumbering(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  const words: Record<string, string> = { open: "To type in", entered: "It is there now", harbor: "Only in Harbor", theirs: "Theirs is kept" };
  const kinds: Record<string, string> = { added: "New", changed: "Changed", removed: "Taken out" };
  const open = q.data.filter((c) => c.state === "open").length;
  return (
    <Section title="Changed in Harbor" aside={q.data.length > 0 && <><a href={`/v1/moves/${m.id}/turns/${t.id}/changes.csv`} download>Download the list</a><a href={`/v1/moves/${m.id}/turns/${t.id}/changes.zip`} download>As files</a></>}>
      {!q.data.length ? <p className="quiet">Nothing was changed in Harbor while it ran this.</p> : (
        <>
          <p>{open ? `${many(open, "change is", "changes are")} not in your current system yet. Type each in there. Harbor ticks it when the next export has it, and no export writes over it before.` : "Every change is dealt with."}</p>
          <List label="Changed in Harbor" first="Who or what" rows={q.data} id={(c) => c.id} name={(c) => c.person ?? c.file.replaceAll("_", " ")} sub={(c) => `${kinds[c.kind] ?? c.kind}, ${c.file.replaceAll("_", " ")}${c.source_key ? ` ${c.source_key}` : ""}`} columns={[
            { name: "What to type in", cell: (c) => (c.kind === "removed" ? "Take it out there" : c.lines.map((l) => <span className="line" key={l.field}>{l.field}: <strong>{l.now || "nothing"}</strong>{c.kind === "changed" && `, was ${l.was || "nothing"}`}</span>)) },
            { name: "Status", phone: true, right: true, cell: (c) => <Menu look="link" label={`${words[c.state]}, ${c.person ?? c.file}`} words={words[c.state] ?? c.state} items={[
              { name: "To type in", on: c.state === "open", do: () => settle.mutate({ c, state: "open" }) },
              ...(c.kind === "added" && c.file !== "membership_changes" ? [{ name: "Write its number there", do: () => setNumbering(c) }] : []),
              ...(byHand(c) ? [{ name: "It is there now", on: c.state === "entered", do: () => settle.mutate({ c, state: "entered" }) }] : []),
              { name: "Only in Harbor", on: c.state === "harbor", do: () => settle.mutate({ c, state: "harbor" }) },
              { name: "Keep theirs", on: c.state === "theirs", do: () => settle.mutate({ c, state: "theirs" }) },
            ]} /> },
          ]} />
        </>
      )}
      {settle.error && !numbering && <Failed error={settle.error} />}
      {numbering && (
        <Dialog title="Its number in your current system" onClose={() => setNumbering(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); settle.mutate({ c: numbering, state: "open", source_key: String(new FormData(e.currentTarget).get("number")).trim() }); }}>
            <Field label="Number" name="number" required defaultValue={numbering.source_key ?? ""} hint={`${numbering.person ?? "This"} was added in Harbor. With the number, the next export is recognised and nobody is there twice.`} error={failure(settle.error, "source_key")} />
            {other(settle.error, "source_key") !== undefined && <Failed error={settle.error} />}
            <div className="actions"><Button onClick={() => setNumbering(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={settle.isPending}>Save</Button></div>
          </form>
        </Dialog>
      )}
      {q.data.length > 1 && <p className="quiet">{count(q.data.length)} changes in all.</p>}
    </Section>
  );
}

/** What only Harbor had when a club was given back. It is not part of the memberships any more, so somebody makes it once more. */
export function Again({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "changes", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/changes", { params: { path: { id: m.id, turn: t.id } } })) });
  const done = useDo((c: Change, key) => ask(api.PUT("/v1/moves/{id}/changes/{change}", { params: { path: { id: m.id, change: c.id } }, headers: { ...key, ...match(c.version) }, body: { state: "entered" } })));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  const rows = (q.data ?? []).filter((c) => c.file === "membership_changes" && c.state === "harbor" && (c.after as { again?: boolean }).again);
  if (!rows.length) return null;
  return (
    <Section title="To make again">
      <p>Harbor had these when it ran this club before, and your old system has no place for them. Make each again on its membership, before the first bills go out.</p>
      <List label="To make again" first="Member" rows={rows} id={(c) => c.id} name={(c) => c.person ?? "A member"} to={(c) => `/members/${c.person_id}`} columns={[
        { name: "What", cell: (c) => c.lines.filter((l) => l.field !== "person").map((l) => <span className="line" key={l.field}>{l.now}</span>) },
        { name: "Done", phone: true, right: true, cell: (c) => <TextButton onClick={() => done.mutate(c)}>I made it again<span className="hidden">, {c.person}</span></TextButton> },
      ]} />
      {done.error && <Failed error={done.error} />}
    </Section>
  );
}
