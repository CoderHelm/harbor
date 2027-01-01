import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type DragEvent, Fragment, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { useKept } from "../kept";
import { ago, count, date, local, many, money, size } from "../format";
import { DEMO, InventedFiles, NoRealPeople } from "./demo";
import { everywhere, takesAll, useSession } from "../session";
import { useNewMemberPrices } from "./content/new-members";
import { cadences, Part, part, said, since, upper } from "./differs";
import { Outcome } from "./left-out";
import { LostBalances } from "./lost-balances";
import { Match } from "./match";
import { Moves } from "./moving/list";
import { NeverBilled } from "./never-billed";
import { SharedBills } from "./shared-bills";
import { alike as sameDays, SaidPaid, useSaidPaid, Who } from "./billing/said-paid";
import { useMoves } from "./moving/use";
import { send } from "./send";
import { Button, Empty, Failed, LinkButton, List, Loading, More, Now, Page, Problem, Section, TextButton } from "../ui";
import { plainly } from "./plainly";
import "./move.css";

type Import = Schemas["Import"];
type Counts = Schemas["Counts"];
const title = (file: string) => (file.charAt(0).toUpperCase() + file.slice(1)).replaceAll("_", " ");
const sum = (counts: Counts[], of: keyof Omit<Counts, "file" | "waiting" | "needs_person" | "nobody_said">) => counts.reduce((n, c) => n + (c[of] ?? 0), 0);
const compared: Record<string, string> = { memberships: "Membership prices", balances: "Balances owed", membership_payers: "The next bill of everybody who pays" };
const words: Record<string, string> = { receiving: "Not finished", checking: "Checking", mapping: "Waiting for you", ready: "Ready to load", loading: "Loading", done: "Loaded", failed: "Stopped" };

export function MoveData() {
  const session = useSession().data;
  const [bring, take] = [everywhere(session, "imports.run"), takesAll(session)];
  const imports = useQuery({ enabled: bring, queryKey: ["imports"], queryFn: () => ask(api.GET("/v1/imports")), refetchInterval: (q) => (q.state.data?.some((i) => i.loads_itself || ["checking", "loading"].includes(i.state)) ? 2000 : false) });
  return (
    <Page title="Move data" about="Bring your data in from another system, or take all of it out.">
      <div className="both">
        {bring && <Bring />}
        {take && <TakeOut />}
      </div>
      {bring && <Moves />}
      {bring && <Section title="Earlier imports">
        {imports.error ? <Failed error={imports.error} again={() => imports.refetch()} /> : !imports.data ? <Loading rows={3} /> : !imports.data.length ? <p className="quiet">None yet.</p> : (
          <List
            headed label="Earlier imports" rows={imports.data} id={(i) => i.id} to={(i) => `/move/${i.id}`} name={(i) => i.name} sub={(i) => i.source && `From ${i.source}`}
            columns={[
              { name: "Rows", cell: (i) => { const counts = i.state === "done" ? i.counts : i.preview ?? []; return counts.length > 0 && <>{count(sum(counts, "rows"))}<small>{count(sum(counts, "refused"))} refused</small></>; } },
              { name: "Sent by", cell: (i) => <>{i.started_by}<small>{ago(i.created_at)}</small></> },
              { name: "Status", phone: true, right: true, cell: (i) => (i.state === "failed" ? <Problem>{words.failed}</Problem> : words[i.state] ?? i.state) },
            ]}
          />
        )}
      </Section>}
    </Page>
  );
}

