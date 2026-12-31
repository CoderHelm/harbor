import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask } from "../../api";
import { ago, count } from "../../format";
import { useMay } from "../../session";
import { Bone } from "../../ui";
import { known, problemOf, useOverview } from "../people";

/** The list that shows exactly these. While Harbor is updated, the server of before says less. */
function found({ list, filters, filter }: { list?: string; filters?: string[]; filter?: string }) {
  const all = filters ?? (filter ? [filter] : undefined), where = all?.map((f) => `&where=${f}`).join("");
  return list === "unpaid" ? `/owed${where ? `?own=1${where}` : ""}` : all && `/members?own=1${where}`;
}

type Waits = { key: string; n: string; what: string; since?: string; to?: string };
const FIRST = 3;

/** What waits for somebody at `club`, at those of `scope` or at all of them: how much, and the way to the list with exactly these. Nothing is counted here. */
export function Attention({ club, scope }: { club: string; scope?: string }) {
  const [all, setAll] = useState(false);
  const approves = useMay("content.publish", "content.write"), sees = useMay("people.read");
  const reviews = useQuery({ queryKey: ["content", "reviews"], queryFn: () => ask(api.GET("/v1/content/reviews")), enabled: approves, staleTime: 60_000 });
  const people = useOverview(club, sees, scope);
  const waits: Waits[] = [], moves = useMay("imports.run");
  // The server of before an update does not say which moves stand still.
  for (const s of people.data?.stands_still ?? []) waits.push({ key: s.turn_id, n: s.club, what: s.rehearsal ? "stands still in the rehearsal of its switch" : s.state === "switching" ? "stands still on the way to Harbor" : "stands still on the way back", since: s.since, to: moves ? `/move/club/${s.move_id}/switch/${s.turn_id}` : undefined });
  if (reviews.data?.length) waits.push({ key: "reviews", n: count(reviews.data.length), what: reviews.data.length === 1 ? "change to approve" : "changes to approve", since: reviews.data.map((r) => r.draft.asked?.at).filter((at) => at !== undefined).toSorted()[0], to: "/changes" });
  // The server of before an update does not say how these people are found.
  for (const a of people.data?.attention ?? []) if (known(a.code)) { const { count: n, what } = problemOf(a.code, a.count); waits.push({ key: a.code, n, what, to: found(a) }); }
  const loading = (approves && reviews.isPending) || (sees && people.isPending), failed = reviews.error ?? people.error;
  const line = (w: Waits): ReactNode => <><b>{w.n}</b> {w.what}</>;
  return (
    <section className="attention" aria-label="Needs attention">
      <h2>Needs attention</h2>
      <ul aria-label="Needs attention" aria-busy={loading}>
        {loading ? [18.5, 12.8, 19].map((n) => <li key={n}><Bone width={`${n}em`} /></li>)
          : waits.slice(0, all ? undefined : FIRST).map((w) => <li key={w.key}>{w.to ? <Link to={w.to}>{line(w)}</Link> : line(w)}{w.since && <small>{w.key === "reviews" && "oldest "}{ago(w.since)}</small>}</li>)}
        {!loading && !waits.length && !failed && <li className="quiet">Nothing right now</li>}
        {!loading && Boolean(failed) && <li><span className="problem">{waits.length ? "Some of it did not load." : "This did not load."}</span> <button type="button" className="link" onClick={() => { void reviews.refetch(); void people.refetch(); }}>Try again</button></li>}
      </ul>
      {loading && <span className="link" aria-hidden="true" style={{ visibility: "hidden" }}>Show all 5</span>}
      {!loading && waits.length > FIRST && <button type="button" className="link" aria-expanded={all} onClick={() => setAll(!all)}>{all ? "Show less" : `Show all ${waits.length}`}</button>}
    </section>
  );
}
