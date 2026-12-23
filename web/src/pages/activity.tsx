import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type FormEvent, useEffect, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { local, many, moment, today } from "../format";
import { may, useSession } from "../session";
import { Button, DateField, Empty, Failed, Filters, Now, Page, PersonField, TextButton } from "../ui";
import { addDays } from "../ui/dates";
import { type Find, History, useClock } from "./history";

const words = ["person_id", "subject_type", "subject_id", "by", "what", "club_id", "from", "to"] as const;
const sums = ["at_least_minor", "at_most_minor"] as const;
type Name = { id: string; name: string };
const spansOf = (now: string) => {
  const last = (days: number) => ({ from: addDays(now, 1 - days), to: now });
  return [["today", "Today", last(1)], ["yesterday", "Yesterday", { from: addDays(now, -1), to: addDays(now, -1) }], ["week", "Last 7 days", last(7)], ["month", "Last 30 days", last(30)]] as const;
};

/** Everything that was done, with a question at the top. What was understood of it stands in the filters. */
export function Activity() {
  const [params, setParams] = useSearchParams();
  const { id: here } = useClub();
  const time_zone = useClock();
  const asked = params.get("q") ?? "";
  const find: Find = {};
  for (const k of words) { const v = params.get(k); if (v) find[k] = v; }
  for (const k of sums) { const v = params.get(k); if (v) find[k] = Number(v); }
  if (!params.has("club_id") && here) find.club_id = here;
  const answer = useQuery({ queryKey: ["audit", "ask", asked, time_zone], queryFn: () => ask(api.GET("/v1/audit-log/ask", { params: { query: { q: asked, time_zone } } })), enabled: asked !== "" });

  // What was understood goes into the address, where the filters read it and anyone can change it.
  const got = answer.data;
  useEffect(() => {
    if (!got || params.has("read")) return;
    const next = new URLSearchParams({ q: asked, read: "1" });
    for (const k of [...words, ...sums]) { const v = got.find[k]; if (v !== null && v !== undefined) next.set(k, String(v)); }
    // The answer is from every club when the question names none, so the lines below it are too.
    if (!got.find.club_id) next.set("club_id", "");
    setParams(next, { replace: true });
  }, [got, asked, params, setParams]);

  /** Another filter by hand. The answer in words was for the question as it was. */
  const change = (to: Partial<Record<keyof Find, string | null>>) => {
    const next = new URLSearchParams(params);
    next.delete("q");
    next.delete("read");
    for (const [k, v] of Object.entries(to)) if (v || k === "club_id") next.set(k, v ?? ""); else next.delete(k);
    setParams(next);
  };
  return (
    <Page title="Activity" about="Who did what, and when. Nobody can change or delete it." actions={<a className="button" href={file({ ...find, time_zone })} download>Download these lines</a>}>
      <Gaps />
      <Question key={asked} asked={asked} busy={answer.isFetching} ask={(q) => setParams(q ? { q } : {})} />
      {answer.error ? <Failed error={answer.error} /> : got && <Answer got={got} choose={change} />}
      <Narrow find={find} about={got?.shown.find((s) => s.field === "about")?.label} change={change} />
      {asked && !params.has("read") ? null : <History days find={find} empty={<Empty title="Nothing was found" action={params.size > 0 && <Button onClick={() => setParams({})}>Show everything</Button>} />} />}
    </Page>
  );
}

/** Harbor writes down every change. When one slipped through, whoever looks after Harbor is told until it is a month old. */
export function Gaps() {
  const on = may(useSession().data, ["settings.manage"]);
  const q = useQuery({ queryKey: ["audit", "gaps"], queryFn: () => ask(api.GET("/v1/audit-log/gaps")), enabled: on });
  if (!q.data?.length) return null;
  return (
    <Now problem title="Some changes were not written down">
      <p>Harbor made these changes and left no line about what they were. Tell whoever looks after Harbor, or report it at the project's page.</p>
      <ul>{q.data.map((g) => <li key={g.route}>{g.route}: {many(g.times, "time")}, last {moment(g.last_at)}</li>)}</ul>
    </Now>
  );
}

