import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type DragEvent, Fragment, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, Failure, once, type Schemas } from "../api";
import { ago, count, many, money, size } from "../format";
import { Match } from "./match";
import { Button, Empty, Failed, Icon, LinkButton, Loading, Page, Panel } from "../ui";

type Import = Schemas["Import"];
type Counts = Schemas["Counts"];
const title = (file: string) => (file.charAt(0).toUpperCase() + file.slice(1)).replaceAll("_", " ");
const sum = (counts: Counts[], of: keyof Omit<Counts, "file">) => counts.reduce((n, c) => n + c[of], 0);
const words: Record<string, [string, string]> = { receiving: ["wait", "Not finished"], checking: ["wait", "Checking"], mapping: ["wait", "Waiting for you"], ready: ["cool", "Ready to load"], loading: ["wait", "Loading"], done: ["good", "Loaded"], failed: ["bad", "Stopped"] };
const Progress = ({ of }: { of: string }) => <span className={`state ${words[of]?.[0] ?? "off"}`}>{words[of]?.[1] ?? of}</span>;

async function send(files: File[], onPart: (done: number) => void) {
  const made = await ask(api.POST("/v1/imports", { headers: once(), body: { files: files.map((f) => ({ name: f.name, size: f.size })) } }));
  let done = 0;
  for (const [n, file] of files.entries()) {
    const url = new URL(made.files[n]!.url, window.location.origin);
    const own = url.origin === window.location.origin;
    // Straight to storage when Harbor runs on AWS. Nothing about the session goes along.
    const reply = await fetch(url, { method: "PUT", body: file, credentials: own ? "same-origin" : "omit", headers: own ? { "x-harbor-request": "1", "content-type": "application/octet-stream" } : {} }).catch(() => undefined);
    if (!reply?.ok) throw new Failure(`${file.name} did not arrive. Check your connection and send the files again.`, 0);
    onPart((done += file.size));
  }
  await ask(api.POST("/v1/imports/{id}/check", { params: { path: { id: made.id } } }));
  return made.id;
}

