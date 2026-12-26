import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type DragEvent, Fragment, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { useKept } from "../kept";
import { ago, count, date, local, many, money, size } from "../format";
import { DEMO, InventedFiles, NoRealPeople } from "./demo";
import { may, useSession } from "../session";
import { useNewMemberPrices } from "./content/new-members";
import { Outcome } from "./left-out";
import { LostBalances } from "./lost-balances";
import { Match } from "./match";
import { Moves } from "./moving/list";
import { NeverBilled } from "./never-billed";
import { SharedBills } from "./shared-bills";
import { useMoves } from "./moving/use";
import { send } from "./send";
import { Button, Empty, Failed, LinkButton, List, Loading, More, Now, Page, Problem, Section, TextButton } from "../ui";
import { plainly } from "./plainly";
import "./move.css";

type Import = Schemas["Import"];
type Counts = Schemas["Counts"];
const title = (file: string) => (file.charAt(0).toUpperCase() + file.slice(1)).replaceAll("_", " ");
const sum = (counts: Counts[], of: keyof Omit<Counts, "file" | "waiting">) => counts.reduce((n, c) => n + (c[of] ?? 0), 0);
const compared: Record<string, string> = { memberships: "Membership prices", balances: "Balances owed", membership_payers: "The next bill of everybody who pays" };
const words: Record<string, string> = { receiving: "Not finished", checking: "Checking", mapping: "Waiting for you", ready: "Ready to load", loading: "Loading", done: "Loaded", failed: "Stopped" };