function Question({ asked, busy, ask }: { asked: string; busy: boolean; ask: (question: string) => void }) {
  const [text, setText] = useState(asked);
  const send = (e: FormEvent) => { e.preventDefault(); ask(text.trim()); };
  return (
    <form className="ask" role="search" onSubmit={send}>
      <input type="search" aria-label="Ask who did something" placeholder="Who cancelled Wren Holt's membership?" maxLength={300} value={text} onChange={(e) => setText(e.target.value)} autoComplete="off" spellCheck={false} />
      <Button type="submit" kind="main" busy={busy}>Ask</Button>
    </form>
  );
}

function Answer({ got, choose }: { got: Schemas["AuditAnswer"]; choose: (to: Partial<Record<keyof Find, string | null>>) => void }) {
  const pick = (c: Schemas["AuditChoiceOf"]) => choose(c.field === "person_id" || c.field === "by" ? { [c.field]: c.value } : { subject_type: c.field, subject_id: c.value });
  if (!got.answer && !got.missed.length && !got.unsure.length) return null;
  return (
    <div className="answer" role="status" aria-label="Answer">
      {got.answer && <h2>{local(got.answer).replace(/ (?=\d)/g, "\u00a0")}</h2>}
      {got.missed.length > 0 && <p className="quiet">Not understood: {got.missed.map((w) => `“${w}”`).join(", ")}.</p>}
      {got.unsure.map((u) => <div key={u.word}><p>Who is “{u.word}”?</p><div className="links">{u.choices.map((c) => <TextButton key={c.value} onClick={() => pick(c)}>{c.label}</TextButton>)}</div></div>)}
    </div>
  );
}

function Narrow({ find, about, change }: { find: Find; about?: string; change: (to: Partial<Record<keyof Find, string | null>>) => void }) {
  const choices = useQuery({ queryKey: ["audit-filters"], queryFn: () => ask(api.GET("/v1/audit-log/filters")), staleTime: 300_000, placeholderData: keepPreviousData }).data;
  const people = may(useSession().data, ["people.read"]);
  const [whom, setWhom] = useState<Name | null>(null);
  const [other, setOther] = useState(false);
  const spans = spansOf(today(useClock()));
  const id = find.person_id ?? find.subject_id;
  // A name comes with the choice or with the answer, and for a link from elsewhere the lines say it.
  const chosen = id ? { id, name: (whom?.id === id && whom.name) || about || "Chosen on another page" } : null;
  const span = spans.find(([, , s]) => s.from === find.from && s.to === find.to)?.[0] ?? (find.from || find.to || other ? "other" : "");
  const options = (all?: Schemas["AuditChoice"][], value?: string | null) => <>{all?.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}{value && !all?.some((c) => c.value === value) && <option value={value}>{value.replaceAll(" ", ", ")}</option>}</>;
  return (
    <Filters>
      <select aria-label="Who" value={find.by ?? ""} onChange={(e) => change({ by: e.target.value })}><option value="">By anyone</option>{find.by && choices && !choices.by.some((c) => c.value === find.by) ? <option value={find.by}>A member</option> : options(choices?.by)}</select>
      {people && <PersonField label="To whom" quiet="To anyone" value={chosen} onChange={(p) => { setWhom(p); change({ person_id: p?.id ?? null, subject_type: null, subject_id: null }); }} />}
      <select aria-label="What" value={find.what ?? ""} onChange={(e) => change({ what: e.target.value })}><option value="">Anything done</option>{options(choices?.what, find.what)}</select>
      <select aria-label="Club" value={find.club_id ?? ""} onChange={(e) => change({ club_id: e.target.value })}><option value="">Any club</option>{options(choices?.clubs)}</select>
      <select aria-label="When" value={span} onChange={(e) => { const s = spans.find(([k]) => k === e.target.value); setOther(e.target.value === "other"); if (e.target.value !== "other") change({ from: s?.[2].from ?? null, to: s?.[2].to ?? null }); }}>
        <option value="">Any time</option>{spans.map(([k, name]) => <option key={k} value={k}>{name}</option>)}<option value="other">Other days</option>
      </select>
      {span === "other" && <DateField label="First day" quiet="First day" value={find.from ?? null} max={find.to ?? undefined} onChange={(d) => change({ from: d })} />}
      {span === "other" && <DateField label="Last day" quiet="Last day" value={find.to ?? null} min={find.from ?? undefined} onChange={(d) => change({ to: d })} />}
    </Filters>
  );
}

/** Where the same lines are as a file. */
const file = (find: Find) => `/v1/audit-log.csv?${new URLSearchParams(Object.entries(find).filter(([, v]) => v !== undefined && v !== "").map(([k, v]) => [k, String(v)]))}`;
