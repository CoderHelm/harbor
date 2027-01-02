import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useEffect, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { useFile } from "../file";
import { local, many, money } from "../format";
import { among, type Find as Finds, find as finder } from "../lists";
import { everywhere, may, useSession } from "../session";
import { Button, Conditions, Empty, Failed, type FilterField, Now, Page, TextButton, Tick } from "../ui";
import { type Find, Log, useListClock } from "./log";

const words = ["person_id", "subject_id", "by", "what", "club_id", "from", "to"] as const;
const sums = ["at_least_minor", "at_most_minor"] as const;
/** What each condition of the row above the list is called in the address. */
const conditions: Record<string, keyof Find> = { "from:from": "from", "from:to": "to", "amount:over": "at_least_minor", "amount:under": "at_most_minor" };
const people = finder("people");

/** Everything that was done, with a question at the top. What was understood of it stands in the filters. */
export function Activity() {
  const [params, setParams] = useSearchParams();
  const session = useSession().data;
  const asked = params.get("q") ?? "", signIns = params.get("sign_ins") === "true";
  const find: Find = { sign_ins: signIns };
  for (const k of words) { const v = params.get(k); if (v) find[k] = v; }
  for (const k of sums) { const v = params.get(k); if (v) find[k] = Number(v); }
  const time_zone = useListClock(find.club_id);
  const answer = useQuery({ queryKey: ["audit", "ask", asked, time_zone], queryFn: () => ask(api.GET("/v1/audit-log/ask", { params: { query: { q: asked, time_zone } } })), enabled: asked !== "" });

  // What was understood goes into the address, where the filters read it and anyone can change it.
  const got = answer.data;
  useEffect(() => {
    if (!got || params.has("read")) return;
    const next = new URLSearchParams({ q: asked, read: "1" });
    for (const k of [...words, ...sums]) { const v = got.find[k]; if (v !== null && v !== undefined) next.set(k, String(v)); }
    // Someone who asks who signed in wants to see it.
    if (got.find.what?.split(" ").includes("signin")) next.set("sign_ins", "true");
    setParams(next, { replace: true });
  }, [got, asked, params, setParams]);

  /** Other filters by hand. The answer in words was for the question as it was. */
  const change = (to: Partial<Record<keyof Find, string | null>>) => {
    const next = new URLSearchParams(params);
    next.delete("q");
    next.delete("read");
    for (const [k, v] of Object.entries(to)) if (v) next.set(k, v); else next.delete(k);
    setParams(next);
  };
  const takes = may(session, ["export.read"]) && !session?.emergency;
  return (
    <Page title="Activity" about="Every change, by people and programs. Nobody can edit it." actions={takes && <Download find={{ ...find, time_zone }} />}>
      <Gaps />
      <Question key={asked} asked={asked} busy={answer.isFetching} ask={(q) => setParams(q ? { q } : {})} />
      {answer.error ? <Failed error={answer.error} again={() => answer.refetch()} /> : got && <Answer got={got} choose={change} />}
      <div className="search log-tools">
        <Narrow find={find} about={got?.shown.find((s) => s.field === "about")?.label} change={change} />
        <Tick label="Show sign ins" checked={signIns} onChange={(e) => change({ sign_ins: e.target.checked ? "true" : null })} />
      </div>
      {asked && (!params.has("read") || got?.unsure.length) ? null : <Log find={find} clock={time_zone} here={find.person_id ?? find.subject_id} empty={params.size ? <Empty title="No changes match" action={<Button onClick={() => setParams({})}>Show everything</Button>} /> : <Empty title="Nothing has happened yet" />} />}
    </Page>
  );
}

