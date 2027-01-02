import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { many, money, month } from "../../format";
import { Button, Dialog, Failed, Loading, Tick, toast } from "../../ui";
import { type Sum, useDo, Wrong } from "./shared";

const amounts = (sums: Sum[]) => sums.map((s) => money(s.amount_minor, s.currency)).join(" and ");

/** Says that the provider accepts the key again, and lets the billing runs go on that only waited for that. */
export function WorksAgain({ club, onClose }: { club: string; onClose: () => void }) {
  const q = useQuery({ queryKey: ["billing", "works-again", club], queryFn: () => ask(api.GET("/v1/clubs/{id}/billing/works-again", { params: { path: { id: club } } })), staleTime: 0 });
  return (
    <Dialog title="Does the provider accept the key again?" onClose={onClose}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data || q.isFetching ? <Loading rows={3} /> : <GoOn key={q.dataUpdatedAt} club={club} all={q.data} onClose={onClose} />}
    </Dialog>
  );
}

function GoOn({ club, all, onClose }: { club: string; all: Schemas["PausedRuns"]; onClose: () => void }) {
  const [left, setLeft] = useState<string[]>([]);
  const runs = all.runs.filter((r) => !left.includes(r.run_id)), payers = runs.reduce((n, r) => n + r.payers, 0);
  const sums = new Map<string, number>();
  for (const s of runs.flatMap((r) => r.sums)) sums.set(s.currency, (sums.get(s.currency) ?? 0) + s.amount_minor);
  const does = useDo((_: void, key) => sure(() => api.POST("/v1/clubs/{id}/billing/works-again", { params: { path: { id: club } }, headers: key, body: { runs: runs.map((r) => r.run_id) } })), () => { toast(runs.length ? "Billing resumed." : "Harbor charges again."); onClose(); });
  return (
    <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending) does.mutate(); }}>
      {all.runs.length ? <>
        <p>{runs.length ? `${many(runs.length, "billing run")} at ${many(new Set(runs.map((r) => r.club_id)).size, "club")} will resume: ${many(payers, "payer")}, ${amounts([...sums].map(([currency, amount_minor]) => ({ currency, amount_minor })))}.` : "Harbor can charge again, but no billing run resumes automatically."} Anyone already charged is not charged again.</p>
        {all.runs.map((r) => <Tick key={r.run_id} label={`${r.club}, ${month(r.month)}: ${many(r.payers, "payer")}, ${amounts(r.sums)}`} checked={!left.includes(r.run_id)} onChange={(e) => setLeft(e.target.checked ? left.filter((id) => id !== r.run_id) : [...left, r.run_id])} />)}
      </> : <p>Harbor can charge at this club again. No billing run is waiting.</p>}
      <Wrong error={does.error} />
      <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={does.isPending}>{runs.length ? "Resume billing" : "It works again"}</Button></footer>
    </form>
  );
}
