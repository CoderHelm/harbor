import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { useToday } from "../../club";
import { count, difference, many, money, month } from "../../format";
import { Button, Choose, Dialog, Failed, Field, List, Loading, More, Now, Problem, Section, Sum, TextButton } from "../../ui";
import { addMonths } from "../../ui/dates";
import { Actions } from "./actions";
import { failure, type Move, other, useDo, viewOf } from "./use";
import { Why } from "./why";

type Proof = Schemas["BillingProof"];
type Cause = Schemas["Cause"];

/** A price or a rate is explained once. Who is in the other groups changes, so those are looked at every month. */
const lasting = (c: Cause) => c.key.startsWith("plan:") || ["tax", "rounding"].includes(c.key);

/** Months the current system billed, beside what Harbor works out for the same month. */
export function Billing({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "proofs"], queryFn: () => ask(api.GET("/v1/moves/{id}/proofs", { params: { path: { id: m.id } } })) });
  const [adding, setAdding] = useState(false);
  const [shown, setShown] = useState<string>();
  const [about, setAbout] = useState<Cause>();
  const now = q.data?.find((p) => p.id === shown) ?? q.data?.[0];
  const say = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/reasons", { params: { path: { id: m.id } }, headers: key, body: { about: "billing", key: lasting(about!) ? about!.key : `${about!.key} ${now!.month}`, reason } })), () => setAbout(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const gate = m.gates.find((g) => g.key === "billing");
  return (
    <>
      <Actions><Button kind="main" disabled={!m.club_id} onClick={() => setAdding(true)}>Compare a month</Button></Actions>
      <p className="lead">{gate?.evidence ?? "Two months in a row have to match, or be explained."} Harbor works each month out and bills nobody.</p>
      {q.data.length > 0 && (
        <Section title="Months compared">
          <List
            headed label="Months compared" first="Month" rows={q.data} id={(p) => p.id} name={(p) => month(p.month, true)} sub={(p) => p.file_name} open={(p) => setShown(p.id)} current={now?.id}
            columns={[
              { name: "Payers the same", right: true, cell: (p) => count(p.sums.same) },
              { name: "Payers who differ", right: true, cell: (p) => count(p.sums.differ) },
              { name: "Your system", right: true, cell: (p) => money(p.sums.there_minor, p.sums.currency) },
              { name: "Harbor", right: true, cell: (p) => money(p.sums.here_minor, p.sums.currency) },
              { name: "Status", phone: true, right: true, cell: (p) => (p.explained ? (p.sums.differ ? "Explained" : "Matches") : <Problem>Open</Problem>) },
            ]}
          />
        </Section>
      )}
      {now && <Causes key={now.id} proof={now} onSay={setAbout} />}
      <Payers move={m} />
      {adding && <NewProof move={m} onClose={() => setAdding(false)} onMade={setShown} />}
      {about && (
        <Why title="Explain this difference" hint={`For somebody who reads it in a year. It counts for everyone in the group${lasting(about) ? ", and for other months too" : ", for this month"}.`} does="Explain" busy={say.isPending} error={say.error} onClose={() => setAbout(undefined)} onSay={(r) => say.mutate(r)}>
          <p>{about.title}: {many(about.payers.length, "payer")}, {money(about.there_minor, now?.sums.currency ?? "USD")} there and {money(about.here_minor, now?.sums.currency ?? "USD")} in Harbor.</p>
          <p>A reason is not a correction. From the switch on they are billed what Harbor says.</p>
        </Why>
      )}
    </>
  );
}

function Causes({ proof: p, onSay }: { proof: Proof; onSay: (c: Cause) => void }) {
  const cur = p.sums.currency;
  if (!p.causes.length) return <Now title={`${month(p.month, true)} is the same to the last cent`}><p>{many(p.sums.same, "payer")}, {money(p.sums.here_minor, cur)}.</p></Now>;
  return (
    <div className="differ">
      {p.causes.map((c) => (
        <Section key={c.key} title={`${c.title}: ${count(c.payers.length)}`} aside={<TextButton onClick={() => onSay(c)}>{c.reason ? "Change the reason" : "Add explanation"}<span className="hidden"> {c.title}</span></TextButton>}>
          <p>{c.advice}</p>
          {c.reason && <p>Explained by {c.reason_by}: {c.reason}</p>}
          <Differing cause={c} currency={cur} />
        </Section>
      ))}
    </div>
  );
}

function Differing({ cause: c, currency }: { cause: Cause; currency: string }) {
  const [most, setMost] = useState(5);
  return (
    <>
      <List
        headed label={c.title} first="Payer" rows={c.payers.slice(0, most)} id={(d) => d.key} name={(d) => d.payer} to={c.payers.every((d) => d.person_id) ? (d) => `/members/${d.person_id}` : undefined} sub={(d) => d.lines.length > 0 && `Line ${d.lines.join(", ")}`}
        columns={[
          { name: "Your system", right: true, cell: (d) => money(d.there_minor, currency) },
          { name: "Harbor", right: true, cell: (d) => money(d.here_minor, currency) },
          { name: "More or less in Harbor", right: true, phone: true, cell: (d) => difference(d.here_minor - d.there_minor, currency) },
        ]}
      />
      {c.payers.length > most && <More busy={false} load={() => setMost(most + 100)} />}
    </>
  );
}

