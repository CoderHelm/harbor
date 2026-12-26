import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useSearchParams } from "react-router";
import { read } from "../api";
import { count } from "../format";
import { useKept } from "../kept";
import { type List, type Question, useList } from "../lists";
import { useScope } from "../scope";
import { useSession } from "../session";
import { Button } from "./button";
import { Dialog } from "./dialog";
import { Field, Tick } from "./field";
import { type FilterField, Conditions } from "./filters";
import { Guard, PART_NOT_SHOWN, PartBroken } from "./guard";
import { Icon } from "./icon";
import { useKeys } from "./keys";
import { Page, ViewLine } from "./page";
import { Panel } from "./panel";
import { type Action, Menu, Pop } from "./pop";
import { Slow, State } from "./states";
import { type Col, ColumnsButton, howMany, nobody, type Selected, Table, useLayout } from "./table";
import { toast } from "./toast";

/** What is only estimated is said in three digits. */
const round = (n: number) => { const by = 10 ** Math.max(0, Math.floor(Math.log10(Math.max(1, n))) - 2); return Math.round(n / by) * by; };
export type View = { id: string; name: string; where?: string[]; sort?: string; search?: string; /** How many wait, only where that is work. */ waits?: number; /** The columns in the order this view needs them, while nobody has put them in another. */ order?: string[]; /** Columns that say nothing here. */ without?: string[]; /** Found behind the button for more views. */ later?: boolean };
type Saved = { id: string; name: string; shared: boolean; mine: boolean; query: string };
/** What is to be done to the chosen rows. It opens a dialog with the count, the list and what will happen. */
export type Bulk<T> = { name: string; /** What the server calls it. No button without it. */ action: string; /** Also done to one row, by this key and by a button under the mouse. */ key?: string; run: (what: Chosen<T>) => void; /** The page does it to the rows that were read, so it needs nothing of the server and is never for all that match. It says which rows can be chosen for it. */ may?: (row: T) => boolean };
export type Chosen<T> = { selected: Selected; count: number; question: Question; rows: T[]; /** Once it is done. */ clear: () => void };

type Its<T> = {
  /** The name of the list on the server. */ list: string;
  title: string; /** One plain fact below it. */ about?: ReactNode; /** One and many, such as member and members. */ noun: [string, string];
  first: { name: string; width: number; cell: (row: T) => string; sort?: string; also?: (row: T) => string | null | undefined };
  columns: Col<T>[]; fields: FilterField[]; views: View[]; sort: string; to: (row: T) => string;
  /** What the search field looks in. */ hint: string; actions?: ReactNode;
  bulk?: Bulk<T>[]; more?: { name: string; do: () => void }[];
  /** What the panel shows of the open row. */ panel?: (row: T, close: () => void) => ReactNode;
  /** What can be done to one row, behind a button at its end. The panel offers it as well, for whoever uses the keys or a phone. */ menu?: (row: T) => Action[];
  empty: { title: string; children?: ReactNode; action?: ReactNode };
  /** Conditions that always hold. */ always?: string[];
  /** Pages of the same kind that are not this list. They stand among the views. */ besides?: { name: string; to: string; waits?: number; later?: boolean }[];
  /** The same, before the views. */ ahead?: { name: string; to: string }[];
  /** What stands before the sums below the table, after how many rows there are. */ adds?: (where: string[], n: number) => string;
  /** Whether one can go to a letter or a day of a list that is too long to look through. */ jump?: boolean;
};

/**
 * A page that is a list: views, one row of tools, the table and the panel beside it.
 * All of what is asked stands in the address, so back works and a link shows somebody else the same.
 */