function Bring() {
  const go = useNavigate();
  const picker = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  const [files, setFiles] = useState<File[]>([]);
  const [sent, setSent] = useState(0);
  const total = files.reduce((n, f) => n + f.size, 0);
  const sending = useMutation({ mutationFn: (chosen: File[]) => send(chosen, setSent), onSuccess: (id) => go(`/move/${id}`) });
  const choose = (list: Iterable<File> | null) => {
    const chosen = [...(list ?? [])].filter((f) => !f.name.startsWith("."));
    if (!chosen.length || sending.isPending) return;
    setFiles(chosen);
    setSent(0);
    sending.mutate(chosen);
  };
  const drop = (e: DragEvent) => { e.preventDefault(); setOver(false); choose(e.dataTransfer.files); };
  return (
    <Section title="Bring data in" aside={<a href="/v1/imports/template" download>Blank files</a>}>
      <div className={over ? "drop over" : "drop"} onDragOver={(e) => { e.preventDefault(); setOver(true); }} onDragLeave={() => setOver(false)} onDrop={drop}>
        {sending.isPending ? (
          <div role="status"><p><strong>Sending {many(files.length, "file")}</strong></p><progress value={sent} max={total || 1} aria-label="Sent" /><p className="quiet">{size(sent)} of {size(total)}</p></div>
        ) : DEMO ? <InventedFiles onChosen={choose} onOwn={() => picker.current?.click()} /> : (
          <>
            <h3>Drop your files here</h3>
            <p className="quiet">Excel, CSV, or one zip of them, as your old system exports them.</p>
            <Button kind="main" onClick={() => picker.current?.click()}>Choose files</Button>
          </>
        )}
        <input ref={picker} type="file" multiple accept=".csv,.tsv,.txt,.xlsx,.xlsm,.xls,.xlsb,.ods,.json,.zip" hidden data-testid="files" onChange={(e) => { choose(e.target.files); e.target.value = ""; }} />
      </div>
      {sending.error && <Failed error={sending.error} />}
      {DEMO && <NoRealPeople />}
      <p className="quiet">Nothing is saved until you have checked it.</p>
    </Section>
  );
}

function TakeOut() {
  const [id, setId] = useState<string>();
  const start = useKept((_: void, key) => sure(() => api.POST("/v1/exports", { headers: key })), (e) => setId(e.id));
  const get = useMutation({
    mutationFn: () => sure(() => api.GET("/v1/exports/{id}/link", { params: { path: { id: id! } } })),
    onSuccess: ({ url }) => window.location.assign(url),
  });
  const q = useQuery({ queryKey: ["export", id], enabled: Boolean(id), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id: id! } } })), refetchInterval: (x) => (x.state.data?.state === "writing" ? 1500 : false) });
  const writing = start.isPending || (id !== undefined && (!q.data || q.data.state === "writing") && !q.error);
  return (
    <Section title="Take data out">
      <p>One zip with everything in Harbor, in the same kind of files you bring in.</p>
      {(start.error || q.error || q.data?.state === "failed") && <Failed error={start.error ?? q.error ?? new Failure(q.data?.reason ?? "The copy could not be made. Try again.", 0)} />}
      {q.data?.url ? (
        <>
          <p>{many(q.data.rows ?? 0, "row")}, {size(q.data.size ?? 0)}. Deleted within about a day.</p>
          {get.error && <Failed error={get.error} />}
          <Button kind="main" busy={get.isPending} onClick={() => get.mutate()}>Download the zip</Button>
        </>
      ) : <Button busy={writing} onClick={() => start.mutate()}>{writing ? "Writing your files" : "Make a copy"}</Button>}
    </Section>
  );
}

const reached: Record<string, string> = { receiving: "Send", mapping: "Match", checking: "Check", ready: "Load", loading: "Load", failed: "Check" };

