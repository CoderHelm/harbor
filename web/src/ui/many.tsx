import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Failure, proved, read } from "../api";
import { count } from "../format";
import { useKept } from "../kept";
import { Button } from "./button";
import { Dialog } from "./dialog";
import { Icon } from "./icon";
import type { Chosen } from "./list-page";
import { Bone, State } from "./states";
import { toast } from "./toast";

/** One of those it is done to. `was` is crossed out before `value`, and `note` says what is special about it. */
type Its = { id: string; name: string; detail: string | null; was: string | null; value: string | null; note: string | null };
type Dry = { count: number; can: number; cannot: { key: string; why: string; count: number }[]; effect: { name: string; value: string }[]; /** The first of those that `show` asks for. */ rows: Its[]; /** Says to the server what was seen here. */ mark: string | null };
const LONG = 200;

/**
 * Does one thing to all chosen rows. Before it starts it says how many, what happens, for whom it cannot be done and why, and who they are.
 * Every number and every line is the server's, and nothing is worked out here: what is shown is what will happen.
 */
export function Many<T extends { id: string }>({ title, list, action, set = {}, what, noun, button, ready = true, done = "Started. You can follow it under Running work at the top.", children, onClose }: {
  title: string; list: string; /** The name of the action on the server. */ action: string; set?: Record<string, unknown>; what: Chosen<T>; noun: [string, string];
  /** The words on the button. Without a number while it is not known. */ button: (n?: number) => string; /** False until its fields are filled. */ ready?: boolean; done?: string; children?: ReactNode; onClose: () => void;
}) {
  const [open, setOpen] = useState<string>();
  const select = "all" in what.selected ? { list, ...what.question, except: [...what.selected.except] } : { ids: [...what.selected.ids] };
  const ask = (show: string, limit: number) => () => read<Dry>(`/v1/bulk/${action}`, {}, { select, set, dry_run: true, show, limit }, "POST");
  const key = ["bulk", action, JSON.stringify([select, set])];
  const dry = useQuery({ queryKey: key, queryFn: ask("can", 5), enabled: ready, placeholderData: (was) => was, staleTime: 0 });
  const more = useQuery({ queryKey: [...key, open], queryFn: ask(open!, LONG), enabled: ready && open !== undefined });
  const client = useQueryClient();
  const go = useKept(
    (mark: string, key) => proved(() => read(`/v1/bulk/${action}`, {}, { select, set, mark }, "POST", key)), () => { void client.invalidateQueries(); toast(done); onClose(); },
    // Something is different now, so it is shown as it is, and asked again.
    (e) => { if (e instanceof Failure && e.kind === "look_again") void dry.refetch(); },
  );
  // What is shown for the fields of a moment ago does not count for the button.
  const its = dry.data, can = ready && !dry.isPlaceholderData && !dry.isFetching && its?.mark ? its?.can : undefined;
  const those = (total: number) => more.data ? <><Lines rows={more.data.rows} open />{total > LONG && <p className="hint">The first {LONG} of {count(total)}.</p>}</> : more.error ? <State error={more.error} again={() => more.refetch()} /> : <p className="hint">One moment</p>;
  return (
    <Dialog title={title} wide onClose={onClose}>
      <form className="form many" onSubmit={(e) => { e.preventDefault(); if (can && !go.isPending) go.mutate(its!.mark!); }}>
        {children}
        {dry.error ? <State error={dry.error} again={() => dry.refetch()} /> : (
          <>
            <dl className={dry.isPlaceholderData ? "effect-of old" : "effect-of"} aria-busy={dry.isFetching}>
              {its?.effect.map((e) => <div key={e.name}><dt>{e.name}</dt><dd>{e.value}</dd></div>) ?? (ready && [1, 2].map((n) => <div key={n}><dt><Bone width="12ch" /></dt><dd><Bone width="8ch" /></dd></div>))}
            </dl>
            {its && its.cannot.length > 0 && (
              <ul className="left-out" aria-label="Left out">
                {its.cannot.map((c) => <li key={c.key}><button type="button" aria-expanded={open === c.key} onClick={() => setOpen(open === c.key ? undefined : c.key)}><Icon name="down" size={14} /><span>{c.why}</span><b>{count(c.count)} left out</b></button>{open === c.key && those(c.count)}</li>)}
              </ul>
            )}
            {its && its.can > 0 && (
              <section className={dry.isPlaceholderData ? "those old" : "those"} aria-label={`The ${noun[1]}`}>
                {open === "can" ? those(its.can) : <Lines rows={its.rows} />}
                {its.can > its.rows.length && open !== "can" && <button type="button" className="link" onClick={() => setOpen("can")}>Show all {count(its.can)}</button>}
              </section>
            )}
          </>
        )}
        {go.error && <p className="problem" role="alert">{go.error.message}</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={go.isPending} disabled={!can}>{button(can)}</Button></footer>
      </form>
    </Dialog>
  );
}

const Lines = ({ rows, open }: { rows: Its[]; open?: boolean }) => (
  <ul className={open ? "who-of open" : "who-of"} tabIndex={open ? 0 : undefined}>
    {rows.map((r) => <li key={r.id}><b>{r.name}</b><span>{r.detail}</span><span>{r.was && <del>{r.was}</del>} {r.value}</span>{r.note && <small>{r.note}</small>}</li>)}
  </ul>
);