export function ListPage<T extends { id: string }>({ list: name, title, about, noun, first, columns, fields, views, sort: usual, to, hint, actions, bulk: wanted, more = [], panel, menu, empty, always, besides, ahead, jump, adds }: Its<T>) {
  const [params, setParams] = useSearchParams(), { pathname } = useLocation();
  const scope = useScope(), layout = useLayout(name, columns);
  // Asked only of a server that says it has them.
  const has = useSession().data?.has ?? [];
  const can = useQuery({ enabled: has.includes("bulk"), queryKey: ["bulk", "actions"], queryFn: () => read<string[]>("/v1/bulk"), staleTime: Infinity, retry: false }).data;
  const able = wanted?.filter((b) => b.may || (Array.isArray(can) && can.includes(b.action))), bulk = able?.length ? able : undefined, may = bulk?.find((b) => b.may)?.may;
  const saved = useQuery({ enabled: has.includes("views"), queryKey: ["views", name], queryFn: () => read<Saved[]>("/v1/views", { list: name }), staleTime: 60_000, retry: false });
  const all: (View & { note?: string })[] = [...views, ...(Array.isArray(saved.data) ? saved.data : []).map((v) => { const q = new URLSearchParams(v.query); return { id: v.id, name: v.name, where: q.getAll("where"), sort: q.get("sort") ?? undefined, search: q.get("search") ?? undefined, later: true, note: v.shared && !v.mine ? "Shared" : "Saved" }; })];
  // Once something is changed the address says all of it, and the view is only where it began. A link that asks the same as a view is that view.
  const own = params.has("own"), linked = own && !params.has("view") ? params.getAll("where").join() : "";
  const view = all.find((v) => (linked ? v.where?.join() === linked : v.id === params.get("view"))) ?? views[0]!;
  const where = own ? params.getAll("where") : view.where ?? [], search = (own ? params.get("search") : view.search) ?? "", sort = params.get("sort") ?? view.sort ?? usual;
  const set = (next: { where?: string[]; search?: string; sort?: string }) => setParams((p) => {
    const now = { where, search, sort, ...next };
    p.set("own", "1");
    p.delete("where");
    for (const w of now.where) p.append("where", w);
    if (now.search) p.set("search", now.search); else p.delete("search");
    if (now.sort !== usual) p.set("sort", now.sort); else p.delete("sort");
    return p;
  }, { replace: true });
  const [typed, setTyped] = useState(search);
  useEffect(() => setTyped(search), [view.id, search]);
  useEffect(() => { if (typed.trim() === search) return; const t = setTimeout(() => set({ search: typed.trim() }), 180); return () => clearTimeout(t); }, [typed]);

  // Amounts are only compared in one currency, which the filter names.
  const inOne = fields.flatMap((f) => (f.kind === "money" && where.some((w) => w.startsWith(`${f.key}:`) && !w.startsWith(`${f.key}:empty:`)) ? [`currency:any:${f.currency}`] : [])).slice(0, 1);
  const asks = JSON.stringify([scope.param, search, [...(always ?? []), ...where, ...inOne], sort]);
  const question = useMemo((): Question => { const [s, q, w, o] = JSON.parse(asks) as [string | null, string, string[], string]; return { scope: s ?? undefined, search: q, where: w, sort: o }; }, [asks]);
  const list = useList<T>(name, question);
  // What the list is filtered or sorted by is seen in it, also when its column is off.
  const by = [...where.map((w) => w.split(":")[0]), ...sort.split(",").map((s) => columns.find((c) => c.sort === s.replace("-", ""))?.key)], shown = layout.layout.order.flatMap((k) => columns.find((c) => c.key === k && (!view.without?.includes(k) && (!layout.layout.hidden.includes(k) || by.includes(k)))) ?? []).filter((c) => !c.held || !list.ready || list.loaded().some(c.held));
  if (view.order && layout.layout.order.join() === columns.map((c) => c.key).join()) { const at = (k: string) => { const n = view.order!.indexOf(k); return n < 0 ? columns.length : n; }; shown.sort((a, b) => at(a.key) - at(b.key)); }
  // What makes a view the view it is, is said by its name.
  const meant = views.includes(view) ? view.where ?? [] : [], said = where.filter((w) => !meant.includes(w));
  const [selected, setSelected] = useState<Selected>(nobody);
  useEffect(() => setSelected(nobody), [list.answers]);
  const total = list.total?.count ?? 0, n = howMany(selected, total), some = !("all" in selected) && !may, clear = () => setSelected(nobody);
  const choose = (next: Selected) => setSelected(may && "all" in next ? { ids: new Set(list.loaded().filter(may).map((r) => r.id)) } : next);

  // The row in the panel is remembered whole, so it stays when the list changes under it.
  const openId = params.get("open");
  const [open, setOpen] = useState<T>();
  const beside = openId ? (open?.id === openId ? open : list.loaded().find((r) => r.id === openId)) : undefined;
  const show = (r?: T) => { setOpen(r); setParams((p) => { if (r) p.set("open", r.id); else p.delete("open"); return p; }, { replace: true }); };

  const field = useRef<HTMLInputElement>(null), box = useRef<HTMLDivElement>(null);
  useKeys([{ key: "/", says: "Search this list", run: () => field.current?.focus() }]);
  const [saving, setSaving] = useState(false);
  const asked = where.length > 0 || search !== "";
  const write = useKept(
    (_: void, key) => read("/v1/list-exports", {}, { list: name, ...question, columns: ["name", ...shown.map((c) => c.key)], format: "csv" }, "POST", key),
    () => toast("The file is being written. It comes under Running work at the top."),
    (e) => toast(e.message),
  );
  const canSave = own && asked && Array.isArray(saved.data);
  const tools = [
    ...(canSave ? [{ name: "Save as a view", do: () => setSaving(true) }] : []),
    ...(Array.isArray(can) && can.includes("export") ? [{ name: "Export these rows", do: () => { if (!write.isPending) write.mutate(); } }] : []), { name: "Print these rows", do: () => window.print() },
    { name: "Copy a link to this list", do: () => void navigator.clipboard.writeText(window.location.href).then(() => toast("Copied.")) },
    ...more.map((m, i) => ({ ...m, line: i === 0 })),
  ];
  return (
    <Page title={title} about={about} fill actions={actions} views={all.length > 1 && (
        <ViewLine views={[...(ahead ?? []).map((b) => ({ key: b.to, on: false, ...b })), ...all.map((v) => ({ key: v.id, name: v.name, to: v === views[0] ? pathname : `${pathname}?view=${v.id}`, on: v === view, waits: v.waits, later: v.later, note: v.note })), ...(besides ?? []).map((b) => ({ key: b.to, on: false, ...b }))]} />
      )}>
      <div className="tool-row" role={n ? "region" : "search"} aria-label={n ? "Chosen rows" : title}>
        {n > 0 ? (
          <>
            <b role="status">{"all" in selected && list.total?.exact === false ? `About ${count(round(n))}` : count(n)} chosen</b>
            {some && n < total && <button type="button" className="link" onClick={() => setSelected({ all: true, except: new Set() })}>Choose all {list.total?.exact === false ? "that match" : count(total)}</button>}
            <span className="bulk">{bulk?.map((a) => <Button key={a.name} onClick={() => a.run({ selected, count: n, question, rows: list.loaded().filter((r) => ("all" in selected ? !selected.except.has(r.id) : selected.ids.has(r.id))), clear })}>{a.name}</Button>)}</span>
            <button type="button" className="link" onClick={() => setSelected(nobody)}>Choose none</button>
          </>
        ) : (
          <>
            <span className="search-in"><Icon name="search" size={16} /><input ref={field} type="search" aria-label={`Search ${noun[1]}`} placeholder={hint} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} onKeyDown={(e) => { if (e.key === "ArrowDown") { e.preventDefault(); box.current?.querySelector<HTMLElement>("[role=grid]")?.focus(); } }} /></span>
            {fields.length > 0 && <Conditions fields={fields} value={said} onChange={(w) => { const keys = w.map((x) => x.split(":")[0]); set({ where: [...where.filter((x) => meant.includes(x) && !keys.includes(x.split(":")[0])), ...w] }); }}>{canSave && <button type="button" className="link" onClick={() => setSaving(true)}>Save as a view</button>}</Conditions>}
            <span className="how-many" role="status">{list.total ? `${list.total.exact ? count(total) : `About ${count(round(total))}`} ${total === 1 ? noun[0] : noun[1]}` : "\u00a0"}</span><Slow waits={!list.ready && !list.error} />
            {Boolean(list.error) && list.ready && <span role="alert"><span className="problem">Not renewed.</span> <button type="button" className="link" onClick={list.again}>Try again</button></span>}
            <span className="right-tools">
              {jump && <Jump list={list} sort={sort} columns={columns} first={first} box={box} />}
              <span className="wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
              <Menu label="More" look="button plain icon-only" words={<Icon name="more" size={18} />} items={tools} />
            </span>
          </>
        )}
      </div>
      <div className="table-box" ref={box}>
        {list.error && !list.ready ? <State error={list.error} again={list.again} />
          : list.ready && !total ? (asked ? <State title={`No ${noun[0]} fits`} action={<Button onClick={() => { setTyped(""); set({ where: [], search: "" }); }}>Clear search and filters</Button>}>{scope.kind === "all" ? undefined : `Only ${scope.name} is searched.`}</State> : <State {...empty} />)
          : <Table label={title} list={list} first={first} columns={shown} layout={layout.layout} onLayout={layout.set} sort={sort === usual ? usual.split(",")[0] : sort} onSort={(s) => setParams((p) => { if (s === usual) p.delete("sort"); else p.set("sort", s); return p; }, { replace: true })} selected={bulk ? selected : undefined} onSelected={bulk ? choose : undefined} may={may} acts={bulk?.flatMap((a) => (a.key ? [{ name: a.name, key: a.key, run: (r: T) => a.run({ selected: { ids: new Set([r.id]) }, count: 1, question, rows: [r], clear }) }] : []))} menu={menu} current={beside?.id} foot={(n) => `${n} ${total === 1 ? noun[0] : noun[1]}${adds?.(where, total) ?? ""}`} onOpen={panel ? show : undefined} to={to} />}
      </div>
      {beside && panel && <Guard turn={beside.id} broken={(again) => <Panel title={PART_NOT_SHOWN} onClose={() => show()}><PartBroken again={again} /></Panel>}><Beside draw={() => panel(beside, () => show())} /></Guard>}
      {saving && <SaveView list={name} query={query(search, where, sort)} onClose={() => setSaving(false)} onSaved={(id) => setParams(new URLSearchParams({ view: id }))} />}
    </Page>
  );
}
const query = (search: string, where: string[], sort: string) => { const q = new URLSearchParams(where.map((w) => ["where", w])); if (search) q.set("search", search); q.set("sort", sort); return q.toString(); };