export function Import() {
  const { id = "" } = useParams();
  const client = useQueryClient();
  const [overwrite, setOverwrite] = useState(false);
  const [again, setAgain] = useState(false);
  const q = useQuery({ queryKey: ["import", id], queryFn: () => ask(api.GET("/v1/imports/{id}", { params: { path: { id } } })), refetchInterval: (x) => (x.state.data?.loads_itself || ["checking", "loading"].includes(x.state.data?.state ?? "") ? 1000 : false) });
  const [last, setLast] = useState(false);
  const [right, setRight] = useState(false);
  const moves = useMoves();
  const prices = useNewMemberPrices(undefined, id, q.data?.state === "done");
  const check = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/imports/{id}/check", { params: { path: { id } } })),
    onSuccess: (now) => client.setQueryData(["import", id], now),
  });
  const load = useMutation({
    mutationFn: (i: Import) => sure(() => api.POST("/v1/imports/{id}/load", { params: { path: { id } }, body: { overwrite, last_for: last ? ending?.id : undefined, currencies_right: right, files_sum: i.files_sum } })),
    onSuccess: (i) => { client.setQueryData(["import", id], i); for (const key of ["overview", "people", "plans", "clubs", "person", "audit", "imports", "moves", "move", "feeds"]) client.invalidateQueries({ queryKey: [key] }); },
  });
  if (q.error) return <Page title="Import"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Import"><Loading rows={8} /></Page>;
  const i = q.data;
  const ending = moves.data?.find((m) => m.state === "preparing" && m.frozen_at && m.source === i.source);
  const steps = i.mapped ? ["Send", "Match", "Check", "Load", "Prove"] : ["Send", "Check", "Load", "Prove"];
  const matching = i.state === "mapping" || (again && i.state === "ready");
  // What was loaded is there to be proved.
  const at = steps.indexOf(i.state === "done" ? "Prove" : matching ? "Match" : i.state === "failed" && i.rows_done > 0 ? "Load" : reached[i.state] ?? "Send");
  const counts = i.state === "done" || i.rows_done > 0 ? i.counts : i.preview ?? [];
  const refused = sum(counts, "refused"), fresh = sum(counts, "created"), changed = sum(counts, "updated"), same = sum(counts, "same"), kept = sum(counts, "kept"), asks = waits(i).length;
  const writes = fresh + changed + (overwrite ? kept : 0);
  return (
    <Page title={i.name} about={`${i.source ? `From ${i.source}. ` : ""}${i.started_by}, ${ago(i.created_at)}${i.allowed_by ? `. Loaded by ${i.allowed_by}` : ""}`}>
      <ol className="steps" aria-label="Progress">{steps.map((s, n) => <li key={s} className={n < at ? "done" : undefined} aria-current={n === Math.min(at, steps.length - 1) ? "step" : undefined}>{n + 1}. {s}{n < at && <span className="hidden">, done</span>}</li>)}</ol>
      {matching && <Match id={id} onSaved={(saved) => { setAgain(false); client.setQueryData(["import", id], saved); }} />}
      {i.state === "checking" && <Working text="Reading every row and every link between files." />}
      {i.loads_itself && <Working text="Harbor looks for anything odd, and loads this delivery by itself if there is nothing." />}
      {i.state === "loading" && <Working text={`${count(i.rows_done)} of ${count(i.rows_total)} rows. You can leave this page.`} value={i.rows_done} max={i.rows_total} />}
      {i.state === "receiving" && <Empty title="Upload incomplete" action={<LinkButton kind="main" to="/move">Send them again</LinkButton>} />}
      {i.state === "failed" && <Now problem title="The import stopped" action={i.rows_done > 0 ? <Button kind="blue" busy={load.isPending} onClick={() => load.mutate(i)}>Carry on</Button> : <><LinkButton to="/move">Send files again</LinkButton><Button busy={check.isPending} onClick={() => check.mutate()}>Check again</Button></>}><p role="alert">{i.failure}</p></Now>}
      {(load.error ?? check.error) && <Failed error={load.error ?? check.error} />}
      {i.state === "ready" && !i.loads_itself && !matching && (
        <Now
          title={fresh + changed === 0 ? (asks ? `${many(asks, "membership waits", "memberships wait")} for your answer` : "Nothing is new or changed") : refused ? `${many(fresh + changed, "row is", "rows are")} ready, ${count(refused)} ${refused === 1 ? "is" : "are"} refused` : `All ${count(fresh + changed + same + kept)} rows are good`}
          action={<>
            {i.mapped && <Button onClick={() => setAgain(true)}>Change the matching</Button>}
            {(writes > 0 || !asks || last) && <Button kind="blue" busy={load.isPending} disabled={i.other_currency.length > 0 && !right} onClick={() => load.mutate(i)}>{writes > 0 ? `Load ${many(writes, "row")}` : "Load and compare"}</Button>}
          </>}
        >
          <p>{[fresh && `${count(fresh)} new`, changed && `${count(changed)} changed`, same && `${count(same)} the same as before`, kept && `${count(kept)} changed in Harbor since`].filter(Boolean).join(", ")}.{asks > 0 && " What waits for your answer is below, and nothing of it is loaded before."}{refused > asks && (asks ? " Every refused row is listed with its reason." : " Refused rows are listed below with the reason. Fix them in your old system's export and send it again, or load the rest now.")}{writes === 0 && !asks && " Loading changes no record. Harbor compares everything again, and lists what did not come in."}</p>
          {[...new Set([...i.held_why, ...i.other_currency.map((o) => o.text)])].map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
          {i.other_currency.length > 0 && <label className="tick"><input type="checkbox" checked={right} onChange={(e) => setRight(e.target.checked)} />I have looked, and these currencies are right</label>}
          {!i.held_why.length && i.sent_by_program && i.needs_person.length > 0 && <p>A program sent these files, and they change what members pay at {i.needs_person.join(", ")}. Look at them before you load them.</p>}
          {ending && <label className="tick"><input type="checkbox" checked={last} onChange={(e) => setLast(e.target.checked)} />This is the last import for {ending.name} before the switch</label>}
          {kept > 0 && <label className="tick"><input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} />Replace the {many(kept, "record")} that staff changed in Harbor</label>}
        </Now>
      )}
      {i.charged_there.length > 0 && <p className="lead">Harbor charges nobody at {i.charged_there.length > 2 ? many(i.charged_there.length, "club") : i.charged_there.join(" and ")} yet. Your current system goes on charging there until somebody switches.</p>}
      {i.state === "done" && i.reconcile && <Proof import={i} refused={refused} />}
      {i.state === "done" && <LostBalances import={i} />}
      {["ready", "done"].includes(i.state) && !matching && <><Changes import={i} /><Waiting import={i} />{i.state === "done" && <SaidPaid importId={i.id} beside={changes(i).filter((d) => d.also_paid && !d.cannot).map((d) => d.membership_id)} />}<NeverBilled import={i} /><SharedBills import={i} /></>}
      {i.state === "done" && prices && prices.total > 0 && !prices.done && (
        <Section title="Prices for new members" aside={<Link className="link" to={prices.page}>Look at them</Link>}>
          <p>{count(prices.published)} of {count(prices.total)} published. Harbor took a price for each plan from what its members pay. Nobody can join at one until you publish it, and the members you brought in keep the price they pay.</p>
        </Section>
      )}
      {counts.length > 0 && !matching && <Section title={i.state === "done" ? "Results" : "Files"}><Files counts={counts} /></Section>}
      {(refused > 0 || i.warnings > 0) && i.state !== "checking" && !matching && <div id="rows"><Problems import={i} /></div>}
    </Page>
  );
}