export function MoveData() {
  const session = useSession().data;
  const [bring, take] = [may(session, ["imports.run"]), may(session, ["export.read"])];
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
    mutationFn: () => sure(() => api.POST("/v1/imports/{id}/load", { params: { path: { id } }, body: { overwrite, last_for: last ? ending?.id : undefined, currencies_right: right } })),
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
  const refused = sum(counts, "refused"), fresh = sum(counts, "created"), changed = sum(counts, "updated"), same = sum(counts, "same"), kept = sum(counts, "kept");
  const writes = fresh + changed + (overwrite ? kept : 0);
  return (
    <Page title={i.name} about={`${i.source ? `From ${i.source}. ` : ""}${i.started_by}, ${ago(i.created_at)}`}>
      <ol className="steps" aria-label="Progress">{steps.map((s, n) => <li key={s} className={n < at ? "done" : undefined} aria-current={n === Math.min(at, steps.length - 1) ? "step" : undefined}>{n + 1}. {s}{n < at && <span className="hidden">, done</span>}</li>)}</ol>
      {matching && <Match id={id} onSaved={(saved) => { setAgain(false); client.setQueryData(["import", id], saved); }} />}
      {i.state === "checking" && <Working text="Reading every row and every link between files." />}
      {i.loads_itself && <Working text="Harbor looks for anything odd, and loads this delivery by itself if there is nothing." />}
      {i.state === "loading" && <Working text={`${count(i.rows_done)} of ${count(i.rows_total)} rows. You can leave this page.`} value={i.rows_done} max={i.rows_total} />}
      {i.state === "receiving" && <Empty title="Upload incomplete" action={<LinkButton kind="main" to="/move">Send them again</LinkButton>} />}
      {i.state === "failed" && <Now problem title="The import stopped" action={i.rows_done > 0 ? <Button kind="blue" busy={load.isPending} onClick={() => load.mutate()}>Carry on</Button> : <><LinkButton to="/move">Send files again</LinkButton><Button busy={check.isPending} onClick={() => check.mutate()}>Check again</Button></>}><p role="alert">{i.failure}</p></Now>}
      {(load.error ?? check.error) && <Failed error={load.error ?? check.error} />}
      {i.state === "ready" && !i.loads_itself && !matching && (
        <Now
          title={fresh + changed === 0 ? "Nothing is new or changed" : refused ? `${many(fresh + changed, "row is", "rows are")} ready, ${count(refused)} ${refused === 1 ? "is" : "are"} refused` : `All ${count(fresh + changed + same + kept)} rows are good`}
          action={<>
            {i.mapped && <Button onClick={() => setAgain(true)}>Change the matching</Button>}
            <Button kind="blue" busy={load.isPending} disabled={i.other_currency.length > 0 && !right} onClick={() => load.mutate()}>{writes > 0 ? `Load ${many(writes, "row")}` : "Load and compare"}</Button>
          </>}
        >
          <p>{[fresh && `${count(fresh)} new`, changed && `${count(changed)} changed`, same && `${count(same)} the same as before`, kept && `${count(kept)} changed in Harbor since`].filter(Boolean).join(", ")}.{refused > 0 && " Refused rows are listed below with the reason. Fix them in your old system's export and send it again, or load the rest now."}{writes === 0 && " Loading changes no record. Harbor compares everything again, and lists what did not come in."}</p>
          {i.held_why.map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
          {i.other_currency.map((o) => <p key={`${o.file} ${o.club} ${o.currency}`}><Problem>{o.file === "clubs" ? `${o.club} is in ${o.currency} in these files, and in ${o.club_currency} in Harbor.` : `${many(o.rows, "row")} of ${o.file}.csv at ${o.club} ${o.rows === 1 ? "is" : "are"} in ${o.currency}. The club charges in ${o.club_currency}.`}</Problem></p>)}
          {i.other_currency.length > 0 && <label className="tick"><input type="checkbox" checked={right} onChange={(e) => setRight(e.target.checked)} />I have looked, and these currencies are right</label>}
          {ending && <label className="tick"><input type="checkbox" checked={last} onChange={(e) => setLast(e.target.checked)} />This is the last import for {ending.name} before the switch</label>}
          {kept > 0 && <label className="tick"><input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} />Replace the {many(kept, "record")} that staff changed in Harbor</label>}
        </Now>
      )}
      {i.charged_there.length > 0 && <p>Harbor charges nobody at {i.charged_there.join(", ")} yet. The system before goes on charging there until somebody switches.</p>}
      {i.state === "done" && i.reconcile && <Proof import={i} refused={refused} />}
      {i.state === "done" && <LostBalances import={i} />}
      {["ready", "done"].includes(i.state) && !matching && <><Waiting import={i} /><NeverBilled import={i} /><SharedBills import={i} /></>}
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

const cadences: Record<string, string> = { monthly: "a month", yearly: "a year", once: "once" };

/** New memberships at a club that Harbor charges. Nobody is charged because of a file alone, so a person says yes to them. */
function Waiting({ import: i }: { import: Import }) {
  const client = useQueryClient();
  const [said, setSaid] = useState<Record<string, string>>({}), [most, setMost] = useState(100);
  const save = useMutation({
    mutationFn: (choices: Schemas["ArrivalChoice"][]) => sure(() => api.POST("/v1/imports/{id}/arrivals", { params: { path: { id: i.id } }, body: { choices } })),
    onSuccess: (saved) => { setSaid({}); client.setQueryData(["import", i.id], saved); client.invalidateQueries({ queryKey: ["problems", i.id] }); },
  });
  const rows = (i.state === "done" ? i.counts : i.preview ?? []).flatMap((c) => c.waiting ?? []);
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
        label="New memberships Harbor would charge for" first="Member" rows={rows.slice(0, most)} id={(d) => d.number} name={(d) => d.person} sub={(d) => d.plan}
        short={(d) => <>{money(d.amount_minor, d.currency)} {cadences[d.cadence]}{d.other && <><br />May be {d.other}</>}{!d.billed_through && <><br />No last billed day</>}</>}
        columns={[
          { name: "Number", cell: (d) => <><span className="code">{d.number}</span><small>From {date(d.starts_on)}</small></> },
          { name: "Billed up to", cell: (d) => (d.billed_through ? date(d.billed_through) : "Not in the files") },
          { name: "May be the same as", cell: (d) => d.other && <><span className="code">{d.other}</span>{d.other_starts_on && <small>From {date(d.other_starts_on)}</small>}</> },
          { name: "Price", right: true, cell: (d) => <>{money(d.amount_minor, d.currency)}<small>{cadences[d.cadence]}</small></> },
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
          <div className="scroll"><table className="headed few agree">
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
  const columns: [keyof Omit<Counts, "file" | "waiting">, string][] = [["rows", "Rows"], ["created", "New"], ["updated", "Changed"], ["same", "Same"], ["kept", "Kept as is"], ["refused", "Refused"], ["missing", "Not in this file"], ["held", "Run by Harbor"], ["left", "Not chosen"]];
  const used = columns.filter(([c]) => ["rows", "created", "refused"].includes(c) || sum(counts, c) > 0);
  return (
    <div className="scroll"><table className={used.length < 4 ? "headed few" : "headed"}>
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
            { name: "Result", right: true, phone: true, cell: (p) => (p.severity === "refused" ? <Problem>Refused</Problem> : "Loaded") },
          ]}
        />
      )}
      {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
    </Section>
  );
}
