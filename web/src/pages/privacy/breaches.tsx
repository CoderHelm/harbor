import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { count, many, moment } from "../../format";
import { Area, Button, Choose, Dialog, Empty, Facts, Failed, Field, List, Loading, Problem, Section, SidePanel, TextButton, Tick, toast } from "../../ui";
import { save as download, useChange } from "../desk/common";

type Breach = Schemas["Breach"];
const risks: Record<string, string> = { none: "No risk", some: "Risk", high: "High risk" };
const fresh = ["breaches", "breach-people"];
/** What an input for a date and a time holds, in the time of this device. */
const local = (at?: string | null) => (at ? new Date(new Date(at).getTime() - new Date(at).getTimezoneOffset() * 60_000).toISOString().slice(0, 16) : "");
const stateOf = (b: Breach) => (b.closed_at ? "Closed" : b.authority_told_at ? "Authority informed" : b.late ? <Problem>72 hours have passed</Problem> : `Inform by ${moment(b.tell_by)}`);

export function Breaches() {
  const all = useQuery({ queryKey: ["breaches"], queryFn: () => ask(api.GET("/v1/breaches")) });
  const [open, setOpen] = useState<string>();
  const [adding, setAdding] = useState(false);
  const one = all.data?.find((b) => b.id === open);
  return (
    <Section title="Data breaches" aside={<TextButton onClick={() => setAdding(true)}>Add a breach</TextButton>}>
      <p className="quiet">Record every breach here, small ones too. Unless there is no risk for the people concerned, the authority has to know within 72 hours of the club becoming aware. Harbor does not detect breaches and does not contact the authority.</p>
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={3} /> : !all.data.length ? <Empty title="No breaches recorded" /> : (
        <List label="Data breaches" rows={all.data} id={(b) => b.id} name={(b) => b.name} open={(b) => setOpen(b.id)} current={open} columns={[
          { name: "Known since", cell: (b) => moment(b.known_at) }, { name: "Risk", cell: (b) => (b.risk ? risks[b.risk] : "Not assessed") }, { name: "Status", phone: true, wraps: true, cell: stateOf },
        ]} />
      )}
      {adding && <Write onClose={() => setAdding(false)} />}
      {one && <One key={`${one.id} ${one.version}`} of={one} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

function One({ of: b, onClose }: { of: Breach; onClose: () => void }) {
  const [editing, setEditing] = useState(false);
  return (
    <SidePanel title={b.name} about={stateOf(b)} onClose={onClose}>
      <Facts rows={[
        ["What happened", <span key="w" className="said">{b.what}</span>], ["Known since", moment(b.known_at)], ["Started", b.began_at && moment(b.began_at)], ["Ended", b.ended_at && moment(b.ended_at)], ["Account", b.account],
        ["People concerned", b.people != null && count(b.people)], ["Effects", b.effects && <span key="e" className="said">{b.effects}</span>], ["Measures", b.measures && <span key="m" className="said">{b.measures}</span>],
        ["Risk", b.risk ? risks[b.risk] : "Not assessed"], ["Authority informed", b.authority_told_at && moment(b.authority_told_at)], ["Reason for the delay", b.late_why], ["People informed", b.people_told_at && moment(b.people_told_at)],
      ]} />
      <div className="actions after-facts"><Button kind="main" onClick={() => setEditing(true)}>Edit details</Button></div>
      {b.began_at ? <People of={b} /> : <Section title="People concerned"><p className="quiet">Enter when it started, and Harbor lists the people whose records were changed or exported, or whose papers or health answers were opened.</p></Section>}
      {editing && <Write of={b} onClose={() => setEditing(false)} />}
    </SidePanel>
  );
}

function People({ of: b }: { of: Breach }) {
  const q = useQuery({ queryKey: ["breach-people", b.id, b.version], queryFn: () => ask(api.GET("/v1/breaches/{id}/people", { params: { path: { id: b.id } } })) });
  const file = useChange((_: void) => sure(() => api.GET("/v1/breaches/{id}/people.csv", { params: { path: { id: b.id } }, parseAs: "blob" })), { done: (blob) => download(blob as unknown as Blob, "people-to-tell.csv") });
  return (
    <Section title="People concerned" aside={q.data && q.data.count > 0 && <TextButton disabled={file.busy} onClick={() => file.go()}>Download with contacts</TextButton>}>
      {file.error && <Failed error={file.error} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : (
        <>
          <p>{`${many(q.data.count, "person", "people")} in the activity log${b.account ? ` for ${b.account}` : ""}. ${many(q.data.sign_ins, "sign-in")} in that time.`}</p>
          {q.data.whole_exports > 0 && <p><Problem>{`${many(q.data.whole_exports, "file")} with everyone in Harbor ${q.data.whole_exports === 1 ? "was" : "were"} made in that time. Count all people as concerned.`}</Problem></p>}
          <p className="hint">The log records changes, opened papers, health answers and exports. It does not record lists or pages that were only viewed.</p>
          <ul className="lines">{q.data.people.map((p) => <li key={p.person_id}><span><Link className="link" to={`/members/${p.person_id}`}>{p.name}</Link><small>{p.first_at === p.last_at ? moment(p.first_at) : `${moment(p.first_at)} to ${moment(p.last_at)}`}</small></span></li>)}</ul>
          {q.data.count > q.data.people.length && <p className="quiet">The first {q.data.people.length}. The download has all of them.</p>}
        </>
      )}
    </Section>
  );
}

function Write({ of: b, onClose }: { of?: Breach; onClose: () => void }) {
  const staff = useQuery({ queryKey: ["staff"], queryFn: () => ask(api.GET("/v1/staff")), retry: false });
  const keys = useQuery({ queryKey: ["keys"], queryFn: () => ask(api.GET("/v1/keys")), retry: false });
  const save = useChange((body: Schemas["BreachFields"], key) => ask(b ? api.PUT("/v1/breaches/{id}", { params: { path: { id: b.id }, header: { "If-Match": `"${b.version}"` } }, headers: key, body }) : api.POST("/v1/breaches", { headers: key, body })), { fresh, done: () => { toast(b ? "Changes saved." : "Breach recorded."); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim() || undefined, at = (n: string) => { const v = get(n); return v && new Date(v).toISOString(); };
    save.go({
      name: get("name") ?? "", what: get("what") ?? "", known_at: at("known_at") ?? new Date().toISOString(), began_at: at("began_at"), ended_at: at("ended_at"), account_id: get("account_id") ?? (staff.data || keys.data ? undefined : b?.account_id),
      people: get("people") === undefined ? undefined : Number(get("people")), effects: get("effects"), measures: get("measures"), risk: get("risk"), authority_told_at: at("authority_told_at"), late_why: get("late_why"), people_told_at: at("people_told_at"), closed: form.has("closed"),
    });
  };
  const time = (label: string, name: keyof Breach & string, value?: string | null, hint?: string, optional = true) => <Field label={label} optional={optional} type="datetime-local" name={name} defaultValue={local(value)} hint={hint} error={save.wrong(name)} />;
  const fields = ["name", "what", "known_at", "began_at", "ended_at", "account_id", "people", "effects", "measures", "risk", "authority_told_at", "late_why", "people_told_at"];
  return (
    <Dialog title={b ? "Edit the breach" : "Add a breach"} wide onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Field label="Name" name="name" defaultValue={b?.name} hint="Such as Lost laptop. No names of people" error={save.wrong("name")} autoComplete="off" />
        <Area label="What happened" name="what" defaultValue={b?.what} error={save.wrong("what")} />
        {time("Known since", "known_at", b?.known_at ?? new Date().toISOString(), "When the club became aware. The 72 hours count from here", false)}
        <div className="two">{time("Started", "began_at", b?.began_at)}{time("Ended", "ended_at", b?.ended_at)}</div>
        <Choose label="Account or key" optional name="account_id" defaultValue={b?.account_id ?? ""} hint="Harbor then lists only what this account did" error={save.wrong("account_id")}>
          <option value="">All</option>
          {staff.data?.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          {keys.data?.map((k) => <option key={k.id} value={k.id}>{`Key: ${k.name}`}</option>)}
        </Choose>
        {b && <>
          <Field label="Number of people" optional name="people" inputMode="numeric" defaultValue={b.people ?? ""} error={save.wrong("people")} autoComplete="off" />
          <Area label="Effects for them" optional name="effects" defaultValue={b.effects ?? ""} error={save.wrong("effects")} />
          <Area label="Measures taken" optional name="measures" defaultValue={b.measures ?? ""} error={save.wrong("measures")} />
          <Choose label="Risk for them" name="risk" defaultValue={b.risk ?? ""} hint="With any risk, inform the authority. With a high risk, inform the people too" error={save.wrong("risk")}><option value="">Not assessed</option>{Object.entries(risks).map(([k, w]) => <option key={k} value={k}>{w}</option>)}</Choose>
          {time("Authority informed", "authority_told_at", b.authority_told_at)}
          <Area label="Reason for the delay" optional name="late_why" defaultValue={b.late_why ?? ""} hint="Needed after 72 hours" error={save.wrong("late_why")} />
          {time("People informed", "people_told_at", b.people_told_at)}
          <Tick label="Close this record" name="closed" defaultChecked={Boolean(b.closed_at)} />
        </>}
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>{b ? "Save changes" : "Add breach"}</Button></footer>
      </form>
    </Dialog>
  );
}