/** What somebody else pays of a membership. */
const pays = (p: Schemas["PaidPart"]) =>
  `${p.name || p.number} pays ${p.amount_minor != null ? money(p.amount_minor, p.currency ?? "") : p.percent ? `${p.percent}%` : "the rest"}${p.starts_on ? ` from ${date(p.starts_on)}` : ""}${p.ends_on ? ` to ${date(p.ends_on)}` : ""}`;

/** What waits, once for each number: one change can be in the list of plans and in the memberships. */
const waits = (i: Import) => [...new Map((i.state === "done" ? i.counts : i.preview ?? []).flatMap((c) => c.waiting ?? []).map((d) => [d.number, d])).values()];

/** What the files change of memberships Harbor charges already. */
const changes = (i: Import) => waits(i).filter((d) => d.differs?.length);

/** Sends the answers, after which the files are checked again. */
function useAnswers(i: Import, done: () => void) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (choices: Schemas["ArrivalChoice"][]) => sure(() => api.POST("/v1/imports/{id}/arrivals", { params: { path: { id: i.id } }, body: { choices, files_sum: i.files_sum } })),
    onSuccess: (saved) => { done(); client.setQueryData(["import", i.id], saved); client.invalidateQueries({ queryKey: ["problems", i.id] }); },
  });
}