export function MoveData() {
  const imports = useQuery({ queryKey: ["imports"], queryFn: () => ask(api.GET("/v1/imports")), refetchInterval: (q) => (q.state.data?.some((i) => ["checking", "loading"].includes(i.state)) ? 2000 : false) });
  return (
    <Page title="Move data" about="Bring everything from your old system, as often as you like. Take it out again just as easily.">
      <div className="grid wide-left">
        <Bring />
        <TakeOut />
      </div>
      <Panel title="Earlier imports">
        {imports.error ? <Failed error={imports.error} again={() => imports.refetch()} /> : !imports.data ? <Loading rows={3} /> : !imports.data.length ? <p className="nothing">None yet. The first one is usually a small test.</p> : (
          <ul className="imports">
            {imports.data.map((i) => {
              const counts = i.state === "done" ? i.counts : i.preview ?? [];
              return <li key={i.id}><Link to={`/move/${i.id}`} className="cover">{i.name}</Link><Progress of={i.state} /><span className="sub">{i.source && `From ${i.source}. `}{counts.length > 0 && `${many(sum(counts, "rows"), "row")}, ${count(sum(counts, "refused"))} refused. `}{i.started_by}, {ago(i.created_at)}</span></li>;
            })}
          </ul>
        )}
      </Panel>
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
  const choose = (list: FileList | null) => {
    const chosen = [...(list ?? [])].filter((f) => !f.name.startsWith("."));
    if (!chosen.length || sending.isPending) return;
    setFiles(chosen);
    setSent(0);
    sending.mutate(chosen);
  };
  const drop = (e: DragEvent) => { e.preventDefault(); setOver(false); choose(e.dataTransfer.files); };
  return (
    <Panel title="Bring data in" aside={<a href="/v1/imports/template" download>Blank files to fill in</a>}>
      <div className={over ? "drop over" : "drop"} onDragOver={(e) => { e.preventDefault(); setOver(true); }} onDragLeave={() => setOver(false)} onDrop={drop}>
        {sending.isPending ? (
          <div role="status"><p><strong>Sending {many(files.length, "file")}</strong></p><progress value={sent} max={total || 1} aria-label="Sent" /><p className="sub">{size(sent)} of {size(total)}</p></div>
        ) : (
          <>
            <Icon name="up" size={28} />
            <p><strong>Drop your files here</strong></p>
            <p className="sub">Whatever your old system exports: Excel, CSV, or one zip of them. As they are.</p>
            <Button kind="main" onClick={() => picker.current?.click()}>Choose files</Button>
            <input ref={picker} type="file" multiple accept=".csv,.tsv,.txt,.xlsx,.xlsm,.xls,.xlsb,.ods,.json,.zip" hidden data-testid="files" onChange={(e) => { choose(e.target.files); e.target.value = ""; }} />
          </>
        )}
      </div>
      {sending.error && <Failed error={sending.error} />}
      <p className="sub promise"><Icon name="check" size={16} />Your files are checked first. Nothing is saved until you say so.</p>
    </Panel>
  );
}

function TakeOut() {
  const [id, setId] = useState<string>();
  const start = useMutation({ mutationFn: () => ask(api.POST("/v1/exports", { headers: once() })), onSuccess: (e) => setId(e.id) });
  const q = useQuery({ queryKey: ["export", id], enabled: Boolean(id), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id: id! } } })), refetchInterval: (x) => (x.state.data?.state === "writing" ? 1500 : false) });
  const writing = start.isPending || (id !== undefined && (!q.data || q.data.state === "writing") && !q.error);
  return (
    <Panel title="Take data out">
      <p>Everything in Harbor, in the same files you brought in. No lock, no request, no wait.</p>
      {(start.error || q.error || q.data?.state === "failed") && <Failed error={start.error ?? q.error ?? new Failure("The copy could not be made. Try again.", 0)} />}
      {q.data?.url ? (
        <>
          <p className="calm"><Icon name="check" />{many(q.data.rows ?? 0, "row")}, {size(q.data.size ?? 0)}. Kept for a day.</p>
          <a className="button main" href={q.data.url} download><Icon name="down" />Download the zip</a>
        </>
      ) : <Button icon="down" busy={writing} onClick={() => start.mutate()}>{writing ? "Writing your files" : "Make a copy"}</Button>}
    </Panel>
  );
}

const reached: Record<string, string> = { receiving: "Send", mapping: "Match", checking: "Check", ready: "Load", loading: "Load", failed: "Check" };