/** Harbor writes down every change. When one slipped through, whoever looks after Harbor sees it here. */
function Gaps() {
  const on = everywhere(useSession().data, "settings.manage");
  const q = useQuery({ queryKey: ["audit", "gaps"], queryFn: () => ask(api.GET("/v1/audit-log/gaps")), enabled: on });
  if (!q.data?.length) return null;
  return (
    <Now problem title="Some changes are missing here">
      <p>Harbor made these changes and didn't record who made them. Report it on the project's page so it can be fixed.</p>
      <ul>{q.data.map((g) => <li key={g.route}>{g.route}: {many(g.times, "time")}</li>)}</ul>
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
  if (!got.answer && !got.missed.length && !got.unsure.length) return null;
  return (
    <div className="log-answer" role="status" aria-label="Answer">
      {got.answer && <h2>{local(got.answer)}</h2>}
      {got.missed.length > 0 && <p className="quiet">Harbor didn't understand {got.missed.map((w) => `“${w}”`).join(", ")}, so it isn't part of the answer.</p>}
      {got.unsure.map((u) => <div key={u.word}><p>Who is “{u.word}”?</p><ul>{u.choices.map((c) => <li key={c.value}><TextButton onClick={() => choose({ [c.field]: c.value })}>{c.label}</TextButton> <span className="quiet">{c.about}</span>{c.also && <small>{c.also}</small>}</li>)}</ul></div>)}
    </div>
  );
}

function Narrow({ find, about, change }: { find: Find; /** What a question was about, by name. */ about?: string; change: (to: Partial<Record<keyof Find, string | null>>) => void }) {
  const choices = useQuery({ queryKey: ["audit-filters"], queryFn: () => ask(api.GET("/v1/audit-log/filters")), staleTime: 300_000 }).data;
  const { club, clubs } = useClub(), session = useSession().data;
  const from = (key: string, rows: Schemas["AuditChoice"][], chosen?: string, other = "A member"): Finds => {
    const all = rows.map((r) => ({ id: r.value, name: r.label }));
    return among(`audit-${key}`, chosen && !all.some((r) => r.id === chosen) ? [...all, { id: chosen, name: other }] : all);
  };
  if (!choices) return null;
  const currency = (club ?? clubs[0])?.currency ?? "USD";
  const fields: FilterField[] = [
    ...(choices.by.length || find.by ? [{ key: "by", name: "Who did it", kind: "pick" as const, one: true, find: from("by", choices.by, find.by) }] : []),
    ...(may(session, ["people.read"]) ? [{ key: "person_id", name: "Member", kind: "pick" as const, one: true, find: people }] : []),
    ...(find.subject_id ? [{ key: "subject_id", name: "About", kind: "pick" as const, one: true, find: from(`about-${find.subject_id}`, [], find.subject_id, about ?? "One record") }] : []),
    { key: "what", name: "What", kind: "pick", one: true, find: from(`what-${find.what}`, choices.what, find.what, find.what?.replaceAll(/[ _]/g, " ")) },
    ...(choices.clubs.length > 1 ? [{ key: "club_id", name: "Club", kind: "pick" as const, one: true, find: from("club", choices.clubs, find.club_id) }] : []),
    { key: "from", name: "Date", kind: "day" },
    ...(find.at_least_minor !== undefined || find.at_most_minor !== undefined ? [{ key: "amount", name: "Amount", kind: "money" as const, currency, say: (minor: number) => money(minor, currency) }] : []),
  ];
  const pack = (v: string) => v.replaceAll("%", "%25").replaceAll(",", "%2C");
  const value = [
    ...(["by", "person_id", "subject_id", "what", "club_id"] as const).flatMap((k) => (find[k] ? [`${k}:any:${pack(find[k])}`] : [])),
    ...Object.entries(conditions).flatMap(([c, k]) => (find[k] === undefined ? [] : [`${c}:${find[k]}`])),
  ];
  const set = (where: string[]) => {
    const to: Partial<Record<keyof Find, string | null>> = Object.fromEntries([...words, ...sums].map((k) => [k, null]));
    for (const w of where) {
      const [key = "", op = "", ...rest] = w.split(":"), v = decodeURIComponent(rest.join(":"));
      to[conditions[`${key}:${op}`] ?? (key as keyof Find)] = v;
    }
    change(to);
  };
  return <Conditions fields={fields} value={value} onChange={set} />;
}

/** The lines below as a file, after a fresh sign in. */
function Download({ find }: { find: Find }) {
  const file = useFile(() => api.GET("/v1/audit-log.csv", { params: { query: find }, parseAs: "blob" }), "activity.csv");
  return <Button busy={file.isPending} onClick={() => file.mutate()}>Download</Button>;
}