/** What the files change of memberships Harbor charges already. Harbor goes on as it is until a person says yes. */
function Changes({ import: i }: { import: Import }) {
  const [yes, setYes] = useState<Record<string, boolean>>({}), [most, setMost] = useState(100);
  const save = useAnswers(i, () => setYes({}));
  const all = waits(i).filter((d) => d.differs?.length), rows = all.filter((d) => !d.cannot), here = all.filter((d) => d.cannot);
  const [days, setDays] = useState<Schemas["DaysSaidPaid"]>();
  const asked = useSaidPaid({ importId: i.id, on: i.state === "done" && rows.some((d) => d.also_paid) }).data?.days ?? [];
  if (!rows.length) return <InHarbor rows={here} />;
  // Only a price in the same currency can be answered with one press. Everything else is looked at one by one.
  const alike = rows.filter((d) => !d.stays?.length && d.was && d.was.currency === d.currency && d.cadence !== "once" && d.was.cadence !== "once" && d.differs?.some((c) => ["price", "cadence"].includes(c.what)));
  const plain = alike.filter((d) => !d.billed_first_to && d.differs?.every((c) => c.what === "price"));
  const month = (minor: number, cadence: string) => (cadence === "yearly" ? Math.round(minor / 12) : minor);
  const more = (d: (typeof rows)[number]) => month(d.amount_minor, d.cadence) - month(d.was?.amount_minor ?? 0, d.was?.cadence ?? d.cadence);
  const signed = (minor: number, currency: string) => (minor === 0 ? "the same" : `${money(Math.abs(minor), currency)} ${minor > 0 ? "more" : "less"}`);
  const sums = new Map<string, number>();
  for (const d of plain) sums.set(d.currency, (sums.get(d.currency) ?? 0) + more(d));
  const choices = rows.filter((d) => yes[d.number] && !d.billed_first_to).map((d) => ({ number: d.number, other: d.other, same: false }));
  const both = (d: (typeof rows)[number]) => [...(d.differs ?? []), ...(d.also_paid ? [d.also_paid] : [])];
  const side = (d: (typeof rows)[number], now: boolean) => both(d).map((c) => <small key={c.what}>{Part(c)}: {said(now ? c.now : c.before)}</small>);
  const open = (d: (typeof rows)[number]) => (d.also_paid ? asked.find((a) => a.membership_id === d.membership_id) : undefined);
  // Once Harbor billed it, a file no longer changes who pays a part. That is said beside what a yes changes.
  const stays = (d: (typeof rows)[number], now: boolean) => d.stays?.map((c) => <small key={`stays ${c.what}`}>{Part(c)}: {said(now ? c.now : c.before)}{now && ". A yes doesn't change this. Change it in Harbor."}</small>);
  const again = (d: (typeof rows)[number]) => <>{d.price_from && <small>From {date(d.price_from)}. What Harbor billed before stays as it is.</small>}{d.corrects_to && <small>Harbor billed up to {date(d.corrects_to)}. The days that are no longer frozen are worked out on the next bill.</small>}</>;
  const each = (d: (typeof rows)[number]) => d.pays?.map((p) => <small key={p.number + p.name}>{p.name || p.number} pays {money(p.now_minor, d.currency)}{d.was && (p.before_minor !== p.now_minor || d.was.currency !== d.currency) ? `, was ${money(p.before_minor, d.was.currency)}` : ", as now"}</small>);
  return (
    <>
    <Section title="Changes to what Harbor charges">
      <p>Harbor charges these members already. They stay as they are in Harbor until you say yes.{i.state === "done" && " Your answers count when you send the files again."}</p>
      {rows.some((d) => d.also_paid) && <p>For some of them the files also say that later days are paid. That is a question of its own. A yes to the change does not say that they paid, and Harbor bills none of those days until somebody has said who is right.{i.state !== "done" && " You can say so here once the files are loaded."}</p>}
      {plain.length > 1 && (
        <p>
          {plain.length === rows.length ? `All ${count(plain.length)}` : `${count(plain.length)} of them`} change only the price. Together that is {[...sums].map(([currency, minor]) => signed(minor, currency)).join(" and ")} a month.{plain.some((d) => d.price_from) && " Each row says from which day."} <TextButton onClick={() => setYes((s) => ({ ...s, ...Object.fromEntries(plain.map((d) => [d.number, true])) }))}>Change these {count(plain.length)}</TextButton>
        </p>
      )}
      <List
        label="Changes to what Harbor charges" first="Member" rows={rows.slice(0, most)} id={(d) => d.number} name={(d) => d.person || d.payer || d.number} sub={(d) => <>{d.plan} <span className="code">{d.number}</span>{d.changed?.length ? <Problem>Changed since the last answer: {d.changed.map(since).join(", ")}</Problem> : null}</>}
        short={(d) => <>{both(d).map((c) => <span key={c.what}>{Part(c)}: {said(c.before)}, now {said(c.now)}<br /></span>)}{each(d)}{stays(d, true)}{again(d)}</>}
        columns={[
          { name: "In Harbor", cell: (d) => <>{side(d, false)}{stays(d, false)}</> },
          { name: "In the files", cell: (d) => <>{side(d, true)}{stays(d, true)}{again(d)}</> },
          { name: "A month", right: true, cell: (d) => <>{alike.includes(d) ? signed(more(d), d.currency) : d.corrects_to ? <small>Worked out on the next bill</small> : ""}{each(d)}</> },
          { name: "Your answer", phone: true, right: true, cell: (d) => {
            const paid = open(d);
            if (d.billed_first_to) return <>After {date(d.billed_first_to)}<small>Harbor bills the days up to then at the price it has now. Send the files again once they are billed.</small></>;
            return <>
              <select className="change-it" aria-label={`Change of ${d.number} of ${d.person}`} value={yes[d.number] ? "yes" : ""} onChange={(e) => setYes({ ...yes, [d.number]: e.target.value === "yes" })}>
                <option value="">Leave it</option>
                <option value="yes">Change it</option>
              </select>
              {paid && <><br /><TextButton onClick={() => setDays(paid)}>Paid up to {date(paid.paid_to)}?</TextButton></>}
            </>;
          } },
        ]}
      />
      {rows.length > most && <More busy={false} load={() => setMost(most + 100)} />}
      {save.error && <Failed error={save.error} />}
      <div className="after-list"><Button disabled={!choices.length} busy={save.isPending} onClick={() => save.mutate(choices)}>Save {choices.length ? many(choices.length, "answer") : "answers"}</Button></div>
      {days && <Who key={days.id} days={days} like={sameDays(asked, days)} onClose={() => setDays(undefined)} />}
    </Section>
    <InHarbor rows={here} />
    </>
  );
}

