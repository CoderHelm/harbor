import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { count, date, dayOf, many } from "../../format";
import { Button, Dialog, Failed, Field, Loading, Problem, Section, Tick, toast } from "../../ui";
import { useChange } from "../desk/common";
import { KeepRules } from "../desk/papers";

type Period = Schemas["Period"];
const months = (n: number) => (n % 12 === 0 && n ? many(n / 12, "year") : many(n, "month"));

/** Nothing is deleted automatically until a person has chosen it here. */
export function Periods() {
  const all = useQuery({ queryKey: ["periods"], queryFn: () => ask(api.GET("/v1/privacy/periods")) });
  const [on, setOn] = useState<Period>();
  return (
    <>
      <Section title="How long records are kept">
        <p className="quiet">Nothing is deleted automatically until you switch it on. The suggestions are not legal advice. Ask your lawyer and your accountant what applies to your club.</p>
        {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={8} /> : (
          <ul className="lines">{all.data.map((p) => (
            <li key={p.kind}><span><strong>{p.title}</strong><small>{p.months == null ? <Problem>Not chosen yet</Problem> : `${months(p.months)}. ${p.by_itself ? "Then deleted automatically" : "Not deleted automatically"}`}</small>{p.last_ran_at && <small>{`Last deleted on ${date(dayOf(p.last_ran_at))}: ${count(p.last_went ?? 0)}`}</small>}</span><Button small aria-label={`${p.months == null ? "Choose" : "Change"}: ${p.title}`} onClick={() => setOn(p)}>{p.months == null ? "Choose" : "Change"}</Button></li>
          ))}</ul>
        )}
      </Section>
      <KeepRules />
      {on && <ChoosePeriod key={on.kind} of={on} onClose={() => setOn(undefined)} />}
    </>
  );
}

function ChoosePeriod({ of: p, onClose }: { of: Period; onClose: () => void }) {
  const [text, setText] = useState(String(p.months ?? p.proposal ?? ""));
  const [auto, setAuto] = useState(p.by_itself);
  const [seen, setSeen] = useState(false);
  const n = /^\d{1,4}$/.test(text.trim()) ? Number(text) : undefined;
  const look = useQuery({ queryKey: ["period-preview", p.kind, n], enabled: n !== undefined, queryFn: () => ask(api.GET("/v1/privacy/periods/{kind}/preview", { params: { path: { kind: p.kind }, query: { months: n! } } })) });
  const rows = look.data?.rows;
  const save = useChange((_: void, key) => sure(() => api.PUT("/v1/privacy/periods/{kind}", { params: { path: { kind: p.kind }, header: { "If-Match": `"${p.version}"` } }, headers: key, body: { months: n!, by_itself: auto, seen_rows: rows } })), { fresh: ["periods", "period-preview", "processing-record"], done: () => { toast("Changes saved."); onClose(); } });
  return (
    <Dialog title={p.title} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (n !== undefined && (!auto || seen || !rows)) save.go(); }} noValidate>
        <p>{p.then}</p>
        <Field label="Keep for how many months" inputMode="numeric" autoComplete="off" value={text} onChange={(e) => { setText(e.target.value); setSeen(false); }} hint={p.proposal ? `Suggestion: ${months(p.proposal)}. ${p.ask}` : p.ask} error={save.wrong("months")} />
        <Tick label="Delete automatically after that" checked={auto} onChange={(e) => { setAuto(e.target.checked); setSeen(false); }} />
        {look.error ? <Failed error={look.error} again={() => look.refetch()} /> : look.data && <p role="status">{rows ? `${count(rows)} would be deleted today, from before ${date(look.data.before)}.` : "Nothing would be deleted today."}</p>}
        {auto && Boolean(rows) && <Tick label={`Delete these ${count(rows!)} within a day. They cannot be restored`} checked={seen} onChange={(e) => setSeen(e.target.checked)} />}
        {save.error && !save.wrong("months") && <Failed error={save.error} again={() => { save.clear(); look.refetch(); }} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy} disabled={n === undefined || !look.data || (auto && Boolean(rows) && !seen)}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