export function Import() {
  const { id = "" } = useParams();
  const client = useQueryClient();
  const [overwrite, setOverwrite] = useState(false);
  const [again, setAgain] = useState(false);
  const q = useQuery({ queryKey: ["import", id], queryFn: () => ask(api.GET("/v1/imports/{id}", { params: { path: { id } } })), refetchInterval: (x) => (["checking", "loading"].includes(x.state.data?.state ?? "") ? 1000 : false) });
  const load = useMutation({
    mutationFn: () => ask(api.POST("/v1/imports/{id}/load", { params: { path: { id } }, body: { overwrite } })),
    onSuccess: (i) => { client.setQueryData(["import", id], i); for (const key of ["overview", "people", "plans", "clubs", "person", "audit", "imports"]) client.invalidateQueries({ queryKey: [key] }); },
  });
  const back = <Link className="back" to="/move"><Icon name="back" size={16} />Move data</Link>;
  if (q.error) return <>{back}<Page title="Import"><Failed error={q.error} again={() => q.refetch()} /></Page></>;
  if (!q.data) return <>{back}<Page title="Import"><Loading rows={10} /></Page></>;
  const i = q.data;
  const steps = i.mapped ? ["Send", "Match", "Check", "Load", "Prove"] : ["Send", "Check", "Load", "Prove"];
  const matching = i.state === "mapping" || (again && i.state === "ready");
  const at = i.state === "done" ? steps.length : steps.indexOf(matching ? "Match" : i.state === "failed" && i.rows_done > 0 ? "Load" : reached[i.state] ?? "Send");
  const counts = i.state === "done" || i.rows_done > 0 ? i.counts : i.preview ?? [];
  const refused = sum(counts, "refused"), fresh = sum(counts, "created"), changed = sum(counts, "updated"), same = sum(counts, "same"), kept = sum(counts, "kept");
  return (
    <>
      {back}
      <Page title={i.name} about={<>{i.source && `From ${i.source}. `}{i.started_by}, {ago(i.created_at)}</>}>
        <ol className="steps" aria-label="Progress">{steps.map((s, n) => <li key={s} className={n < at ? "done" : n === at ? "now" : ""} aria-current={n === at ? "step" : undefined}><span>{n < at ? <Icon name="check" size={14} /> : n + 1}</span>{s}</li>)}</ol>
        {matching && <Match id={id} onSaved={(saved) => { setAgain(false); client.setQueryData(["import", id], saved); }} />}
        {i.state === "checking" && <Working text="Reading every row and every link between files." />}
        {i.state === "loading" && <Working text={`${count(i.rows_done)} of ${count(i.rows_total)} rows. You can leave this page.`} value={i.rows_done} max={i.rows_total} />}
        {i.state === "receiving" && <Empty title="The files did not all arrive" action={<LinkButton kind="main" to="/move">Send them again</LinkButton>} />}
        {i.state === "failed" && <div className="notice stop" role="alert"><Icon name="alert" /><div><p>{i.failure}</p></div>{i.rows_done > 0 ? <Button busy={load.isPending} onClick={() => load.mutate()}>Carry on</Button> : <LinkButton to="/move">Send files again</LinkButton>}</div>}
        {load.error && <Failed error={load.error} />}
        {i.state === "ready" && !matching && (
          <div className="verdict">
            <div>
              <h2>{fresh + changed === 0 ? "There is nothing new to load" : refused ? `${many(fresh + changed, "row is", "rows are")} ready, ${count(refused)} ${refused === 1 ? "is" : "are"} refused` : `All ${count(fresh + changed + same + kept)} rows are good`}</h2>
              <p>{[fresh && `${count(fresh)} new`, changed && `${count(changed)} changed`, same && `${count(same)} the same as before`, kept && `${count(kept)} changed in Harbor since`].filter(Boolean).join(", ")}.{refused > 0 && " Refused rows are listed below with the reason. Fix them in your old system's export and send it again, or load the rest now."}</p>
              {kept > 0 && <label className="tick"><input type="checkbox" checked={overwrite} onChange={(e) => setOverwrite(e.target.checked)} />Replace the {many(kept, "record")} that staff changed in Harbor</label>}
            </div>
            <div className="actions">
            {i.mapped && <Button onClick={() => setAgain(true)}>Change the matching</Button>}
            {fresh + changed + (overwrite ? kept : 0) > 0 && <Button kind="main" busy={load.isPending} onClick={() => load.mutate()}>Load {many(fresh + changed + (overwrite ? kept : 0), "row")}</Button>}
            </div>
          </div>
        )}
        {i.state === "done" && i.reconcile && <Proof import={i} refused={refused} />}
        {counts.length > 0 && !matching && <Panel title={i.state === "done" ? "What was done" : "File by file"}><Files counts={counts} /></Panel>}
        {(refused > 0 || i.warnings > 0) && i.state !== "checking" && !matching && <Problems import={i} />}
      </Page>
    </>
  );
}

function Working({ text, value, max }: { text: string; value?: number; max?: number }) {
  return <div className="panel busy" role="status"><progress value={value} max={max} aria-label="Progress" /><p>{text}</p></div>;
}