/** What no file changes any more, by what it is, so that a wrong file stays one line. */
function InHarbor({ rows }: { rows: Schemas["Arrival"][] }) {
  const [most, setMost] = useState<Record<string, number>>({});
  if (!rows.length) return null;
  const billed = ["cadence", "plan", "payer", "club", "starts_on"];
  const kinds = new Map<string, typeof rows>();
  for (const d of rows) {
    const what = [...(d.was && d.was.currency !== d.currency ? ["currency"] : []), ...(d.differs ?? []).filter((c) => billed.includes(c.what)).map(part)].join(", ");
    kinds.set(what, [...(kinds.get(what) ?? []), d]);
  }
  const side = (d: (typeof rows)[number], now: boolean) => d.differs?.map((c) => <small key={c.what}>{Part(c)}: {said(now ? c.now : c.before)}</small>);
  return (
    <Section title="Changes to make in Harbor">
      <p>The files have something else here, and an import can't change it any more. Harbor goes on as it is. If the files are right, open the member and make the change in Harbor.</p>
      {[...kinds].map(([what, these]) => (
        <details key={what} open={kinds.size === 1 && these.length <= 20}>
          <summary>{upper(what)}, {many(these.length, "membership")}</summary>
          <List
            label={upper(what)} first="Member" rows={these.slice(0, most[what] ?? 100)} id={(d) => d.number} name={(d) => d.member_id ? <Link className="link to-change" to={`/members/${d.member_id}`}>{d.person || d.payer || d.number}</Link> : d.person || d.payer || d.number} sub={(d) => <>{d.plan} <span className="code">{d.number}</span></>}
            short={(d) => <>{d.differs?.map((c) => <span key={c.what}>{Part(c)}: {said(c.before)}, in the files {said(c.now)}<br /></span>)}{said(d.cannot ?? "")}</>}
            columns={[
              { name: "In Harbor", cell: (d) => side(d, false) },
              { name: "In the files", cell: (d) => side(d, true) },
              { name: "What to do", cell: (d) => said(d.cannot ?? "") },
            ]}
          />
          {these.length > (most[what] ?? 100) && <More busy={false} load={() => setMost({ ...most, [what]: (most[what] ?? 100) + 100 })} />}
        </details>
      ))}
    </Section>
  );
}

