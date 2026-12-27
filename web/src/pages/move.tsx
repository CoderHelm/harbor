import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type DragEvent, Fragment, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { useKept } from "../kept";
import { ago, count, date, local, many, money, size } from "../format";
import { DEMO, InventedFiles, NoRealPeople } from "./demo";
import { may, useSession } from "../session";
import { Match } from "./match";
import { Waiting as Asked } from "./move-waiting";
import { Moves } from "./moving/list";
import { useMoves } from "./moving/use";
import { useDo } from "./billing/shared";
import { send } from "./send";
import { Button, Dialog, Empty, Failed, LinkButton, List, Loading, More, Now, Page, Problem, Section, TextButton, toast } from "../ui";
import "./move.css";

type Import = Schemas["Import"];
type Counts = Schemas["Counts"];
const title = (file: string) => (file.charAt(0).toUpperCase() + file.slice(1)).replaceAll("_", " ");
const sum = (counts: Counts[], of: keyof Omit<Counts, "file" | "waiting" | "needs_person">) => counts.reduce((n, c) => n + (c[of] ?? 0), 0);
const words: Record<string, string> = { receiving: "Not finished", checking: "Checking", mapping: "Waiting for you", ready: "Ready to load", loading: "Loading", done: "Loaded", failed: "Stopped" };

