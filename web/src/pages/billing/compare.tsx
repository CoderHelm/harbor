import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClock } from "../../club";
import { count, many, money } from "../../format";
import { Button, Dialog, Failed, Field, List, Loading, Problem, Section, Sum, Tick } from "../../ui";
import { signed, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Run = Schemas["BillingRun"];
const kinds: Record<string, string> = { different: "Different", only_here: "Only in Harbor", only_there: "Only in the file", not_found: "Not found in Harbor" };

/** The file of another system, held against what Harbor worked out. */
export function Comparisons({ run: r }: { run: Run }) {
  const [asking, setAsking] = useState(false), writes = useCan(r.club_id)("billing.write"), at = useClock();
  const [shown, setShown] = useState("");
  const q = useQuery({ queryKey: ["billing", "comparisons", r.id], queryFn: () => ask(api.GET("/v1/billing/runs/{id}/comparisons", { params: { path: { id: r.id } } })) });
  const last = q.data?.[0], d = last?.result;
  const rows = (d?.differences ?? []).filter((x) => !shown || x.kind === shown);
  const kindsHere = Object.keys(kinds).filter((k) => d?.differences.some((x) => x.kind === k));
  return (
    <Section title="Compared with the other system" aside={writes && d && <button type="button" className="link" onClick={() => setAsking(true)}>Try another file</button>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : !last || !d ? (
        <div><p className="quiet">Export the same month's bills from the other system as a CSV file, with a payer and an amount on each row.</p>{writes && <p className="part"><Button kind="main" onClick={() => setAsking(true)}>Choose the file</Button></p>}<WhoCan to="compare it with a file" needs={["billing.write"]} club={r.club_id} /></div>
      ) : (
        <>
          <div className="half"><Sum lines={[["The other system", money(d.there_minor, r.currency)], [`Difference, from ${many(d.differences.length, "payer")}`, signed(d.here_minor - d.there_minor, r.currency)]]} total={["Harbor", money(d.here_minor, r.currency)]} /></div>
          <p className="quiet">{last.file_name}, {at.moment(last.created_at, r.club_id)}. {many(d.same, "payer")} the same to the cent{d.with_tax ? ", with tax" : ", before tax"}.</p>
          {d.differences.length > 0 && (
            <>
              <div className="search part"><select aria-label="Kind of difference" value={shown} onChange={(e) => setShown(e.target.value)}><option value="">Every difference</option>{kindsHere.map((k) => <option key={k} value={k}>{kinds[k]}</option>)}</select></div>
              <List label="Differences" first="Payer" rows={rows.slice(0, 200)} id={(x) => `${x.account_id ?? ""}${x.written ?? ""}${x.lines.join()}`} name={(x) => (x.person_id ? <Link to={`/members/${x.person_id}/payments`}>{x.payer}</Link> : x.payer ?? x.written ?? "Unknown")} sub={(x) => x.made_of.join(", ") || (x.lines.length ? `Line ${x.lines.join(", ")} of the file` : null)} columns={[
                { name: "What", cell: (x) => <><Problem>{kinds[x.kind] ?? x.kind}</Problem>{x.why && <small>{x.why}</small>}</> },
                { name: "Harbor", right: true, cell: (x) => money(x.here_minor, r.currency) },
                { name: "The file", right: true, cell: (x) => money(x.there_minor, r.currency) },
                { name: "Difference", right: true, phone: true, cell: (x) => signed(x.here_minor - x.there_minor, r.currency) },
              ]} />
              {rows.length > 200 && <p className="quiet">The largest 200 of {count(rows.length)}.</p>}
            </>
          )}
        </>
      )}
      {asking && <Choose run={r} onClose={() => setAsking(false)} />}
    </Section>
  );
}

function Choose({ run: r, onClose }: { run: Run; onClose: () => void }) {
  const [file, setFile] = useState<File>();
  const [tax, setTax] = useState(false);
  const send = useDo(async (body: { payer_column: string | null; amount_column: string | null }, key) => ask(api.POST("/v1/billing/runs/{id}/comparisons", { params: { path: { id: r.id } }, headers: key, body: { ...body, file_name: file!.name, csv: await file!.text(), with_tax: tax } })), onClose);
  const names = ["payer_column", "amount_column"];
  // Asked for only once Harbor could not find them by itself.
  const columns = names.some((n) => wrong(send.error, n)) || send.variables?.payer_column || send.variables?.amount_column;
  return (
    <Dialog title="Compare with a file" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (send.isPending || !file) return; const f = new FormData(e.currentTarget); const get = (n: string) => String(f.get(n) ?? "").trim() || null; send.mutate({ payer_column: get("payer_column"), amount_column: get("amount_column") }); }}>
        <Field label="CSV file" type="file" accept=".csv,text/csv" onChange={(e) => setFile(e.target.files?.[0])} hint="Several rows for one payer are added up." />
        {columns && <div className="two"><Field label="Column with the payer" name="payer_column" error={wrong(send.error, "payer_column")} /><Field label="Column with the amount" name="amount_column" error={wrong(send.error, "amount_column")} /></div>}
        <Tick label="The amounts in the file include tax" checked={tax} onChange={(e) => setTax(e.target.checked)} />
        <Wrong error={send.error} fields={names} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending} disabled={!file}>Compare</Button></footer>
      </form>
    </Dialog>
  );
}