/** New memberships at a club that Harbor charges. Nobody is charged because of a file alone, so a person says yes to them. */
function Waiting({ import: i }: { import: Import }) {
  const [said, setSaid] = useState<Record<string, string>>({}), [most, setMost] = useState(100);
  const save = useAnswers(i, () => setSaid({}));
  const rows = waits(i).filter((d) => !d.differs?.length);
  if (!rows.length) return null;
  // Only what is plain can be answered with one press: nobody has the same plan already, and the files say how far it is billed.
  const plain = rows.filter((d) => !d.other && d.billed_through), sums = new Map<string, { minor: number; currency: string; cadence: string }>();
  for (const d of plain) {
    const at = d.currency + d.cadence, sum = sums.get(at) ?? { minor: 0, currency: d.currency, cadence: d.cadence };
    sums.set(at, { ...sum, minor: sum.minor + d.amount_minor });
  }
  const choices = rows.filter((d) => said[d.number]).map((d) => ({ number: d.number, other: d.other, same: said[d.number] === "same" }));
  return (
    <Section title="New memberships Harbor would charge for">
      <p>Harbor charges this club, so these stay out until you say yes.{i.state === "done" && " Your answers count when you send the files again."}</p>
      {plain.length > 1 && (
        <p>
          {count(plain.length)} of them {plain.length === rows.length ? "" : "have a last billed day and nobody on the same plan already. They "}come to {[...sums.values()].map((s) => `${money(s.minor, s.currency)} ${cadences[s.cadence]}`).join(" and ")}. <TextButton onClick={() => setSaid((s) => ({ ...s, ...Object.fromEntries(plain.map((d) => [d.number, "charge"])) }))}>Charge for these {count(plain.length)}</TextButton>
        </p>
      )}
      <List
        label="New memberships Harbor would charge for" first="Member" rows={rows.slice(0, most)} id={(d) => d.number} name={(d) => d.person} sub={(d) => <>{d.plan}{d.payer !== d.person && <>, paid by {d.payer}</>}{d.changed?.length ? <Problem>Changed since the last answer: {d.changed.map(since).join(", ")}</Problem> : null}</>}
        short={(d) => <>{money(d.amount_minor, d.currency)} {cadences[d.cadence]}{d.shared?.map((p, n) => <span key={n}><br />{pays(p)}</span>)}{d.other && <><br />May be {d.other}</>}{!d.billed_through && <><br />No last billed day</>}</>}
        columns={[
          { name: "Number", cell: (d) => <><span className="code">{d.number}</span><small>From {date(d.starts_on)}</small></> },
          { name: "Billed up to", cell: (d) => (d.billed_through ? date(d.billed_through) : "Not in the files") },
          { name: "May be the same as", cell: (d) => d.other && <><span className="code">{d.other}</span>{d.other_starts_on && <small>From {date(d.other_starts_on)}</small>}</> },
          { name: "Price", right: true, cell: (d) => <>{money(d.amount_minor, d.currency)}<small>{cadences[d.cadence]}</small>{d.later_prices?.map((p) => <small key={p.starts_on}>{money(p.amount_minor, d.currency)} from {date(p.starts_on)}</small>)}{d.shared?.map((p, n) => <small key={n}>{pays(p)}</small>)}</> },
          { name: "Your answer", phone: true, right: true, cell: (d) => (
            <select aria-label={`Membership ${d.number} of ${d.person}`} value={said[d.number] ?? ""} onChange={(e) => setSaid({ ...said, [d.number]: e.target.value })}>
              <option value="">Leave out</option>
              {d.other && <option value="same">The same membership</option>}
              <option value="charge">{d.other ? "A second one, charge both" : "Charge for it"}</option>
            </select>
          ) },
        ]}
      />
      {rows.length > most && <More busy={false} load={() => setMost(most + 100)} />}
      {save.error && <Failed error={save.error} />}
      <div className="after-list"><Button disabled={!choices.length} busy={save.isPending} onClick={() => save.mutate(choices)}>Save {choices.length ? many(choices.length, "answer") : "answers"}</Button></div>
    </Section>
  );
}

function Working({ text, value, max }: { text: string; value?: number; max?: number }) {
  return <div className="busy" role="status"><progress value={value} max={max} aria-label="Progress" /><p>{text}</p></div>;
}

