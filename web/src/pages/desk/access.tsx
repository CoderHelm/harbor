import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useDay } from "../../club";
import { ago, date, money } from "../../format";
import { useEverywhere } from "../../session";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, List, Loading, MoneyField, Page, Problem, Section, SidePanel, TextButton, Tick, toast, Views } from "../../ui";
import { sayTime } from "../schedule/plan";
import { ChooseClub } from "../choose-club";
import { useChange, useOneClub, usePoints } from "./common";

type Club = Schemas["Club"];
type Machine = Schemas["Machine"];
const days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const clockOf = (minutes: number) => `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
const minutesOf = (text: string) => { const [h = 0, m = 0] = text.split(":").map(Number); return h * 60 + m; };

export function Access() {
  const { "*": view = "" } = useParams();
  const { club } = useOneClub();
  return (
    <Page title="Access and doors" about="Who can come in, and the desks, doors and machines that check them in.">
      <Views label="Access" items={[{ to: "/access", name: "Rules", end: true }, { to: "/access/doors", name: "Desks and doors" }, { to: "/access/machines", name: "Machines" }]} />
      {view === "machines" ? <Machines club={club} /> : !club ? <ChooseClub>Each club has its own rules and doors.</ChooseClub> : view === "doors" ? <Doors club={club} /> : view ? <Empty title="There is nothing at this address" /> : <><Rules key={club.id} club={club} /><Plans /></>}
    </Page>
  );
}

function Rules({ club }: { club: Club }) {
  const [editing, setEditing] = useState(false);
  const rules = useQuery({ queryKey: ["access-rules", club.id], queryFn: () => ask(api.GET("/v1/access/rules", { params: { query: { club_id: club.id } } })) });
  const r = rules.data;
  return (
    <Section title={club.name} aside={r && <TextButton onClick={() => setEditing(true)}>Change</TextButton>}>
      {rules.error ? <Failed error={rules.error} again={() => rules.refetch()} /> : !r ? <Loading rows={4} /> : (
        <Facts rows={[
          ["Overdue bills", r.owes_limit_minor == null ? "The desk asks only when a bill stays unpaid" : r.owes_limit_minor === 0 ? "The desk asks once the days of grace are over" : `The desk asks when more than ${money(r.owes_limit_minor, club.currency)} is overdue`],
          ["Guests", r.guest_passes_month ? `${r.guest_passes_month} per member each month` : "None"],
          ["Code on a phone", `Changes every ${r.code_seconds} seconds`],
          ["Cards", r.card_lengths?.length ? `${r.card_lengths.join(" or ")} letters or digits` : "Any length"],
          ["Offline", limited(r) ? "24 hours, while your current system decides who can come in" : `Doors keep working for ${r.allow_list_hours} hours by the list they have`],
        ]} />
      )}
      {editing && r && <RulesDialog rule={r} club={club} onClose={() => setEditing(false)} />}
    </Section>
  );
}

/** The club chose longer, and that counts once Harbor decides who comes in. */
const limited = (r: Schemas["EntryRule"]) => r.decided_there && r.allow_list_hours > 24;

function RulesDialog({ rule, club, onClose }: { rule: Schemas["EntryRule"]; club: Club; onClose: () => void }) {
  const [stops, setStops] = useState(rule.owes_limit_minor != null);
  const [limit, setLimit] = useState<number | null>(rule.owes_limit_minor ?? 0);
  const save = useChange((body: Schemas["EntryRule"], key) => ask(api.PUT("/v1/access/rules", { headers: key, body })), { fresh: ["access-rules"], done: () => { toast("Rules saved."); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), whole = (n: string) => Number(String(form.get(n) ?? "").trim());
    save.go({ ...rule, owes_limit_minor: stops ? limit ?? 0 : null, guest_passes_month: whole("guest_passes_month"), code_seconds: whole("code_seconds"), allow_list_hours: whole("allow_list_hours"), card_lengths: String(form.get("card_lengths") ?? "").split(/[^\d]+/).filter(Boolean).map(Number) });
  };
  const fields = ["guest_passes_month", "code_seconds", "allow_list_hours", "card_lengths"];
  return (
    <Dialog title={`Rules at ${club.name}`} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Tick label="Ask about overdue bills at check-in" checked={stops} onChange={(e) => setStops(e.target.checked)} />
        {stops && <MoneyField label="Only when more than this is overdue" currency={club.currency} value={limit} onChange={setLimit} />}
        <Field label="Guests per member each month" name="guest_passes_month" inputMode="numeric" defaultValue={rule.guest_passes_month} error={save.wrong("guest_passes_month")} />
        <div className="two"><Field label="Seconds before the code changes" name="code_seconds" inputMode="numeric" defaultValue={rule.code_seconds} error={save.wrong("code_seconds")} hint="10 to 300" /><Field label="Hours doors keep working offline" name="allow_list_hours" inputMode="numeric" defaultValue={rule.allow_list_hours} error={save.wrong("allow_list_hours")} hint="1 to 168" /></div>
        <p className="quiet">An offline door goes by the list it has. Somebody who signed out or left can still come in until that list ends.{rule.decided_there && " While your current system decides who can come in, that is 24 hours at most."}</p>
        <Field label="Letters and digits on a card" name="card_lengths" inputMode="numeric" defaultValue={rule.card_lengths?.join(", ")} error={save.wrong("card_lengths")} hint="Such as 8, or 8, 10 for two kinds. Harbor then knows a card that was not read completely." />
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save rules</Button></footer>
      </form>
    </Dialog>
  );
}

function stretchWords(s: Schemas["Stretch"]) {
  const run = s.days.length === 7 ? "Every day" : s.days.join() === "1,2,3,4,5" ? "Monday to Friday" : s.days.join() === "6,7" ? "Weekends" : s.days.map((d) => days[d - 1]).join(", ");
  return `${run}${s.opens === 0 && s.closes === 1440 ? "" : `, ${sayTime(clockOf(s.opens % 1440))} to ${s.closes === 1440 ? "midnight" : sayTime(clockOf(s.closes))}`}`;
}

function Plans() {
  const plans = useQuery({ queryKey: ["access-plans"], queryFn: () => ask(api.GET("/v1/access/plans")) });
  const [open, setOpen] = useState<Schemas["PlanAccess"]>();
  const everywhere = useEverywhere("access.manage");
  return (
    <Section title="When each plan can check in">
      {plans.error ? <Failed error={plans.error} again={() => plans.refetch()} /> : !plans.data ? <Loading rows={4} /> : !plans.data.length ? <p className="quiet">There are no plans yet.</p> : (
        <ul className="lines">
          {plans.data.map((p) => (
            <li key={p.plan_id}>
              <span><strong>{p.plan}</strong>{p.stretches.length ? p.stretches.map((s, n) => <small key={n}>{s.every_club ? "All clubs" : "Home club"}. {stretchWords(s)}</small>) : <small>Home club. Every day</small>}</span>
              {everywhere && <Button small onClick={() => setOpen(p)}>Change</Button>}
            </li>
          ))}
        </ul>
      )}
      {open && <PlanDialog plan={open} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

function PlanDialog({ plan, onClose }: { plan: Schemas["PlanAccess"]; onClose: () => void }) {
  const fresh = { every_club: false, days: [1, 2, 3, 4, 5, 6, 7], opens: 0, closes: 1440 };
  const [all, setAll] = useState(plan.stretches.length ? plan.stretches : [fresh]);
  const set = (n: number, part: Partial<Schemas["Stretch"]>) => setAll(all.map((s, i) => (i === n ? { ...s, ...part } : s)));
  const save = useChange((stretches: Schemas["Stretch"][], key) => ask(api.PUT("/v1/access/plans/{id}", { params: { path: { id: plan.plan_id } }, headers: key, body: { stretches } })), { fresh: ["access-plans"], done: () => { toast("Saved. It applies from the next scan."); onClose(); } });
  return (
    <Dialog title={`When ${plan.plan} can check in`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); save.go(all); }} noValidate>
        {all.map((s, n) => (
          <fieldset key={n} className="stretch"><legend className={all.length > 1 ? undefined : "hidden"}>Time {n + 1}</legend>
            <div className="ways">{days.map((d, i) => <label key={d}><input type="checkbox" checked={s.days.includes(i + 1)} onChange={(e) => set(n, { days: e.target.checked ? [...s.days, i + 1].sort() : s.days.filter((x) => x !== i + 1) })} />{d}</label>)}</div>
            <div className="two">
              <Field label="From" type="time" value={clockOf(s.opens)} onChange={(e) => set(n, { opens: minutesOf(e.target.value) })} />
              <Field label="Until" type="time" hint="Use midnight for the end of the day" value={clockOf(s.closes % 1440)} onChange={(e) => set(n, { closes: minutesOf(e.target.value) || 1440 })} />
            </div>
            <Tick label="At all clubs" checked={s.every_club} onChange={(e) => set(n, { every_club: e.target.checked })} />
            {all.length > 1 && <TextButton onClick={() => setAll(all.filter((_, i) => i !== n))}>Remove this time</TextButton>}
          </fieldset>
        ))}
        <TextButton onClick={() => setAll([...all, fresh])}>Add another time</TextButton>
        {save.error && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save times</Button></footer>
      </form>
    </Dialog>
  );
}

const isOver = (m: Machine) => m.list_until != null && new Date(m.list_until) <= new Date();
/** How old the list is that a machine goes by when it has no connection. */
const listOf = (m: Machine) => (!m.list_at ? "None yet" : isOver(m) ? <Problem>Ended. It opens for nobody</Problem> : ago(m.list_at));

function Doors({ club }: { club: Club }) {
  const points = usePoints(club.id);
  const machines = useMachines(club);
  const [adding, setAdding] = useState(false);
  const close = useChange((p: Schemas["Point"], key) => ask(api.POST("/v1/access/points/{id}/close", { params: { path: { id: p.id }, header: { "If-Match": `"${p.version}"` } }, headers: key })), { fresh: ["points"], done: (p) => toast(`${p.name} is closed.`) });
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/access/points", { headers: key, body: { club_id: club.id, name: String(form.get("name") ?? "").trim(), kind: String(form.get("kind")) } })), { fresh: ["points"], done: () => setAdding(false) });
  return (
    <Section title={club.name} aside={<TextButton onClick={() => setAdding(true)}>Add a desk or a door</TextButton>}>
      {close.error && <Failed error={close.error} />}
      {points.error ? <Failed error={points.error} again={() => points.refetch()} /> : !points.data ? <Loading rows={3} /> : !points.data.length ? <p className="quiet">No desks or doors yet.</p> : (
        <ul className="lines">{points.data.map((p) => <li key={p.id}><span><strong>{p.name}</strong><small>{p.kind === "desk" ? "Desk" : "Door"}</small>{machines.data?.filter((m) => m.point_id === p.id && m.state !== "off" && m.paired_at).map((m) => <small key={m.id}>{m.name}, offline list: {listOf(m)}</small>)}</span><Button small busy={close.busy} onClick={() => close.go(p)}>Close permanently</Button></li>)}</ul>
      )}
      {adding && (
        <Dialog title="Add a desk or a door" onClose={() => setAdding(false)}>
          <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Name" name="name" hint="Such as Pool door" error={add.wrong("name")} autoComplete="off" />
            <Choose label="Kind" name="kind"><option value="desk">Desk</option><option value="door">Door</option></Choose>
            {add.error && !add.wrong("name") && <Failed error={add.error} />}
            <footer><Button onClick={() => setAdding(false)}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

const states: Record<string, string> = { waiting: "Not paired yet", connected: "Connected", off: "Switched off" };
const stateOf = (m: Machine) => (m.state === "quiet" ? <Problem>No connection</Problem> : m.devices.some((d) => !d.working) ? <Problem>{m.devices.find((d) => !d.working)!.name} does not work</Problem> : states[m.state] ?? m.state);

const useMachines = (club?: Club) => useQuery({ queryKey: ["machines", club?.id], refetchInterval: 30_000, queryFn: () => ask(api.GET("/v1/access/machines", { params: { query: { club_id: club?.id } } })) });

function Machines({ club }: { club?: Club }) {
  const machines = useMachines(club);
  const [open, setOpen] = useState<string>();
  const [adding, setAdding] = useState(false);
  const [code, setCode] = useState<Schemas["PairCode"]>();
  const m = machines.data?.find((x) => x.id === open);
  return (
    <>
      <Section title="Machines" aside={club && <TextButton onClick={() => setAdding(true)}>Add a machine</TextButton>}>
        {machines.error ? <Failed error={machines.error} again={() => machines.refetch()} /> : !machines.data ? <Loading /> : !machines.data.length ? <Empty title="No machines yet">A desk with a keyboard scanner does not need one. Add one for a door, or for a desk that has to work offline.</Empty> : (
          <List headed label="Machines" rows={machines.data} id={(x) => x.id} name={(x) => x.name} sub={(x) => `${x.point}, ${x.club}`} open={(x) => setOpen(x.id)} current={open} columns={[
            { name: "Kind", cell: (x) => x.kind_name }, { name: "Last seen", cell: (x) => (x.last_seen_at ? ago(x.last_seen_at) : <span className="quiet">Never</span>) }, { name: "Status", phone: true, cell: stateOf },
          ]} />
        )}
      </Section>
      {m && <MachinePanel key={m.id} machine={m} onCode={setCode} onClose={() => setOpen(undefined)} />}
      {adding && club && <MachineDialog club={club} onClose={() => setAdding(false)} onMade={(c) => { setAdding(false); setCode(c); }} />}
      {code && (
        <Dialog title="Pair the machine" onClose={() => setCode(undefined)}>
          <p>{code.code ? "Run this on the machine. The code works once, for 15 minutes." : "The code was already shown once. Create a new one if you lost it."}</p>
          {code.code && <><p className="pair-code"><code>{code.code}</code></p><p><code className="command">harbor-desk pair {window.location.origin} {code.code}</code></p></>}
          <footer>{code.code && <Button onClick={() => navigator.clipboard.writeText(`harbor-desk pair ${window.location.origin} ${code.code}`).then(() => toast("Copied."))}>Copy</Button>}<Button kind="main" onClick={() => setCode(undefined)}>Done</Button></footer>
        </Dialog>
      )}
    </>
  );
}

function MachinePanel({ machine: m, onCode, onClose }: { machine: Machine; onCode: (c: Schemas["PairCode"]) => void; onClose: () => void }) {
  const day = useDay(m.club_id);
  const [off, setOff] = useState(false);
  const code = useChange((_: null, key) => ask(api.POST("/v1/access/machines/{id}/code", { params: { path: { id: m.id } }, headers: key })), { fresh: ["machines"], done: onCode });
  const end = useChange((reason: string, key) => ask(api.POST("/v1/access/machines/{id}/switch-off", { params: { path: { id: m.id } }, headers: key, body: { reason } })), { fresh: ["machines"], done: () => { setOff(false); toast(`${m.name} is switched off.`); } });
  return (
    <SidePanel title={m.name} about={`${m.point}, ${m.club}`} onClose={onClose} foot={m.state !== "off" && <><Button onClick={() => setOff(true)}>Switch off</Button><Button busy={code.busy} onClick={() => code.go(null)}>{m.paired_at ? "Pair a new computer" : "New code"}</Button></>}>
      <Facts rows={[["Status", stateOf(m)], ["Why", m.switched_off_why], ["Last seen", m.last_seen_at && ago(m.last_seen_at)], ["Offline list", m.paired_at && m.state !== "off" && listOf(m)], ["Paired", m.paired_at && date(day(m.paired_at))], ["Program", m.program_version && `${m.program_version}, ${m.platform}`]]} />
      {m.devices.length > 0 && <Section title="Scanners and doors"><ul className="lines">{m.devices.map((d) => <li key={d.name}><span><strong>{d.name}</strong>{d.detail && <small>{d.detail}</small>}</span>{d.working ? "Works" : <Problem>Does not work</Problem>}</li>)}</ul></Section>}
      {code.error && <Failed error={code.error} />}
      {off && (
        <Dialog title={`Switch off ${m.name}?`} onClose={() => setOff(false)}>
          <form onSubmit={(e) => { e.preventDefault(); end.go(String(new FormData(e.currentTarget).get("reason") ?? "").trim()); }} noValidate>
            <p>Its key stops working right away. To use it again, add it as a new machine.</p>
            <Field label="Why" name="reason" hint="Such as Lost" error={end.wrong("reason")} autoComplete="off" />
            {end.error && !end.wrong("reason") && <Failed error={end.error} />}
            <footer><Button onClick={() => setOff(false)}>Cancel</Button><Button type="submit" kind="main" busy={end.busy}>Switch off</Button></footer>
          </form>
        </Dialog>
      )}
    </SidePanel>
  );
}

function MachineDialog({ club, onClose, onMade }: { club: Club; onClose: () => void; onMade: (c: Schemas["PairCode"]) => void }) {
  const points = usePoints(club.id).data ?? [];
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/access/machines", { headers: key, body: { name: String(form.get("name") ?? "").trim(), point_id: String(form.get("point_id")), kind: String(form.get("kind")) } })), { fresh: ["machines"], done: onMade });
  return (
    <Dialog title="Add a machine" onClose={onClose}>
      {!points.length ? <p>Add a desk or a door first.</p> : (
        <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
          <Field label="Name" name="name" hint="Such as Pool door controller" error={add.wrong("name")} autoComplete="off" />
          <div className="two"><Choose label="Connected to" name="point_id">{points.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</Choose><Choose label="Kind" name="kind"><option value="door">Door controller</option><option value="gate">Gate or turnstile</option><option value="desk">Desk computer</option></Choose></div>
          {add.error && !add.wrong("name") && <Failed error={add.error} />}
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add machine</Button></footer>
        </form>
      )}
    </Dialog>
  );
}
