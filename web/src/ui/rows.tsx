import { type ReactNode, useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { count } from "../format";
import type { List } from "../lists";
import { Button } from "./button";
import { Icon } from "./icon";
import { useKeys } from "./keys";
import { Slow, State } from "./states";
import { type Col, ColumnsButton, heights, type Selected, Table, useLayout, usePhone } from "./table";

type Value = string | number | null | undefined;

const none: never[] = [];

/** The table of every list, for rows the page has already. With `noun` it fills the page, with the tools and the count over it, as a list does. */
export function Rows<T extends { id: string }>({ name, label, rows: known, first, columns, by, sort: usual, to, hint, words, empty, noun, tools, note, panel, selected, onSelected }: {
  /** Under which its columns are kept. */ name: string; label: string; /** None while they are on their way. */ rows?: T[];
  first: { name: string; width: number; cell: (row: T) => string; sort?: string; also?: (row: T) => string | null | undefined };
  columns: Col<T>[]; /** What each column is sorted by. */ by: Record<string, (row: T) => Value>; sort: string; to: (row: T) => string;
  /** With a search, when there are more than a few: what stands in the field, and the words of a row. */ hint?: string; words?: (row: T) => string;
  /** When there is nothing, or nothing fits the search. */ empty?: ReactNode;
  /** One and many, such as coach and coaches. */ noun?: [string, string]; /** Beside the search. */ tools?: ReactNode; /** One sentence over the table. */ note?: ReactNode; /** What is beside the table for the open row, which stands in the address. */ panel?: (row: T, close: () => void) => ReactNode;
  /** With a tick for each row. The page shows the bar for them. */ selected?: Selected; onSelected?: (next: Selected) => void;
}) {
  const rows = known ?? none, [params, setParams] = useSearchParams(), field = `${name}-search`;
  const layout = useLayout(name, columns), phone = usePhone(), [picked, setSort] = useState({ usual, sort: usual }), sort = picked.usual === usual ? picked.sort : usual, [typed, setTyped] = useState("");
  const shown = useMemo(() => {
    const asked = typed.toLowerCase().split(/\s+/).filter(Boolean), down = sort.startsWith("-") ? -1 : 1, value = by[sort.replace("-", "")];
    const fit = asked.length && words ? rows.filter((r) => { const its = words(r).toLowerCase(); return asked.every((w) => its.includes(w)); }) : [...rows];
    return value ? fit.sort((a, b) => { const x = value(a) ?? "", y = value(b) ?? ""; return (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y))) * down; }) : fit;
  }, [rows, typed, sort, by, words]);
  const list = { row: (n: number) => shown[n], need: () => undefined, total: { count: shown.length, exact: true }, sums: undefined, markAt: () => undefined, placeOf: async () => 0, answers: `${name} ${typed} ${sort}`, ready: Boolean(known), busy: false, error: undefined, again: () => undefined, loaded: () => shown } as List<T>;
  const search = hint && words && <span className="search-in"><Icon name="search" size={16} /><input id={field} type="search" aria-label={hint} placeholder={hint} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} /></span>;
  const open = panel && shown.find((r) => r.id === params.get("open")), show = (r?: T) => setParams((p) => { if (r) p.set("open", r.id); else p.delete("open"); return p; }, { replace: true });
  const table = <Table label={label} list={list} first={first} columns={layout.shown.filter((c) => !c.held || rows.some((r) => c.held!(r)))} layout={layout.layout} onLayout={layout.set} sort={sort} onSort={(next) => setSort({ usual, sort: next })} current={open?.id} onOpen={panel ? show : undefined} to={to} selected={selected} onSelected={onSelected} />;
  useKeys(noun && search ? [{ key: "/", says: "Search this list", run: () => document.getElementById(field)?.focus() }] : none);
  if (noun) return (
    <>
      <div className="tool-row" role="search" aria-label={label}>
        {search}{tools}
        <span className="how-many" role="status">{known ? `${count(shown.length)} ${shown.length === 1 ? noun[0] : noun[1]}` : "\u00a0"}</span><Slow waits={!known} />
        <span className="right-tools"><span className="wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span></span>
      </div>
      {note && <p className="table-note">{note}</p>}
      <div className="table-box">{known && !shown.length ? (rows.length ? <State title={`No ${noun[0]} fits`} action={<Button onClick={() => setTyped("")}>Clear search</Button>} /> : empty) : table}</div>
      {open && panel(open, () => show())}
    </>
  );
  return (
    <div className="list-part">
      {search && rows.length > 10 && <div className="tool-row" role="search" aria-label={label}>{search}</div>}
      {!shown.length ? empty ?? <p className="quiet">Nothing fits.</p> : <div className="table-box" style={{ height: shown.length * (phone ? 60 : heights[layout.layout.density]) + (phone ? 2 : 34) }}>{table}</div>}
    </div>
  );
}
