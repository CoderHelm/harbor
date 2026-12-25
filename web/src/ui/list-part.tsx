import { useEffect, useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { count } from "../format";
import { type Question, useList } from "../lists";
import { Button } from "./button";
import { Icon } from "./icon";
import { useKeys } from "./keys";
import { State } from "./states";
import { type Col, ColumnsButton, heights, Table, useLayout, usePhone } from "./table";

const SHOWN = 25;

/** A list as a part of a page that says more: 25 rows at a time, with a search and the order in the address. */
export function ListPart<T extends { id: string }>({ list: name, title, noun, first, columns, always, sort: usual, to, hint, scope }: {
  /** The name of the list on the server. */ list: string; title: string; noun: [string, string];
  first: { name: string; width: number; cell: (row: T) => string; sort?: string };
  columns: Col<T>[]; /** Conditions that always hold. */ always?: string[]; sort: string; to: (row: T) => string; /** What the search field looks in. No field without it. */ hint?: string; scope?: string;
}) {
  const [params, setParams] = useSearchParams(), layout = useLayout(`${name}-part`, columns), phone = usePhone();
  const search = params.get("search") ?? "", sort = params.get("sort") ?? usual, page = Math.max(0, Number(params.get("page") ?? 1) - 1 || 0);
  const set = (key: string, value: string) => setParams((p) => { if (value) p.set(key, value); else p.delete(key); if (key !== "page") p.delete("page"); return p; }, { replace: true });
  const [typed, setTyped] = useState(search);
  useEffect(() => setTyped(search), [search]);
  useEffect(() => { if (typed.trim() === search) return; const t = setTimeout(() => set("search", typed.trim()), 180); return () => clearTimeout(t); }, [typed]);
  useKeys([{ key: "/", says: "Search this list", run: () => document.getElementById(`${name}-search`)?.focus() }]);

  const always_ = always?.join("\n");
  const list = useList<T>(name, useMemo((): Question => ({ scope, search, where: always_?.split("\n") ?? [], sort }), [scope, search, always_, sort]));
  const all = list.total?.count ?? 0, last = Math.max(0, Math.ceil(all / SHOWN) - 1), at = Math.min(page, last) * SHOWN, here = Math.min(SHOWN, all - at);
  const part = { ...list, row: (n: number) => list.row(at + n), need: (from: number, until: number) => list.need(at + from, at + Math.min(until, here - 1)), total: list.total && { count: here, exact: true }, answers: `${list.answers} ${at}`, sums: undefined };
  return (
    <div className="list-part">
      <div className="tool-row" role="search" aria-label={title}>
        {hint && <span className="search-in"><Icon name="search" size={16} /><input id={`${name}-search`} type="search" aria-label={`Search ${noun[1]}`} placeholder={hint} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} /></span>}
        <span className="how-many" role="status">{list.ready ? `${count(all)} ${all === 1 ? noun[0] : noun[1]}` : "\u00a0"}</span>
        {(layout.layout.away.length > 0 || layout.changed) && <span className="right-tools"><span className="wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span></span>}
      </div>
      {list.error ? <State error={list.error} again={list.again} /> : list.ready && !all ? <State title={`No ${noun[0]} fits`} action={<Button onClick={() => { setTyped(""); set("search", ""); }}>Clear search</Button>} /> : (
        <div className="table-box" style={{ height: (list.ready ? here : SHOWN) * (phone ? 60 : heights[layout.layout.density]) + (phone ? 2 : 34) }}>
          <Table label={title} list={part} first={first} columns={layout.shown} layout={layout.layout} onLayout={layout.set} sort={sort} onSort={(s) => set("sort", s === usual ? "" : s)} to={to} />
        </div>
      )}
      {all > SHOWN && (
        <nav className="turn" aria-label={`Pages of ${noun[1]}`}>
          <span>{count(at + 1)} to {count(at + here)} of {count(all)}</span>
          <Button small disabled={at === 0} onClick={() => set("page", at > SHOWN ? String(at / SHOWN) : "")}>Previous</Button>
          <Button small disabled={at / SHOWN >= last} onClick={() => set("page", String(at / SHOWN + 2))}>Next</Button>
        </nav>
      )}
    </div>
  );
}
