import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { ago, date, hour, local, many, weekdayDate } from "../../format";
import { useSearch } from "../../kept";
import { Button, Dialog, Effect, Failed, Field, LinkButton, List, Loading, Now, PersonField, Problem, Section, type Someone, TextButton, Tick } from "../../ui";
import { price } from "../memberships/data";
import { WhoPays } from "./apart";
import { SavedTick } from "./saved-tick";
import { match, type Move, turnWords, underWay, useDo, viewOf } from "./use";
import { StillToSettle, UnderWay } from "./under-way";
import { Why } from "./why";

type Line = Schemas["SheetLine"];
type Gate = Schemas["Gate"];

/** The readiness checks, the run sheet, the rehearsal and the switch. */
export function Switch({ move: m, lost }: { move: Move; lost?: boolean }) {
  const [asking, setAsking] = useState<"switch" | "rehearse">();
  const start = useDo((rehearsal: boolean, key) => sure(() => api.POST("/v1/moves/{id}/turns", { params: { path: { id: m.id } }, headers: key, body: { what: "club", rehearsal, activities: [], who: { people: [], plans: [], leave_out: [] } } })), () => setAsking(undefined));
  const freeze = useDo((frozen: boolean, key) => ask(api.PUT("/v1/moves/{id}/freeze", { params: { path: { id: m.id } }, headers: key, body: { frozen } })));
  const live = m.turns.find((t) => t.what === "club" && ["switching", "switched", "returning"].includes(t.state));
  const shut = m.gates.filter((g) => !g.passed && !g.passed_over);
  // What nobody can pass over, such as not knowing who shares a bill.
  const first = m.steps.find((s) => s.key === "switch")?.in_the_way.filter((w) => w.step !== "switch") ?? [];
  const worth = m.steps.find((s) => s.key === "switch")?.warnings ?? [];
  const failed = m.turns[0]?.state === "stopped" ? m.turns[0] : undefined;
  return (
    <>
      {live && live.state !== "switched" ? <UnderWay move={m} turn={live} label="Where it stands" title={underWay(live.state, lost)!} lost={lost} /> : live ? (
        <Now
          label="Where it stands" problem={!live.rehearsal && !live.confirmed_at}
          title={live.rehearsal ? "The rehearsal is on" : live.confirmed_at ? "Harbor runs this club" : "Switched to Harbor. Billing is not active yet."}
          action={<LinkButton kind="main" to={`/move/club/${m.id}/switch/${live.id}`}>{live.rehearsal ? "Continue" : live.confirmed_at ? "Open it" : "Payers to stop in the old system"}</LinkButton>}
        >
          <p role="status">{live.rehearsal ? "Do the desk checks on the sheet, then go back. Your current system goes on billing." : live.confirmed_at ? `Since ${ago(live.switched_at!)}.` : "Somebody has to confirm that your current system stopped billing the people who pay here."}</p>
        </Now>
      ) : m.state === "preparing" && (
        <Now label="Where it stands" title={shut.length || first.length ? "Before you can switch" : "Ready to switch"} action={<><Button onClick={() => setAsking("rehearse")}>Rehearse</Button><Button kind={shut.length || first.length ? "main" : "blue"} disabled={shut.length > 0 || first.length > 0} onClick={() => setAsking("switch")}>Switch</Button></>}>
          <p>Your current system runs this club. You can switch in one step and go back later.</p>
          {shut.length > 0 && <p><Problem>{many(shut.length, "readiness check")} still open: {shut.map((g) => g.title).join(", ")}.</Problem></p>}
          {first.map((w) => <p key={w.message}><Problem>{local(w.message)}</Problem> {w.step !== "who_pays" && <Link className="link" to={w.import_id ? `/move/${w.import_id}${w.step === "balances" ? "#balances" : ""}` : viewOf(m.id, w.step)}>{!w.import_id ? "Go to the files" : w.step === "balances" ? "Go to the balances" : "Open the last import"}</Link>}</p>)}
          {worth.map((w) => <p key={w}>{w} That does not stop the switch. <Link className="link" to={viewOf(m.id, "prices")}>Look at the prices</Link></p>)}
          {failed && <p><Problem>The last try was stopped, and changed nothing. {local(failed.failure ?? "")}</Problem></p>}
          <StillToSettle move={m} />
        </Now>
      )}
      {m.state === "preparing" && <WhoPays move={m} />}
      <Gates move={m} />
      {m.state === "preparing" && (
        <Section title="The last import" aside={<TextButton disabled={freeze.isPending} onClick={() => freeze.mutate(!m.frozen_at)}>{m.frozen_at ? "Let regular updates run again" : "Stop the regular updates"}</TextButton>}>
          <p>{m.last_import_id ? <>The last import is in. <Link className="link" to={`/move/${m.last_import_id}`}>Open it</Link></> : m.frozen_at ? `Regular updates stopped ${ago(m.frozen_at)}. Send the last export under Your data, and say that it is the last one when you load it.` : "Regular updates still change this club. Stop them on the day, right before the last export."}</p>
          {freeze.error && <Failed error={freeze.error} />}
        </Section>
      )}
      <Staff move={m} />
      <Sheet move={m} />
      {m.state === "preparing" && <Some move={m} />}
      {m.turns.length > 0 && (
        <Section title="History">
          <List headed label="History" first="What" rows={m.turns} id={(t) => t.id} name={(t) => (t.rehearsal ? "Rehearsal" : t.what === "club" ? "The whole club" : t.name)} to={(t) => `/move/club/${m.id}/switch/${t.id}`} columns={[
            { name: "Started", cell: (t) => <>{ago(t.started_at)}<small>{t.started_by}</small></> },
            { name: "Still to enter", cell: (t) => t.open_changes > 0 && many(t.open_changes, "change") },
            { name: "Status", phone: true, right: true, cell: (t) => turnWords[t.state] },
          ]} />
        </Section>
      )}
      {asking && (
        <Dialog title={asking === "switch" ? `Switch ${m.name}` : "Rehearse the switch"} onClose={() => setAsking(undefined)}>
          {asking === "switch" ? (
            <Effect>
              <p>Harbor runs this club from now on: members, memberships, classes and bookings. Staff change them here.</p>
              <p>Nobody is charged until you confirm that your current system has stopped billing.</p>
              <p>What still arrives from your current system is listed and not applied.</p>
              {worth.map((w) => <p key={w}><Problem>{w}</Problem></p>)}
            </Effect>
          ) : (
            <Effect><p>Harbor does everything it will do on the day, and then you go back. No member is told and Harbor can charge nobody. Leave billing on in your current system.</p></Effect>
          )}
          {start.error && <Failed error={start.error} />}
          <div className="actions"><Button onClick={() => setAsking(undefined)}>Cancel</Button><Button kind="main" busy={start.isPending} onClick={() => start.mutate(asking === "rehearse")}>{asking === "switch" ? "Switch now" : "Start the rehearsal"}</Button></div>
        </Dialog>
      )}
    </>
  );
}

