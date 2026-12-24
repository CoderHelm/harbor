import { useQueries, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask } from "../../api";
import { ago, many } from "../../format";
import { useMay } from "../../session";
import { Bone } from "../../ui";
import { attention, counting, problemOf } from "../people";

type Waits = { key: string; says: string; since?: string; to: string };
const FIRST = 3;

/** What waits for somebody, from the lists that own it: how much, since when, and the way there. Nothing is counted here. */
export function Attention({ club }: { club: string }) {
  const [all, setAll] = useState(false);
  const approves = useMay("content.publish", "content.write"), sees = useMay("people.read");
  const reviews = useQuery({ queryKey: ["content", "reviews"], queryFn: () => ask(api.GET("/v1/content/reviews")), enabled: approves, staleTime: 60_000 });
  const counts = useQueries({ queries: attention.map((standing) => ({ ...counting(standing, club), enabled: sees })) });
  const waits: Waits[] = [];
  if (reviews.data?.length) waits.push({ key: "reviews", says: many(reviews.data.length, "change to approve", "changes to approve"), since: reviews.data.map((r) => r.draft.asked?.at).filter((at) => at !== undefined).toSorted()[0], to: "/changes" });
  attention.forEach((standing, n) => { const found = counts[n]?.data; if (found) waits.push({ key: standing, says: found >= 1000 ? problemOf(standing, found).replace("1,000+", "More than 1,000") : problemOf(standing, found), to: `/members?standing=${standing}` }); });
  const loading = (approves && reviews.isPending) || (sees && counts.some((q) => q.isPending)), failed = reviews.error ?? counts.find((q) => q.error)?.error;
  return (
    <section className="attention" aria-label="Needs attention">
      <h2>Needs attention</h2>
      <ul aria-busy={loading}>
        {loading ? [18, 22, 16].map((n) => <li key={n}><Bone width={`${n}ch`} /></li>)
          : waits.slice(0, all ? undefined : FIRST).map((w) => <li key={w.key}><Link to={w.to}>{w.says}</Link>{w.since && <small>oldest {ago(w.since)}</small>}</li>)}
        {!loading && !waits.length && !failed && <li className="quiet">Nothing right now</li>}
        {!loading && Boolean(failed) && <li><span className="problem">{waits.length ? "Some of it did not load." : "This did not load."}</span> <button type="button" className="link" onClick={() => { void reviews.refetch(); counts.forEach((q) => void q.refetch()); }}>Try again</button></li>}
      </ul>
      {!loading && waits.length > FIRST && <button type="button" className="link" aria-expanded={all} onClick={() => setAll(!all)}>{all ? "Show less" : `Show all ${waits.length}`}</button>}
    </section>
  );
}