/** A part of its own, so that a row which cannot be drawn takes only the panel with it. */
const Beside = ({ draw }: { draw: () => ReactNode }) => draw();

/** Goes to a letter, a day or a number in the column the list is sorted by. */
function Jump<T extends { id: string }>({ list, sort, columns, first, box }: { list: List<T>; sort: string; columns: Col<T>[]; first: { name: string; sort?: string }; box: RefObject<HTMLDivElement | null> }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const by = sort.split(",")[0]!.replace("-", ""), named = by === first.sort, name = named ? first.name : columns.find((c) => c.sort === by)?.name ?? "";
  // Where amounts of several currencies stand one after the other, an amount is no place.
  if ((list.total?.count ?? 0) < 500 || columns.find((c) => c.sort === by)?.first) return null;
  const go = async (value: string) => { setOpen(false); const n = await list.placeOf(value); box.current?.querySelector("[role=grid]")?.dispatchEvent(new CustomEvent("go", { detail: n })); };
  return (
    <span className="wide-only">
      <button type="button" ref={button} className="button plain" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>Go to</button>
      {open && (
        <Pop at={button} end className="filter-of" role="dialog" aria-label="Go to" onClose={() => setOpen(false)} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false); button.current?.focus(); } }}>
          <form onSubmit={(e) => { e.preventDefault(); const v = String(new FormData(e.currentTarget).get("to") ?? "").trim(); if (v) void go(v); }}>
            <Field label={name} name="to" autoFocus autoComplete="off" placeholder={named ? "Moreno" : "2026-11-01"} />
            {named && <div className="letters">{[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((l) => <button type="button" key={l} onClick={() => void go(l)}>{l}</button>)}</div>}
            <footer><button type="submit" className="button main small">Go</button></footer>
          </form>
        </Pop>
      )}
    </span>
  );
}

function SaveView({ list, query: asks, onClose, onSaved }: { list: string; query: string; onClose: () => void; onSaved: (id: string) => void }) {
  const client = useQueryClient();
  const [name, setName] = useState(""), [shared, setShared] = useState(false);
  const save = useKept(
    (_: void, key) => read<Saved>("/v1/views", {}, { list, name: name.trim(), shared, query: asks }, "POST", key),
    async (v) => { await client.invalidateQueries({ queryKey: ["views", list] }); onSaved(v.id); onClose(); },
  );
  return (
    <Dialog title="Save as a view" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (name.trim() && !save.isPending) save.mutate(); }}>
        <Field label="Name" maxLength={60} placeholder="Unpaid over 60 days" value={name} error={save.error?.message} onChange={(e) => setName(e.target.value)} />
        <Tick label="Share it with everybody who may see this list" checked={shared} onChange={(e) => setShared(e.target.checked)} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>Save view</Button></footer>
      </form>
    </Dialog>
  );
}