function Gates({ move: m }: { move: Move }) {
  const [over, setOver] = useState<Gate>();
  const pass = useDo((reason: string, key) => sure(() => api.PUT("/v1/moves/{id}/gates/{gate}/pass", { params: { path: { id: m.id, gate: over!.key } }, headers: key, body: { reason } })), () => setOver(undefined));
  const keep = useDo((gate: string) => ask(api.DELETE("/v1/moves/{id}/gates/{gate}/pass", { params: { path: { id: m.id, gate } } })));
  const open = m.state === "preparing";
  return (
    <Section title="Readiness checks">
      <List
        label="Readiness checks" first="Check" rows={m.gates} id={(g) => g.key} name={(g) => g.title} sub={(g) => local(g.evidence)}
        columns={[
          { name: "Status", phone: true, cell: (g) => (g.passed ? "Passed" : g.passed_over ? <>Skipped<small>{g.passed_over.replace(/\.$/, "")}, {g.passed_over_by}</small></> : "Open") },
          { name: "Skip", quiet: true, right: true, cell: (g) => open && !g.passed && (g.passed_over ? <TextButton onClick={() => keep.mutate(g.key)}>Restore<span className="hidden"> {g.title}</span></TextButton> : <TextButton onClick={() => setOver(g)}>Skip<span className="hidden"> {g.title}</span></TextButton>) },
        ]}
      />
      {keep.error && <Failed error={keep.error} />}
      {over && (
        <Why title={`Skip: ${over.title}`} does="Skip check" hint="In a sentence. It stays in the activity log with your name." busy={pass.isPending} error={pass.error} onClose={() => setOver(undefined)} onSay={(r) => pass.mutate(r)}>
          <p>{local(over.evidence)}</p>
          {["payments", "billing"].includes(over.key) && <p><Problem>This one is about money. Members may be billed wrongly, or not at all.</Problem></p>}
        </Why>
      )}
    </Section>
  );
}

