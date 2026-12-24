import { useMutation, useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { read } from "../api";
import { count } from "../format";
import type { Answer } from "../lists";
import { Button } from "./button";
import { Dialog } from "./dialog";
import type { Chosen } from "./list-page";
import { Bone, State } from "./states";
import { toast } from "./toast";

type Dry = { count: number; can: number; cannot: { why: string; count: number }[]; effect: { name: string; value: string }[] };

/**
 * Does one thing to all chosen rows. Before it starts it says how many, what happens, for whom it cannot be done and why, and who they are.
 * The number that was shown goes with the order, so the server refuses when the list has changed since.
 */
export function Many<T extends { id: string }>({ title, list, action, set = {}, what, noun, row, button, ready = true, done = "Started. It goes on under Running work at the top.", children, onClose }: {
  title: string; list: string; /** The name of the action on the server. */ action: string; set?: Record<string, unknown>; what: Chosen<T>; noun: [string, string];
  /** What the list shows at the right of a name. */ row: (row: T) => ReactNode; button: (n: number) => string; /** False until its fields are filled. */ ready?: boolean; done?: string; children?: ReactNode; onClose: () => void;
}) {
  const [all, setAll] = useState(false);
  const every = "all" in what.selected, ids = "all" in what.selected ? [] : [...what.selected.ids];
  const select = "all" in what.selected ? { list, ...what.question, except: [...what.selected.except], count: what.count } : { ids };
  const dry = useQuery({ queryKey: ["bulk", action, JSON.stringify([select, set])], queryFn: () => read<Dry>(`/v1/bulk/${action}`, {}, { select, set, dry_run: true }, "POST"), enabled: ready, placeholderData: (was) => was, staleTime: 0 });
  const rest = useQuery({ queryKey: ["bulk", list, "rows", JSON.stringify(select)], queryFn: () => read<Answer<T>>(`/v1/${list}/page`, { ...what.question, limit: 200 }), enabled: every && all });
  const go = useMutation({ mutationFn: () => read(`/v1/bulk/${action}`, {}, { select, set }, "POST"), onSuccess: () => { toast(done); onClose(); } });
  const rows = every ? (rest.data?.rows ?? what.rows) : what.rows, shown = all ? rows : rows.slice(0, 5), can = dry.data?.can ?? 0;
  return (
    <Dialog title={title} wide onClose={onClose}>
      <form className="form many" onSubmit={(e) => { e.preventDefault(); if (ready && can && !go.isPending) go.mutate(); }}>
        {children}
        {dry.error ? <State error={dry.error} again={() => dry.refetch()} /> : (
          <dl className="effect-of" aria-busy={dry.isFetching}>
            {dry.data?.effect.map((e) => <div key={e.name}><dt>{e.name}</dt><dd>{e.value}</dd></div>) ?? (ready && [1, 2].map((n) => <div key={n}><dt><Bone width="12ch" /></dt><dd><Bone width="8ch" /></dd></div>))}
            {dry.data?.cannot.map((c) => <div key={c.why}><dt>{c.why}</dt><dd>{count(c.count)} left out</dd></div>)}
          </dl>
        )}
        <section className="those" aria-label={`The ${noun[1]}`}>
          <ul className={all ? "who-of open" : "who-of"} tabIndex={all ? 0 : undefined}>{shown.map((r) => <li key={r.id}>{row(r)}</li>)}</ul>
          {what.count > shown.length && !all && <button type="button" className="link" onClick={() => setAll(true)}>Show all {count(what.count)}</button>}
          {all && every && what.count > 200 && <p className="hint">The first 200 of {count(what.count)}, in the order of the list.</p>}
        </section>
        {go.error && <p className="problem" role="alert">{go.error.message}</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={go.isPending} disabled={!ready || !can}>{button(can || what.count)}</Button></footer>
      </form>
    </Dialog>
  );
}