export function MoveData() {
  const session = useSession().data;
  const [bring, take] = [may(session, ["imports.run"]), may(session, ["export.read"])];
  const imports = useQuery({ enabled: bring, queryKey: ["imports"], queryFn: () => ask(api.GET("/v1/imports")), refetchInterval: (q) => (q.state.data?.some((i) => ["checking", "loading"].includes(i.state)) ? 2000 : false) });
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
              { name: "Status", phone: true, right: true, cell: (i) => <>{i.state === "failed" ? <Problem>{words.failed}</Problem> : words[i.state] ?? i.state}{i.waiting > 0 && <small>{count(i.waiting)} to allow</small>}</> },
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
  const q = useQuery({ queryKey: ["export", id], enabled: Boolean(id), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id: id! } } })), refetchInterval: (x) => (x.state.data?.state === "writing" ? 1500 : false) });
  const writing = start.isPending || (id !== undefined && (!q.data || q.data.state === "writing") && !q.error);
  return (
    <Section title="Take data out">
      <p>One zip with everything in Harbor, in the same kind of files you bring in.</p>
      {(start.error || q.error || q.data?.state === "failed") && <Failed error={start.error ?? q.error ?? new Failure("The copy could not be made. Try again.", 0)} />}
      {q.data?.url ? (
        <>
          <p>{many(q.data.rows ?? 0, "row")}, {size(q.data.size ?? 0)}. Kept for a day.</p>
          <a className="button main" href={q.data.url} download>Download the zip</a>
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
  const q = useQuery({ queryKey: ["import", id], queryFn: () => ask(api.GET("/v1/imports/{id}", { params: { path: { id } } })), refetchInterval: (x) => (["checking", "loading"].includes(x.state.data?.state ?? "") ? 1000 : false) });
  const [last, setLast] = useState(false);
  const moves = useMoves();
  const load = useMutation({
    mutationFn: (i: Import) => sure(() => api.POST("/v1/imports/{id}/load", { params: { path: { id } }, body: { overwrite, last_for: last ? ending?.id : undefined, files_sum: i.files_sum } })),
    onSuccess: (i) => { client.setQueryData(["import", id], i); for (const key of ["overview", "people", "plans", "clubs", "person", "audit", "imports", "moves", "move", "feeds"]) client.invalidateQueries({ queryKey: [key] }); },
  });
  if (q.error) return <Page title="Import"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Import"><Loading rows={8} /></Page>;
  const i = q.data;
  const ending = moves.data?.find((m) => m.state === "preparing" && m.frozen_at && m.source === i.source);
  const steps = i.mapped ? ["Send", "Match", "Check", "Load", "Prove"] : ["Send", "Check", "Load", "Prove"];
  const matching = i.state === "mapping" || (again && i.state === "ready");
  const at = i.state === "done" ? steps.length : steps.indexOf(matching ? "Match" : i.state === "failed" && i.rows_done > 0 ? "Load" : reached[i.state] ?? "Send");
  const counts = i.state === "done" || i.rows_done > 0 ? i.counts : i.preview ?? [];
  const refused = sum(counts, "refused"), fresh = sum(counts, "created"), changed = sum(counts, "updated"), same = sum(counts, "same"), kept = sum(counts, "kept"), asks = waits(i).length;
  return (
    <Page title={i.name} about={`${i.source ? `From ${i.source}. ` : ""}${i.started_by}, ${ago(i.created_at)}${i.allowed_by ? `. Loaded by ${i.allowed_by}` : ""}`}>
      <ol className="steps" aria-label="Progress">{steps.map((s, n) => <li key={s} className={n < at ? "done" : undefined} aria-current={n === at ? "step" : undefined}>{n + 1}. {s}{n < at && <span className="hidden">, done</span>}</li>)}</ol>
      {matching && <Match id={id} onSaved={(saved) => { setAgain(false); client.setQueryData(["import", id], saved); }} />}
      {i.state === "checking" && <Working text="Reading every row and every link between files." />}
      {i.state === "loading" && <Working text={`${count(i.rows_done)} of ${count(i.rows_total)} rows. You can leave this page.`} value={i.rows_done} max={i.rows_total} />}
      {i.state === "receiving" && <Empty title="The files did not all arrive" action={<LinkButton kind="main" to="/move">Send them again</LinkButton>} />}
      {i.state === "failed" && <Now problem title="The import stopped" action={i.rows_done > 0 ? <Button kind="blue" busy={load.isPending} onClick={() => load.mutate(i)}>Carry on</Button> : <LinkButton to="/move">Send files again</LinkButton>}><p role="alert">{i.failure}</p></Now>}
      {load.error && <Failed error={load.error} />}
      {i.state === "ready" && !matching && (
        <Now
          title={fresh + changed === 0 ? (asks ? `${many(asks, "membership waits", "memberships wait")} for your answer` : "There is nothing new to load") : refused ? `${many(fresh + changed, "row is", "rows are")} ready, ${count(refused)} ${refused === 1 ? "is" : "are"} refused` : `All ${count(fresh + changed + same + kept)} rows are good`}
          action={<>
            {i.mapped && <Button onClick={() => setAgain(true)}>Change the matching</Button>}
            {(fresh + changed + (overwrite ? kept : 0) > 0 || last) && <Button kind="blue" busy={load.isPending} onClick={() => load.mutate(i)}>Load {many(fresh + changed + (overwrite ? kept : 0), "row")}</Button>}
          </>}
        >
          <p>{[fresh && `${count(fresh)} new`, changed && `${count(changed)} changed`, same && `${count(same)} the same as before`, kept && `${count(kept)} changed in Harbor since`].filter(Boolean).join(", ")}.{asks > 0 && " What waits for your answer is below, and nothing of it is loaded before."}{refused > asks && (asks ? " Every refused row is listed with its reason." : " Refused rows are listed below with the reason. Fix them in your old system's export and send it again, or load the rest now.")}</p>
          {i.held_why.map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
          {!i.held_why.length && i.sent_by_program && i.needs_person.length > 0 && <p>A program sent these files, and they change what members pay at {i.needs_person.join(", ")}. Look at them before you load them.</p>}
          {ending && <label className="tick"><input type="checkbox" checked={last} onChange={(e) => setLast(e.target.checked)} />This is the last import for {ending.name} before the switch</label>}
          {kept > 0 && <label className="tick"><input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} />Replace the {many(kept, "record")} that staff changed in Harbor</label>}
        </Now>
      )}
      {i.charged_there.length > 0 && <p className="charged-there">Harbor charges nobody at {i.charged_there.join(", ")} yet. The system before goes on charging there until somebody switches.</p>}
      {i.state === "done" && i.reconcile && <Proof import={i} refused={refused} />}
      {i.waiting > 0 && i.state !== "loading" && <Asked import={i} />}
      {["ready", "done"].includes(i.state) && !matching && <><Changes import={i} /><Waiting import={i} /></>}
      {counts.length > 0 && !matching && <Section title={i.state === "done" ? "What was done" : "File by file"}><Files counts={counts} /></Section>}
      {(refused > 0 || i.warnings > 0) && i.state !== "checking" && !matching && <Problems import={i} />}
    </Page>
  );
}

const cadences: Record<string, string> = { monthly: "a month", yearly: "a year", once: "once" };

const parts: Record<string, string> = { price: "price", cadence: "how often it is paid", later_prices: "later prices", plan: "plan", payer: "payer", people: "people", club: "club", starts_on: "first day", ends_on: "last day", billed_through: "last billed day" };
const said = (v: string) => cadences[v] ?? v.replace(/\b(\d+)\.(\d\d) ([A-Z]{3})\b/g, (_, whole, cents, currency) => money(Number(whole + cents), currency)).replace(/\b\d{4}-\d\d-\d\d\b/g, (d) => date(d));
/** What was different when somebody answered. */
const since = (c: Schemas["ArrivalChange"]) => `${parts[c.what] ?? c.what} was ${said(c.before)}`;

/** What waits, once for each number: one change can be in the list of plans and in the memberships. */
const waits = (i: Import) => [...new Map((i.state === "done" ? i.counts : i.preview ?? []).flatMap((c) => c.waiting ?? []).map((d) => [d.number, d])).values()];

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
  const rows = waits(i).filter((d) => d.differs?.length);
  if (!rows.length) return null;
  // Only a price in the same currency can be answered with one press. Everything else is looked at one by one.
  const alike = rows.filter((d) => d.was && d.was.currency === d.currency && d.cadence !== "once" && d.was.cadence !== "once" && d.differs?.some((c) => ["price", "cadence"].includes(c.what)));
  const plain = alike.filter((d) => d.differs?.every((c) => c.what === "price"));
  const month = (minor: number, cadence: string) => (cadence === "yearly" ? Math.round(minor / 12) : minor);
  const more = (d: (typeof rows)[number]) => month(d.amount_minor, d.cadence) - month(d.was?.amount_minor ?? 0, d.was?.cadence ?? d.cadence);
  const signed = (minor: number, currency: string) => (minor === 0 ? "the same" : `${money(Math.abs(minor), currency)} ${minor > 0 ? "more" : "less"}`);
  const sums = new Map<string, number>();
  for (const d of plain) sums.set(d.currency, (sums.get(d.currency) ?? 0) + more(d));
  const choices = rows.filter((d) => yes[d.number]).map((d) => ({ number: d.number, other: d.other, same: false }));
  const side = (d: (typeof rows)[number], now: boolean) => d.differs?.map((c) => <small key={c.what}>{(parts[c.what] ?? c.what).replace(/^./, (l) => l.toUpperCase())}: {said(now ? c.now : c.before)}</small>);
  return (
    <Section title="Changes to what Harbor charges">
      <p>Harbor charges these members already. They stay as they are in Harbor until you say yes.{i.state === "done" && " Your answers count when you send the files again."}</p>
      {plain.length > 1 && (
        <p>
          {plain.length === rows.length ? `All ${count(plain.length)}` : `${count(plain.length)} of them`} change only the price. Together that is {[...sums].map(([currency, minor]) => signed(minor, currency)).join(" and ")} a month. <TextButton onClick={() => setYes((s) => ({ ...s, ...Object.fromEntries(plain.map((d) => [d.number, true])) }))}>Change these {count(plain.length)}</TextButton>
        </p>
      )}
      <List
        label="Changes to what Harbor charges" first="Member" rows={rows.slice(0, most)} id={(d) => d.number} name={(d) => d.person || d.payer || d.number} sub={(d) => <>{d.plan} <span className="code">{d.number}</span>{d.changed?.length ? <Problem>Changed since the last answer: {d.changed.map(since).join(", ")}</Problem> : null}</>}
        short={(d) => <>{d.differs?.map((c) => <span key={c.what}>{parts[c.what] ?? c.what}: {said(c.before)}, now {said(c.now)}<br /></span>)}</>}
        columns={[
          { name: "In Harbor", cell: (d) => side(d, false) },
          { name: "In the files", cell: (d) => side(d, true) },
          { name: "A month", right: true, cell: (d) => (alike.includes(d) ? signed(more(d), d.currency) : "") },
          { name: "Your answer", phone: true, right: true, cell: (d) => (
            <select aria-label={`Change of ${d.number} of ${d.person}`} value={yes[d.number] ? "yes" : ""} onChange={(e) => setYes({ ...yes, [d.number]: e.target.value === "yes" })}>
              <option value="">Leave it</option>
              <option value="yes">Change it</option>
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
        short={(d) => <>{money(d.amount_minor, d.currency)} {cadences[d.cadence]}{d.other && <><br />May be {d.other}</>}{!d.billed_through && <><br />No last billed day</>}</>}
        columns={[
          { name: "Number", cell: (d) => <><span className="code">{d.number}</span><small>From {date(d.starts_on)}</small></> },
          { name: "Billed up to", cell: (d) => (d.billed_through ? date(d.billed_through) : "Not in the files") },
          { name: "May be the same as", cell: (d) => d.other && <><span className="code">{d.other}</span>{d.other_starts_on && <small>From {date(d.other_starts_on)}</small>}</> },
          { name: "Price", right: true, cell: (d) => <>{money(d.amount_minor, d.currency)}<small>{cadences[d.cadence]}</small>{d.later_prices?.map((p) => <small key={p.starts_on}>{money(p.amount_minor, d.currency)} from {date(p.starts_on)}</small>)}</> },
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
      <div role="status">
        {r.agrees
          ? <Now title={`Every row is accounted for${r.money.length > 0 ? " and all money agrees" : ""}`} action={<LinkButton to="/members">See your members</LinkButton>}><p>{refused ? `${many(refused, "row was", "rows were")} refused. They are listed below.` : "Nothing was refused."}{i.decided_by && ` ${i.decided_by} sent these files and loaded them, so nothing had to wait.`}</p></Now>
          : <Now problem title="Harbor does not agree with your files"><p>{off.map((f) => `${title(f.file)}: ${many(f.unaccounted, "row")} missing. `)}{r.left_over?.length && off.length === 0 && r.money.every((m) => m.files_minor === m.harbor_minor) ? "Your files are in. Something is left on a closed account, which is shown below." : "Load again, and ask for help if it stays."}</p></Now>}
      </div>
      {r.left_over && r.left_over.length > 0 && <LeftOver all={r.left_over} />}
      {r.money.length > 0 && (
        <Section title="Money, in your files and in Harbor">
          <div className="scroll" role="region" aria-label="Money, in your files and in Harbor" tabIndex={0}><table className="headed few agree">
            <thead><tr><th scope="col">Club</th><th scope="col" className="right">Your files</th><th scope="col" className="right">Harbor</th><th scope="col"><span className="hidden">Result</span></th></tr></thead>
            <tbody>
              {r.money.map((m, n) => {
                const result = m.files_minor === m.harbor_minor ? "Agrees" : <Problem>Off by {money(Math.abs(m.files_minor - m.harbor_minor), m.currency)}</Problem>;
                return <Fragment key={m.file + m.club + m.currency}>
                  {m.file !== r.money[n - 1]?.file && <tr className="group"><th scope="rowgroup" colSpan={4}>{m.file === "balances" ? "Balances owed" : "Membership prices"}</th></tr>}
                  <tr><th scope="row">{m.club}<small className="only-small">{result}</small></th><td className="right">{money(m.files_minor, m.currency)}</td><td className="right">{money(m.harbor_minor, m.currency)}</td><td>{result}</td></tr>
                </Fragment>;
              })}
            </tbody>
          </table></div>
        </Section>
      )}
    </>
  );
}

/** Two records were made one, and something stayed on the account of the closed one. Nobody but a person moves it. */
function LeftOver({ all }: { all: Schemas["ClosedBalance"][] }) {
  const [moving, setMoving] = useState<Schemas["ClosedBalance"]>(), [moved, setMoved] = useState<string[]>([]);
  return (
    <Section title="Left on closed accounts">
      <div className="scroll"><table className="headed">
        <thead><tr><th scope="col">Payer</th><th scope="col">Club</th><th scope="col">What it means</th><th scope="col"><span className="hidden">Move it</span></th></tr></thead>
        <tbody>{all.map((l) => (
          <tr key={l.account_id}><th scope="row">{l.kept_payer}</th><td>{l.club}</td>
            <td>Asked for {money(Math.abs(l.owed_minor), l.currency)} too {l.owed_minor < 0 ? "much" : "little"}</td>
            <td className="right">{moved.includes(l.account_id) ? "Moved" : <Button onClick={() => setMoving(l)} aria-label={`Move it: what is left for ${l.kept_payer}`}>Move it</Button>}</td></tr>
        ))}</tbody>
      </table></div>
      {moving && <MoveRest left={moving} onClose={(done) => { if (done) setMoved((m) => [...m, moving.account_id]); setMoving(undefined); }} />}
    </Section>
  );
}

function MoveRest({ left: l, onClose }: { left: Schemas["ClosedBalance"]; onClose: (done: boolean) => void }) {
  const move = useDo((_: void, key) => sure(() => api.POST("/v1/billing/accounts/{id}/move-rest", { params: { path: { id: l.account_id } }, headers: key, body: { owed_minor: l.owed_minor } })), () => { toast("Moved. Load the files again to check."); onClose(true); });
  const more = l.owed_minor > 0;
  return (
    <Dialog title={`Move what is left for ${l.kept_payer}`} onClose={() => onClose(false)}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!move.isPending) move.mutate(); }}>
        <p>Two records of {l.kept_payer} were made one at {l.club}, and {money(l.owed_minor, l.currency)} stayed on the closed account{l.payer !== l.kept_payer && ` of ${l.payer}`}. Moving it makes what {l.kept_payer} owes {money(Math.abs(l.owed_minor), l.currency)} {more ? "more" : "less"}.</p>
        <p>Compare it with your files first. If they paid the wrong amount already, look at their payments too.</p>
        {move.error && <Failed error={move.error} />}
        <footer><Button onClick={() => onClose(false)}>Cancel</Button><Button type="submit" kind="main" busy={move.isPending}>Move it</Button></footer>
      </form>
    </Dialog>
  );
}

function Files({ counts }: { counts: Counts[] }) {
  const columns: [keyof Omit<Counts, "file" | "waiting" | "needs_person">, string][] = [["rows", "Rows"], ["created", "New"], ["updated", "Changed"], ["same", "Same"], ["kept", "Kept as is"], ["refused", "Refused"], ["missing", "Not in this file"], ["held", "Run by Harbor"], ["left", "Not chosen"]];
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
    <Section title="Rows to look at" aside={<a href={`/v1/imports/${i.id}/problems.csv`} download>Download as a spreadsheet</a>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
        <List
          label="Rows to look at" first="What" rows={rows} id={(p) => String(p.id)} name={(p) => p.message}
          columns={[
            { name: "Where", cell: (p) => <>{p.their_file ?? (p.file.includes(".") ? p.file : `${p.file}.csv`)}{(p.their_line ?? p.line) != null && `, line ${count(p.their_line ?? p.line!)}`}{p.old_id && <small className="code">{p.old_id}</small>}</> },
            { name: "Result", right: true, phone: true, cell: (p) => (p.severity === "refused" ? <Problem>Refused</Problem> : "Loaded") },
          ]}
        />
      )}
      {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
    </Section>
  );
}