function Proof({ import: i, refused }: { import: Import; refused: number }) {
  const r = i.reconcile!;
  const off = r.files.filter((f) => f.unaccounted > 0);
  return (
    <>
      <div className={r.agrees ? "standing good" : "standing stop"} role="status">
        <Icon name={r.agrees ? "check" : "alert"} />
        <span>{r.agrees ? <><strong>Every row is accounted for{r.money.length > 0 && " and all money agrees"}.</strong> {refused ? `${many(refused, "row was", "rows were")} refused and nothing was lost quietly.` : "Nothing was refused."}</> : <><strong>Harbor does not agree with your files.</strong> {off.map((f) => `${title(f.file)}: ${many(f.unaccounted, "row")} missing. `)}Load again, and ask for help if it stays.</>}</span>
        {r.agrees && <LinkButton to="/members">See your members</LinkButton>}
      </div>
      {r.money.length > 0 && (
        <Panel title="Money, in your files and in Harbor">
          <div className="scroll"><table className="money">
            <thead><tr><th scope="col">Club</th><th scope="col" className="n">Your files</th><th scope="col" className="n">Harbor</th><th scope="col"><span className="hidden">Result</span></th></tr></thead>
            <tbody>
              {r.money.map((m, n) => (
                <Fragment key={m.file + m.club + m.currency}>
                  {m.file !== r.money[n - 1]?.file && <tr className="group"><th scope="rowgroup" colSpan={4}>{m.file === "balances" ? "Balances owed" : "Membership prices"}</th></tr>}
                  <tr><th scope="row">{m.club}</th><td className="n">{money(m.files_minor, m.currency)}</td><td className="n">{money(m.harbor_minor, m.currency)}</td><td>{m.files_minor === m.harbor_minor ? <span className="agrees"><Icon name="check" size={15} /><span>Agrees</span></span> : <span className="owes">Off by {money(Math.abs(m.files_minor - m.harbor_minor), m.currency)}</span>}</td></tr>
                </Fragment>
              ))}
            </tbody>
          </table></div>
        </Panel>
      )}
    </>
  );
}

function Files({ counts }: { counts: Counts[] }) {
  const columns: [keyof Omit<Counts, "file">, string][] = [["rows", "Rows"], ["created", "New"], ["updated", "Changed"], ["same", "Same"], ["kept", "Kept as is"], ["refused", "Refused"], ["missing", "Not in this file"]];
  const used = columns.filter(([c]) => ["rows", "created", "refused"].includes(c) || sum(counts, c) > 0);
  return (
    <div className="scroll"><table className="counts">
      <thead><tr><th scope="col">File</th>{used.map(([c, w]) => <th key={c} scope="col" className="n">{w}</th>)}</tr></thead>
      <tbody>{counts.map((f) => <tr key={f.file}><th scope="row">{title(f.file)}</th>{used.map(([c]) => <td key={c} className={`n ${f[c] === 0 ? "zero" : c === "refused" ? "owes" : ""}`}>{count(f[c])}</td>)}</tr>)}</tbody>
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
    <Panel title="Rows to look at" aside={<a href={`/v1/imports/${i.id}/problems.csv`} download>Download as a spreadsheet</a>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
        <ul className="problems">{rows.map((p) => <li key={p.id} className={p.severity}><Icon name={p.severity === "refused" ? "stop" : "info"} /><div><p>{p.message}</p><p className="sub">{p.severity === "refused" ? "Refused" : "Loaded, worth knowing"}. {p.their_file ?? (p.file.includes(".") ? p.file : `${p.file}.csv`)}{(p.their_line ?? p.line) != null && `, line ${count(p.their_line ?? p.line!)}`}{p.old_id && <>, <span className="code">{p.old_id}</span></>}</p></div></li>)}</ul>
      )}
      {q.hasNextPage && <div className="more"><Button busy={q.isFetchingNextPage} onClick={() => q.fetchNextPage()}>Show more</Button></div>}
    </Panel>
  );
}