function Staff({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "staff"], queryFn: () => ask(api.GET("/v1/moves/{id}/staff", { params: { path: { id: m.id } } })) });
  const [adding, setAdding] = useState(false);
  type Choice = Schemas["DeskStaffChoice"];
  const save = useDo((all: Choice[], key) => ask(api.PUT("/v1/moves/{id}/staff", { params: { path: { id: m.id } }, headers: key, body: all })), () => setAdding(false));
  const all: Choice[] = q.data?.map((s) => ({ name: s.name, email: s.email, trained: s.trained })) ?? [];
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    save.mutate([...all, { name: String(f.get("name")).trim(), email: String(f.get("email")).trim(), trained: false }]);
  };
  return (
    <Section title="Desk staff" aside={<TextButton onClick={() => setAdding(true)}>Add a person</TextButton>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : !q.data.length ? <p className="quiet">No desk staff added.</p> : (
        <List headed label="Desk staff" rows={q.data} id={(s) => s.id} name={(s) => s.name} sub={(s) => s.email} columns={[
          { name: "Trained", cell: (s) => <SavedTick label={<span className="hidden">{s.name} is trained</span>} checked={s.trained} busy={save.isPending} save={(trained, failed) => save.mutate(all.map((a) => (a.email === s.email ? { ...a, trained } : a)), { onError: failed })} /> },
          { name: "Signed in", phone: true, cell: (s) => (s.signed_in ? "Yes" : "Not yet") },
          { name: "Remove", quiet: true, right: true, cell: (s) => <TextButton onClick={() => save.mutate(all.filter((a) => a.email !== s.email))}>Remove<span className="hidden"> {s.name}</span></TextButton> },
        ]} />
      )}
      {save.error && !adding && <Failed error={save.error} />}
      {adding && (
        <Dialog title="Add desk staff" onClose={() => setAdding(false)}>
          <form onSubmit={submit}>
            <Field label="Name" name="name" required maxLength={120} /><Field label="Email" name="email" type="email" required hint="The one they sign in to Harbor with." />
            {save.error && <Failed error={save.error} />}
            <div className="actions"><Button onClick={() => setAdding(false)}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Add</Button></div>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

function Sheet({ move: m }: { move: Move }) {
  const [at, setAt] = useSearch();
  const rehearsal = at.get("sheet") === "rehearsal";
  const q = useQuery({ queryKey: ["move", m.id, "sheet", rehearsal], queryFn: () => ask(api.GET("/v1/moves/{id}/sheet", { params: { path: { id: m.id }, query: { rehearsal } } })) });
  const [open, setOpen] = useState<Line | "new">();
  const choice = (l: Line): Schemas["LineChoice"] => ({ title: l.title, detail: l.detail, day: l.day, starts_at: l.starts_at.slice(0, 5), minutes: l.minutes, owner: l.owner, done: Boolean(l.done_at), remove: false });
  const save = useDo(
    ({ line, body }: { line?: Line; body: Schemas["LineChoice"] }, key) => (line
      ? ask(api.PUT("/v1/moves/{id}/sheet/{line}", { params: { path: { id: m.id, line: line.id } }, headers: { ...key, ...match(line.version) }, body }))
      : ask(api.POST("/v1/moves/{id}/sheet", { params: { path: { id: m.id }, query: { rehearsal } }, headers: key, body }))),
    () => setOpen(undefined),
  );
  const line = open === "new" ? undefined : open;
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const text = (n: string) => String(f.get(n) ?? "").trim();
    save.mutate({ line, body: { title: text("title") || line!.title, detail: text("detail"), day: line?.day ?? q.data?.at(-1)?.day ?? m.switch_on, starts_at: text("starts_at"), minutes: Number(text("minutes")), owner: text("owner"), done: Boolean(line?.done_at), remove: f.has("remove") } });
  };
  return (
    <div className="sheet">
      <Section title={rehearsal ? "Run sheet for the rehearsal" : "Run sheet for the switch"} aside={<>
        <TextButton onClick={() => setAt(rehearsal ? {} : { sheet: "rehearsal" }, { replace: true, preventScrollReset: true })}>{rehearsal ? "The switch" : "The rehearsal"}</TextButton>
        <TextButton onClick={() => setOpen("new")}>Add a line</TextButton><TextButton onClick={() => window.print()}>Print</TextButton>
        <a href={`/v1/moves/${m.id}/sheet.csv?rehearsal=${rehearsal}`} download>Download</a>
      </>}>
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={10} /> : (
          <List headed label="Run sheet" first="What" rows={q.data} id={(l) => l.id} name={(l) => l.title} sub={(l) => l.detail} open={(l) => setOpen(l)} columns={[
            { name: "When", phone: true, cell: (l) => <span className="one-line">{hour(l.starts_at)}{(l.day !== m.switch_on || rehearsal) && <small>{date(l.day)}</small>}<small>{l.minutes} min</small></span> },
            { name: "Who", cell: (l) => l.owner || "Nobody" },
            { name: "Done", right: true, cell: (l) => (l.measured ? (l.done_at ? <>Yes<small>Confirmed by Harbor</small></> : <span className="quiet">Checked automatically</span>) : <SavedTick label={<span className="hidden">{l.title} is done</span>} checked={Boolean(l.done_at)} busy={save.isPending} save={(done, failed) => save.mutate({ line: l, body: { ...choice(l), done } }, { onError: failed })} />) },
          ]} />
        )}
        {save.error && !open && <Failed error={save.error} />}
        {open && (
          <Dialog title={line?.title ?? "Add a line"} onClose={() => setOpen(undefined)}>
            <form onSubmit={submit}>
              {line && <p>{line.detail}</p>}
              {line?.key ? <><input type="hidden" name="title" value={line.title} /><input type="hidden" name="detail" value={line.detail} /></> : <><Field label="What has to be done" name="title" required maxLength={200} defaultValue={line?.title} /><Field label="Details" name="detail" optional maxLength={500} defaultValue={line?.detail} /></>}
              <Field label="Who" name="owner" optional maxLength={120} defaultValue={line?.owner} hint="Enter one person." data-first />
              <div className="two"><Field label="Starts at" name="starts_at" type="time" required defaultValue={line?.starts_at.slice(0, 5) ?? "07:00"} hint={line && weekdayDate(line.day)} /><Field label="Minutes" name="minutes" type="number" min={1} max={600} required defaultValue={line?.minutes ?? 10} /></div>
              {line && !line.key && <Tick label="Remove this line" name="remove" />}
              {save.error && <Failed error={save.error} />}
              <div className="actions"><Button onClick={() => setOpen(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
            </form>
          </Dialog>
        )}
      </Section>
    </div>
  );
}

/** What tells plans of one name apart: what most people on each pay, or else its number in the old system. */
function apart(plan: Schemas["Plan"], all: Schemas["Plan"][]) {
  const same = all.filter((p) => p.name === plan.name);
  if (same.length < 2) return undefined;
  const pays = (p: Schemas["Plan"]) => (p.usual_minor != null && p.currency ? price(p.usual_minor, p.currency, p.billing_cadence) : undefined);
  const said = pays(plan), alone = said && same.every((p) => p.id === plan.id || pays(p) !== said);
  return [said, !alone && plan.old_id && `number ${plan.old_id}`].filter(Boolean).join(", ") || undefined;
}

/** Moving some members before their club. */
function Some({ move: m }: { move: Move }) {
  const [open, setOpen] = useState(false);
  const [people, setPeople] = useState<Someone[]>([]);
  const [plans, setPlans] = useState<string[]>([]);
  const [out, setOut] = useState<string[]>([]);
  const all = useQuery({ queryKey: ["plans", m.club_id], queryFn: () => ask(api.GET("/v1/plans", { params: { query: { club_id: m.club_id! } } })), enabled: open && !!m.club_id });
  const who = { people: people.map((p) => p.id), plans, leave_out: out };
  const some = people.length + plans.length > 0, sold = all.data?.filter((p) => p.live > 0) ?? [];
  const coming = useQuery({ queryKey: ["move", m.id, "coming", who], enabled: open && some, queryFn: () => ask(api.POST("/v1/moves/{id}/people", { params: { path: { id: m.id } }, body: who })) });
  const ready = some && Boolean(coming.data) && !coming.error;
  const close = () => { setOpen(false); setPeople([]); setPlans([]); setOut([]); };
  const move = useDo((_: void, key) => sure(() => api.POST("/v1/moves/{id}/turns", { params: { path: { id: m.id } }, headers: key, body: { what: "people", rehearsal: false, activities: [], who } })), close);
  return (
    <Section title="Early group" aside={<TextButton onClick={() => setOpen(true)}>Move a group first</TextButton>}>
      <p>You can move a few members before the rest of the club. Harbor runs them for real: staff change them here, and Harbor charges them once you confirmed that your current system stopped.</p>
      {open && (
        <Dialog title="Move a group first" onClose={close} wide>
          <PersonField label="Members" value={null} onChange={(p) => p && !people.some((o) => o.id === p.id) && setPeople([...people, p])} hint="Add as many as you want." />
          {people.length > 0 && <ul className="chosen">{people.map((p) => <li key={p.id}>{p.name}<TextButton onClick={() => setPeople(people.filter((o) => o.id !== p.id))}>Remove<span className="hidden"> {p.name}</span></TextButton></li>)}</ul>}
          <fieldset className="plans-asked"><legend>Or everyone who pays for a plan</legend>{sold.map((p) => <Tick key={p.id} label={<span>{p.name}<small>{apart(p, sold)}</small></span>} checked={plans.includes(p.id)} onChange={(e) => setPlans(e.target.checked ? [...plans, p.id] : plans.filter((o) => o !== p.id))} />)}</fieldset>
          {some && (coming.error ? <Failed error={coming.error} again={out.length ? () => setOut([]) : undefined} /> : !coming.data ? <Loading rows={3} /> : (
            <>
              <h3 className="along">Included members: {many(coming.data.length, "person", "people")}</h3>
              <List label="Included members" rows={coming.data} id={(c) => c.person_id} name={(c) => c.name} columns={[
                { name: "Why", phone: true, wraps: true, cell: (c) => c.why ?? "You chose them" },
                { name: "Remove", quiet: true, right: true, cell: (c) => c.why && !c.must && <TextButton onClick={() => setOut([...out, c.person_id])}>Remove<span className="hidden"> {c.name}</span></TextButton> },
              ]} />
            </>
          ))}
          {out.length > 0 && <p><TextButton onClick={() => setOut([])}>Add back the {many(out.length, "one")} you removed</TextButton></p>}
          {move.error && <Failed error={move.error} />}
          <div className="actions"><Button onClick={close}>Cancel</Button><Button kind={ready ? "blue" : "main"} disabled={!ready} busy={move.isPending} onClick={() => move.mutate()}>Move them</Button></div>
        </Dialog>
      )}
    </Section>
  );
}