function Proof({ import: i, refused }: { import: Import; refused: number }) {
  const r = i.reconcile!;
  const off = r.files.filter((f) => f.unaccounted > 0);
  return (
    <>
      <div role="status"><Outcome import={i} refused={refused} missing={off.map((f) => `${title(f.file)}: ${many(f.unaccounted, "row")} missing. `).join("")} /></div>
      {r.money.length > 0 && (
        <Section title="Totals">
          <div className="scroll" role="region" aria-label="Totals" tabIndex={0}><table className="headed few agree">
            <thead><tr><th scope="col">Club</th><th scope="col" className="right">Your files</th><th scope="col" className="right">Harbor</th><th scope="col"><span className="hidden">Result</span></th></tr></thead>
            <tbody>
              {r.money.map((m, n) => {
                const result = m.files_minor === m.harbor_minor ? "Agrees" : <Problem>Off by {money(Math.abs(m.files_minor - m.harbor_minor), m.currency)}</Problem>;
                return <Fragment key={m.file + m.club + m.currency + (m.payer ?? "")}>
                  {m.file !== r.money[n - 1]?.file && <tr className="group"><th scope="rowgroup" colSpan={4}>{compared[m.file] ?? title(m.file)}</th></tr>}
                  <tr><th scope="row">{m.payer ?? m.club}{m.payer && <small>{m.club}</small>}<small className="only-small">{result}</small></th><td className="right">{money(m.files_minor, m.currency)}</td><td className="right">{money(m.harbor_minor, m.currency)}</td><td>{result}</td></tr>
                </Fragment>;
              })}
            </tbody>
          </table></div>
        </Section>
      )}
    </>
  );
}

function Files({ counts }: { counts: Counts[] }) {
  const columns: [keyof Omit<Counts, "file" | "waiting" | "needs_person" | "nobody_said">, string][] = [["rows", "Rows"], ["created", "New"], ["updated", "Changed"], ["same", "Same"], ["kept", "Kept as is"], ["refused", "Refused"], ["missing", "Not in this file"], ["held", "Run by Harbor"], ["left", "Not chosen"]];
  const used = columns.filter(([c]) => ["rows", "created", "refused"].includes(c) || sum(counts, c) > 0);
  return (
    <div className="scroll" role="region" aria-label="The files, row by row" tabIndex={0}><table className={used.length < 4 ? "headed few" : "headed"}>
      <thead><tr><th scope="col">File</th>{used.map(([c, w]) => <th key={c} scope="col" className="right">{w}</th>)}</tr></thead>
      <tbody>{counts.map((f) => <tr key={f.file}><th scope="row">{title(f.file)}</th>{used.map(([c]) => <td key={c} className={!f[c] ? "right quiet" : c === "refused" ? "right problem" : "right"}>{count(f[c] ?? 0)}</td>)}</tr>)}</tbody>
    </table></div>
  );
}

function Problems({ import: i }: { import: Import }) {
  const q = useInfiniteQuery({
    queryKey: ["problems", i.id, i.state], initialPageParam: undefined as number | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/imports/{id}/problems", { params: { path: { id: i.id }, query: { after: pageParam } } })),
    getNextPageParam: (last) => (last.length === 100 ? last.at(-1)?.id : undefined),
  });
  const rows = q.data?.pages.flat() ?? [];
  return (
    <Section title="Rows to review" aside={<a href={`/v1/imports/${i.id}/problems.csv`} download>Download as a spreadsheet</a>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
        <List
          headed label="Rows to review" first="What" rows={rows} id={(p) => String(p.id)} name={(p) => plainly(p.message)}
          columns={[
            { name: "Where", cell: (p) => <>{p.their_file ?? (p.file.includes(".") ? p.file : `${p.file}.csv`)}{(p.their_line ?? p.line) != null && `, line ${count(p.their_line ?? p.line!)}`}{p.old_id && <small className="code">{p.old_id}</small>}</> },
            { name: "Result", right: true, phone: true, cell: (p) => (p.severity === "refused" ? <Problem>Refused</Problem> : (p.their_line ?? p.line) != null && "Loaded") },
          ]}
        />
      )}
      {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
    </Section>
  );
}