function NewProof({ move: m, onClose, onMade }: { move: Move; onClose: () => void; onMade: (id: string) => void }) {
  const [file, setFile] = useState<File>();
  const add = useDo((body: Schemas["NewProof"], key) => ask(api.POST("/v1/moves/{id}/proofs", { params: { path: { id: m.id } }, headers: key, body })), (made) => { onMade(made.id); onClose(); });
  const first = `${useToday(m.club_id ?? "").slice(0, 7)}-01`;
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    if (!file) return;
    const text = (name: string) => String(f.get(name) ?? "").trim() || null;
    add.mutate({ month: String(f.get("month")), file_name: file.name, csv: await file.text(), payer_column: text("payer"), amount_column: text("amount") });
  };
  const at = (field: string) => failure(add.error, field);
  return (
    <Dialog title="Compare a month" onClose={onClose}>
      <form onSubmit={submit}>
        <Choose label="Month" name="month" defaultValue={first}>{Array.from({ length: 13 }, (_, n) => addMonths(first, -n)).map((d) => <option key={d} value={d}>{month(d, true)}</option>)}</Choose>
        <Field label="What your current system billed" type="file" accept=".csv,text/csv" required onChange={(e) => setFile(e.target.files?.[0])} hint="A CSV with one row for each payer: the member number and the amount." error={at("csv")} />
        <details><summary>Name the columns yourself</summary><div className="two"><Field label="Payer" name="payer" optional error={at("payer_column")} /><Field label="Amount" name="amount" optional error={at("amount_column")} /></div></details>
        {other(add.error, "csv", "payer_column", "amount_column") !== undefined && <Failed error={add.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending} disabled={!file}>Compare</Button></div>
      </form>
    </Dialog>
  );
}

/** Whether Harbor could charge each payer, by name. */
function Payers({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "payers"], queryFn: () => ask(api.GET("/v1/moves/{id}/payers", { params: { path: { id: m.id } } })), enabled: Boolean(m.club_id) });
  const [most, setMost] = useState(10);
  const [about, setAbout] = useState<Schemas["PayerReady"]>();
  const say = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/reasons", { params: { path: { id: m.id } }, headers: key, body: { about: "payer", key: about!.id, reason } })), () => setAbout(undefined));
  if (!m.club_id) return null;
  const all = q.data ?? [], excused = all.filter((p) => p.reason), invoiced = all.filter((p) => !p.reason && p.state === "invoice"), open = all.filter((p) => !p.reason && !["matched", "invoice"].includes(p.state));
  const words: Record<string, string> = { unproven: "Not checked with the payment provider", missing: "No way to pay", matched: "Matched", invoice: "By invoice" };
  const rows = [...open, ...excused, ...invoiced];
  const lost = open.filter((p) => p.state === "missing").length, unsaid = all.filter((p) => p.no_last_day.length), [more, setMore] = useState(10);
  return (
    <>
      <Section title="Payment methods">
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : (
          <Sum lines={[["Matched with the payment provider", count(q.data.length - rows.length)], ["By invoice", count(invoiced.length)], ["Exempt, each by name", count(excused.length)], ["To settle", open.length ? <Problem>{count(open.length)}</Problem> : "0"]]} total={["People who pay", count(q.data.length)]} />
        )}
      </Section>
      {unsaid.length > 0 && (
        <Section title="Who has no last billed day">
          <p>Nobody has said how far these are paid. Add the day in your current system and send the files again. After the switch Harbor asks about each that is left, and charges nobody here until all have an answer.</p>
          <List
            label="Who has no last billed day" first="Payer" rows={unsaid.slice(0, more)} id={(p) => p.id} name={(p) => (p.person_id ? <Link to={`/members/${p.person_id}`}>{p.name}</Link> : p.name)}
            columns={[{ name: "Plan", phone: true, wraps: true, cell: (p) => p.no_last_day.join(", ") }]}
          />
          {unsaid.length > more && <More busy={false} load={() => setMore(more + 100)} />}
        </Section>
      )}
      {rows.length > 0 && (
        <Section title="Unmatched payers">
          {lost > 0 && <p>{many(lost, "payer")} {lost === 1 ? "has" : "have"} no way to pay. The payment references from your payment provider settle most of them at once. <Link className="link" to={viewOf(m.id, "collect")}>Ask for the references</Link></p>}
          <List
            label="Unmatched payers" first="Payer" rows={rows.slice(0, most)} id={(p) => p.id} name={(p) => (p.person_id ? <Link to={`/members/${p.person_id}`}>{p.name}</Link> : p.name)} sub={(p) => p.label}
            columns={[
              { name: "Status", phone: true, wraps: true, cell: (p) => (p.reason ? <>Exempt<small>{p.reason}, {p.reason_by}</small></> : p.state === "invoice" ? words.invoice : (
                <>
                  <Problem>{words[p.state] ?? p.state}</Problem>
                  <span className="line in-a-row">
                    {p.person_id && <Link className="link" to={`/members/${p.person_id}/payments`}>{p.state === "missing" ? "Add a way to pay" : "See how they pay"}<span className="hidden"> for {p.name}</span></Link>}
                    {!p.person_id && p.state === "missing" && <span>Ask them for a bank account or send invoices.</span>}
                    <TextButton onClick={() => setAbout(p)}>Exempt from needing a card<span className="hidden"> {p.name}</span></TextButton>
                  </span>
                </>
              )) },
            ]}
          />
          {rows.length > most && <More busy={false} load={() => setMost(most + 100)} />}
        </Section>
      )}
      {about && <Why title={`${about.name} needs no card`} hint="Such as: pays by invoice, or pays at the desk." does="Exempt" busy={say.isPending} error={say.error} onClose={() => setAbout(undefined)} onSay={(r) => say.mutate(r)} />}
    </>
  );
}
